//! Mesh resource endpoints.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::ApiError;
use crate::fem_cross_section::{
    cross_section_quality_from_fmmq, cross_section_quality_from_parent_tets,
    per_element_quality_metric_from_fmmq, serialize_cross_section_fmcs,
    serialize_cross_section_quality_fmqs, validate_fmmq_v2_payload, CrossSectionQualityMetric,
};
use crate::fem_cross_section_image::{
    render_cross_section_png, validate_cross_section_image_query, CrossSectionImageColorScale,
    CrossSectionImageRenderOptions,
};
use crate::fem_slice_overlay::{collect_fem_slice_overlay, FemSliceOverlayInput};
use crate::field_slice::{resolve_slice_query, FieldSliceQuery, SlicePlane};
use crate::schemas::mesh::{
    MeshActiveBuildResource, MeshAirboxEstimateRequest, MeshAirboxEstimateResource,
    MeshAirboxSizingProposal,
    MeshBuildCancelResponse, MeshBuildDiagnosticsResource,
    MeshBuildHistoryResource,
    MeshBuildPolicyDiffResource, MeshBuildProvenanceResource, MeshBuildPublishedResourcesResource,
    MeshCapabilitiesResource, MeshCapabilityMatrixResource, MeshFeatureCapabilityResource,
    MeshHistogramBinElementsResource, MeshInterfaceConfigReplaceRequest,
    MeshInterfaceConfigResource, MeshInterfaceQualityResource, MeshInterfaceReportResource,
    MeshLastSuccessfulBuildResource, MeshLayeredPolicyResource,
    MeshMixedCertificateFamilyQualityGateResource,
    MeshMixedCertificateQualityEvidenceResource, MeshMixedCertificateQualityEvidenceStatus,
    MeshMixedLayerTopologyRejectionResource, MeshMixedTopologyProvenanceResource,
    MeshObjectConfigEntryResource,
    MeshObjectConfigReplaceRequest, MeshObjectConfigResource, MeshObjectQualityResource,
    MeshObjectReportResource, MeshObjectSegmentResource, MeshObjectSizeFieldResource,
    MeshPartResource, MeshPeriodicBoundaryFacePairResource,
    MeshPeriodicDomainNodePairCountsResource, MeshPeriodicPairResource, MeshPeriodicPairsResource,
    MeshQualityGatesResource, MeshRealizedSizeFieldResource, MeshRealizedSizeFieldsPayload,
    MeshRealizedSizeFieldsResource, MeshRegionMembershipResource, MeshRegionQualityResource,
    MeshRegionResource, MeshSemanticsResource, MeshSharedDomainBuildReportResource,
    MeshSharedDomainConfigReplaceRequest, MeshSharedDomainConfigResource,
    MeshSharedDomainManifestResource, MeshSharedDomainQualityResource,
    MeshSharedDomainReportResource, MeshSolverMeshResource, MeshSummaryResource,
    MeshTopologyCountsResource, MeshUniverseConfigReplaceRequest, MeshUniverseConfigResource,
    MeshUniverseQualityResource, MeshUniverseReportResource, PeriodicValidationStatus,
};
use crate::session::current_artifact_dir;
use crate::types::{AppState, CurrentLiveRequestContext, SessionStateResponse};
use fullmag_authoring::{
    SceneDocument, SceneMeshInterface, SceneObject, ScriptBuilderMeshState,
    ScriptBuilderPerGeometryMeshState, ScriptBuilderUniverseState,
};
use fullmag_runner::{
    capabilities::MIXED_P1_MESH_FEATURE_CAPABILITY_IDS, FemMeshObjectSegment, FemMeshPartPayload,
    FemMeshPayload,
};

const MIXED_TOPOLOGY_NOT_SUPPORTED: &str = "mixed_topology_not_supported";

#[derive(Debug, Clone, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MeshSharedDomainCrossSectionQuery {
    pub plane: SlicePlane,
    pub position_percent: f64,
    pub include_polygons: Option<bool>,
    pub include_wireframe: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MeshSharedDomainCrossSectionQualityQuery {
    pub plane: SlicePlane,
    pub position_percent: f64,
    pub metric: CrossSectionQualityMetric,
}

#[derive(Debug, Clone, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MeshSharedDomainCrossSectionImageQuery {
    pub plane: SlicePlane,
    pub position_percent: f64,
    pub metric: CrossSectionQualityMetric,
    pub color_scale: Option<CrossSectionImageColorScale>,
    pub resolution: Option<u32>,
    pub rotation_degrees: Option<f64>,
    pub wireframe: Option<bool>,
    pub legend: Option<bool>,
    pub shrink_factor: Option<f64>,
    pub filter_expression: Option<String>,
    pub edge_width: Option<f64>,
    pub dpr: Option<f64>,
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/summary",
    responses(
        (status = 200, description = "Current mesh summary", body = MeshSummaryResource),
        (status = 304, description = "Mesh summary not modified for the supplied ETag"),
        (status = 404, description = "No active workspace or mesh summary"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_summary(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let mesh_workspace = current_mesh_workspace(&snapshot)?;
    let body = MeshSummaryResource {
        revision: snapshot.mesh_revision,
        mesh_summary: mesh_workspace.get("mesh_summary").cloned(),
        mesh_quality_summary: mesh_workspace.get("mesh_quality_summary").cloned(),
        effective_airbox_target: effective_airbox_target(mesh_workspace, snapshot.fem_mesh.as_deref()),
        effective_per_object_targets: mesh_workspace.get("effective_per_object_targets").cloned(),
    };
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "mesh-summary:{}",
        snapshot.mesh_revision
    ));
    Ok(crate::router_v2::handlers::shared::conditional_json_response(&headers, &etag, &body))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/capabilities",
    responses(
        (status = 200, description = "Current mesh capability read-model", body = MeshCapabilitiesResource),
        (status = 404, description = "No active workspace or mesh summary"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_capabilities(
    State(state): State<Arc<AppState>>,
) -> Result<Json<MeshCapabilitiesResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let mesh_workspace = current_mesh_workspace(&snapshot)?;
    Ok(Json(MeshCapabilitiesResource {
        revision: snapshot.mesh_revision,
        mesh_capabilities: projected_mesh_capabilities(&snapshot, mesh_workspace),
        mesh_adaptivity_state: mesh_workspace.get("mesh_adaptivity_state").cloned(),
    }))
}

/// Advertise the session's own lane, the one lane this runtime is known to
/// mesh for. Device and precision are published only once resolved; other
/// lanes stay unpublished, which the mesh editor treats as informational
/// rather than as a rejection. Workspace-published entries take precedence.
fn insert_session_lane_capabilities(
    snapshot: &SessionStateResponse,
    projected: &mut serde_json::Map<String, Value>,
) {
    let session = &snapshot.session;
    let backend = session
        .resolved_backend
        .as_deref()
        .unwrap_or(session.requested_backend.as_str())
        .to_ascii_lowercase();
    let discretization = if backend.contains("fem") {
        Some("fem")
    } else if backend.contains("fdm") {
        Some("fdm")
    } else {
        None
    };
    if let Some(discretization) = discretization {
        projected
            .entry(discretization.to_string())
            .or_insert_with(|| json!({"status": "supported", "reason": "Session discretization lane."}));
    }
    if let (Some(device), Some(precision)) = (
        session.resolved_device.as_deref(),
        session.resolved_precision.as_deref(),
    ) {
        for key in [device.to_ascii_lowercase(), precision.to_ascii_lowercase()] {
            if matches!(key.as_str(), "cpu" | "gpu" | "single" | "double") {
                projected.entry(key).or_insert_with(|| {
                    json!({"status": "supported", "reason": "Resolved session execution lane."})
                });
            }
        }
    }
}

fn projected_mesh_capabilities(
    snapshot: &SessionStateResponse,
    mesh_workspace: &Value,
) -> Option<MeshCapabilityMatrixResource> {
    let mut projected = mesh_workspace
        .get("mesh_capabilities")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for id in MIXED_P1_MESH_FEATURE_CAPABILITY_IDS {
        projected.remove(id);
    }
    projected.remove("mesh.swept.hex");
    insert_session_lane_capabilities(snapshot, &mut projected);
    let fallback_fem_capabilities = if snapshot.capabilities.is_none() {
        let backend = snapshot
            .session
            .resolved_backend
            .as_deref()
            .unwrap_or(snapshot.session.requested_backend.as_str())
            .trim()
            .to_ascii_lowercase();
        let scene_backend = snapshot
            .scene_document
            .as_ref()
            .map(|scene| scene.study.requested_backend.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let is_fem_session = backend.contains("fem")
            || scene_backend.contains("fem")
            || ((backend.is_empty() || backend == "auto") && !scene_backend.contains("fdm"));
        if is_fem_session {
            let raw_device = snapshot
                .session
                .resolved_device
                .as_deref()
                .or_else(|| {
                    snapshot
                        .scene_document
                        .as_ref()
                        .map(|scene| scene.study.requested_device.as_str())
                })
                .unwrap_or(snapshot.session.requested_device.as_str())
                .trim()
                .to_ascii_lowercase();
            let device_key = if raw_device == "gpu" || raw_device == "cuda" {
                "gpu"
            } else {
                "cpu"
            };
            fullmag_runner::capabilities::scratch_authoring_capabilities("fem", device_key, "double")
        } else {
            None
        }
    } else {
        None
    };
    let effective_capabilities = snapshot
        .capabilities
        .as_ref()
        .or(fallback_fem_capabilities.as_ref());
    let feature = |id: &str| {
        effective_capabilities?
            .feature_capabilities
            .get(id)
            .and_then(|capability| {
                serde_json::from_value::<MeshFeatureCapabilityResource>(
                    serde_json::to_value(capability).ok()?,
                )
                .ok()
            })
    };
    let matrix = MeshCapabilityMatrixResource {
        mixed_p1: feature("mesh.topology.mixed_p1"),
        swept_prism: feature("mesh.swept.prism"),
        pyramid_tet: feature("mesh.transition.pyramid_tet"),
        exact_layer_count: feature("mesh.exact_layer_count"),
        additional: {
            for extra_id in [
                "mesh.topology.mixed_p1.v2.disconnected_bodies",
                "mesh.swept.hex",
            ] {
                if let Some(cap) = feature(extra_id) {
                    if let Ok(value) = serde_json::to_value(cap) {
                        projected.insert(extra_id.to_string(), value);
                    }
                }
            }
            projected.into_iter().collect()
        },
    };
    (matrix.mixed_p1.is_some()
        || matrix.swept_prism.is_some()
        || matrix.pyramid_tet.is_some()
        || matrix.exact_layer_count.is_some()
        || !matrix.additional.is_empty())
    .then_some(matrix)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/semantics",
    responses(
        (status = 200, description = "Three-level mesh semantics projection", body = MeshSemanticsResource),
        (status = 404, description = "No active workspace or scene document"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_semantics(
    State(state): State<Arc<AppState>>,
) -> Result<Json<MeshSemanticsResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let scene = current_scene_document(&snapshot)?;
    let universe_config = current_universe_mesh_config(scene)
        .map(serde_json::to_value)
        .transpose()
        .map_err(|error| {
            ApiError::internal(format!(
                "failed to serialize universe mesh semantics config: {error}"
            ))
        })?;
    let shared_domain_config =
        serde_json::to_value(scene.study.authored_shared_domain_mesh()).map_err(|error| {
            ApiError::internal(format!(
                "failed to serialize shared-domain mesh semantics config: {error}"
            ))
        })?;
    let object_configs = scene
        .objects
        .iter()
        .map(|object| {
            let config = optional_json_object_map(
                current_object_mesh_config(object),
                "object mesh semantics config",
            )?;
            Ok(MeshObjectConfigEntryResource {
                object_id: object.id.clone(),
                object_name: object.name.clone(),
                config,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    let solver_mesh = snapshot
        .fem_mesh
        .as_ref()
        .map(|mesh| MeshSolverMeshResource {
            mesh_name: mesh.mesh_name.clone(),
            mesh_id: mesh.mesh_id.clone(),
            topology_fingerprint: mesh.topology_fingerprint().to_owned(),
            generation_id: mesh.generation_id.clone(),
            domain_mesh_mode: mesh.domain_mesh_mode.clone(),
            object_segment_count: mesh.object_segments.len() as u32,
            mesh_part_count: mesh.mesh_parts.len() as u32,
            build_report: mesh
                .build_report
                .as_ref()
                .and_then(|report| typed_shared_domain_build_report_from_ir(&snapshot, report)),
        });
    let mesh_build_diagnostics =
        snapshot
            .mesh_workspace
            .as_ref()
            .map(|workspace| MeshBuildDiagnosticsResource {
                mesh_quality_summary: workspace.get("mesh_quality_summary").cloned(),
                mesh_statistics: workspace_mesh_statistics(workspace, snapshot.fem_mesh.as_deref()),
                last_build_summary: workspace.get("last_build_summary").cloned(),
                mesh_pipeline_status: workspace.get("mesh_pipeline_status").cloned(),
                last_build_error: workspace
                    .get("last_build_error")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
            });
    Ok(Json(MeshSemanticsResource {
        revision: snapshot.mesh_revision,
        universe_config,
        shared_domain_config,
        object_configs,
        solver_mesh,
        mesh_build_diagnostics,
        render_only_controls_do_not_change_solver_domain: true,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/builds/current",
    responses(
        (status = 200, description = "Current active mesh build projection", body = MeshActiveBuildResource),
        (status = 304, description = "Active mesh build projection not modified for the supplied ETag"),
        (status = 404, description = "No active workspace or mesh summary"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_active_build(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let mesh_workspace = current_mesh_workspace(&snapshot)?;
    let provenance = mesh_build_provenance(&snapshot);
    let body = MeshActiveBuildResource {
        revision: snapshot.mesh_build_revision,
        source_scene_revision: provenance.source_scene_revision,
        geometry_realization_revision: provenance.geometry_realization_revision,
        provenance: Some(mesh_build_provenance_resource(
            &snapshot,
            mesh_workspace,
            provenance,
        )),
        published_resources: mesh_build_published_resources(&snapshot, mesh_workspace),
        resolved_policy: first_workspace_value(
            mesh_workspace,
            &[&["resolved_policy"], &["active_build", "resolved_policy"]],
        ),
        policy_diff: mesh_build_policy_diff(mesh_workspace),
        active_build: mesh_workspace.get("active_build").cloned(),
        mesh_pipeline_status: mesh_workspace.get("mesh_pipeline_status").cloned(),
        effective_airbox_target: effective_airbox_target(mesh_workspace, snapshot.fem_mesh.as_deref()),
        effective_per_object_targets: mesh_workspace.get("effective_per_object_targets").cloned(),
        last_build_summary: mesh_workspace.get("last_build_summary").cloned(),
        shared_domain_build_report: typed_shared_domain_build_report(&snapshot, mesh_workspace),
        mixed_layer_topology_rejection: mixed_layer_topology_rejection(mesh_workspace),
        last_build_error: mesh_workspace
            .get("last_build_error")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    };
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "mesh-build-active:{}",
        snapshot.mesh_build_revision
    ));
    Ok(crate::router_v2::handlers::shared::conditional_json_response(&headers, &etag, &body))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/meshing/builds/current/cancel",
    responses(
        (status = 200, description = "Active geometry-only mesh build cancelled", body = MeshBuildCancelResponse),
        (status = 404, description = "No active workspace"),
        (status = 409, description = "No active mesh build is running for this session", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "meshing"
)]
pub async fn cancel_mesh_active_build(
    State(state): State<Arc<AppState>>,
) -> Result<Json<MeshBuildCancelResponse>, ApiError> {
    let context = crate::capture_current_live_request_context(&state).await?;
    let key = (context.session_id.clone(), context.session_epoch);
    let handle = {
        state
            .active_geometry_mesh_builds
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key)
            .cloned()
    }
    .ok_or_else(|| {
        ApiError::conflict_with_code(
            "no_active_mesh_build",
            "no active mesh build is running for this session",
        )
    })?;
    handle.request_cancel();
    let _transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &context).await?;
    let transitioned =
        crate::live_geometry_mesh_build::finalize_geometry_mesh_build_terminal_under_transition(
            &state,
            &context,
            &handle.command_id,
            true,
            None,
        )
        .await?;
    if !transitioned {
        return Err(ApiError::conflict_with_code(
            "no_active_mesh_build",
            "the mesh build has already completed",
        ));
    }
    Ok(Json(MeshBuildCancelResponse {
        cancelled: true,
        command_id: handle.command_id,
        status: "cancelled".to_string(),
    }))
}

fn mesh_build_provenance_resource(
    snapshot: &SessionStateResponse,
    mesh_workspace: &Value,
    provenance: MeshBuildProvenance,
) -> MeshBuildProvenanceResource {
    MeshBuildProvenanceResource {
        command_id: first_workspace_string(
            mesh_workspace,
            &[
                &["active_build", "command_id"],
                &["last_build_summary", "command_id"],
            ],
        ),
        build_id: first_workspace_string(
            mesh_workspace,
            &[
                &["active_build", "build_id"],
                &["last_build_summary", "build_id"],
            ],
        ),
        mesh_revision: Some(snapshot.mesh_revision),
        source_scene_revision: first_workspace_u64(
            mesh_workspace,
            &[
                &["active_build", "source_scene_revision"],
                &["last_build_summary", "source_scene_revision"],
            ],
        )
        .or(provenance.source_scene_revision),
        geometry_realization_revision: first_workspace_u64(
            mesh_workspace,
            &[
                &["active_build", "geometry_realization_revision"],
                &["last_build_summary", "geometry_realization_revision"],
                &[
                    "last_build_summary",
                    "geometry_realization",
                    "realization_revision",
                ],
            ],
        )
        .or(provenance.geometry_realization_revision),
        requested_policy_revision: first_workspace_u64(
            mesh_workspace,
            &[
                &["active_build", "requested_policy_revision"],
                &["last_build_summary", "requested_policy_revision"],
            ],
        ),
        completed_at_unix_ms: first_workspace_u128(
            mesh_workspace,
            &[
                &["active_build", "completed_at_unix_ms"],
                &["last_build_summary", "completed_at_unix_ms"],
            ],
        ),
        duration_ms: first_workspace_u64(
            mesh_workspace,
            &[
                &["active_build", "duration_ms"],
                &["last_build_summary", "duration_ms"],
            ],
        ),
    }
}

fn mesh_build_published_resources(
    snapshot: &SessionStateResponse,
    mesh_workspace: &Value,
) -> Option<MeshBuildPublishedResourcesResource> {
    if let Some(value) = first_workspace_value(
        mesh_workspace,
        &[
            &["published_resources"],
            &["active_build", "published_resources"],
            &["last_build_summary", "published_resources"],
        ],
    ) {
        if let Ok(resource) = serde_json::from_value(value) {
            return Some(resource);
        }
    }
    if snapshot.mesh_revision == 0 && snapshot.mesh_build_revision == 0 {
        return None;
    }
    Some(MeshBuildPublishedResourcesResource {
        mesh_revision: Some(snapshot.mesh_revision),
        mesh_build_revision: Some(snapshot.mesh_build_revision),
        manifest: Some("/v2/sessions/current/meshing/meshes/shared-domain/manifest".to_string()),
        quality: Some("/v2/sessions/current/meshing/meshes/shared-domain/quality".to_string()),
        realized_size_fields: Some(
            "/v2/sessions/current/meshing/meshes/shared-domain/realized-size-fields".to_string(),
        ),
    })
}

fn mesh_build_policy_diff(mesh_workspace: &Value) -> Option<Vec<MeshBuildPolicyDiffResource>> {
    first_workspace_value(
        mesh_workspace,
        &[&["policy_diff"], &["active_build", "policy_diff"]],
    )
    .and_then(|value| serde_json::from_value(value).ok())
}

/// An attached IR report belongs to its topology. A workspace projection
/// needs its own publication identity before it can stand in for that report.
/// Projects saved before the live mesh was persisted can still expose their
/// standalone historical report, without a current generation identifier.
fn workspace_describes_displayed_mesh(snapshot: &SessionStateResponse, workspace: &Value) -> bool {
    let Some(mesh) = snapshot.fem_mesh.as_deref() else { return true };
    let Some(generation) = mesh.generation_id.as_deref().filter(|id| !id.trim().is_empty()) else {
        return false;
    };
    let summary = &workspace["last_build_summary"];
    let mut matched = false;
    for document in [
        workspace, summary, &workspace["mesh_summary"], &workspace["shared_domain_build_report"],
        &summary["shared_domain_build_report"], &workspace["shared_domain_report"],
        &workspace["shared_domain_report"]["shared_domain_build_report"],
        &workspace["size_fields_realized"], &workspace["realized_size_fields"],
        &summary["size_fields_realized"], &summary["realized_size_fields"],
    ] {
        for key in ["generation_id", "mesh_generation_id"] {
            if let Some(value) = document.get(key).filter(|v| !v.is_null()) {
                if value.as_str() != Some(generation) {
                    return false;
                }
                matched = true;
            }
        }
    }
    matched && workspace["geometry_input_binding"]["generation_id"]
        .as_str().is_none_or(|id| id == generation)
}

fn typed_shared_domain_build_report(
    snapshot: &SessionStateResponse,
    mesh_workspace: &Value,
) -> Option<MeshSharedDomainBuildReportResource> {
    // An existing current report is authoritative even when projection rejects
    // it. Older workspace metadata must not hide a conflicting certificate.
    if let Some(report) = snapshot.fem_mesh.as_ref().and_then(|mesh| mesh.build_report.as_ref()) {
        return typed_shared_domain_build_report_from_ir(snapshot, report);
    }
    if !workspace_describes_displayed_mesh(snapshot, mesh_workspace) {
        return None;
    }
    let value = first_workspace_value(
        mesh_workspace,
        &[
            &["shared_domain_build_report"],
            &["last_build_summary", "shared_domain_build_report"],
            &["shared_domain_report", "shared_domain_build_report"],
        ],
    )?;
    match serde_json::from_value::<fullmag_ir::FemSharedDomainBuildReportIR>(value.clone()) {
        Ok(report) => typed_shared_domain_build_report_from_ir(snapshot, &report),
        // Compatibility applies only to a resource-shaped document. A parsed
        // IR report rejected by its projection must never be reinterpreted.
        Err(_) => serde_json::from_value(value).ok(),
    }
}

fn cell_type_family_name(cell_type: fullmag_ir::FemCellTypeIR) -> &'static str {
    match cell_type {
        fullmag_ir::FemCellTypeIR::Tet4 => "tet4",
        fullmag_ir::FemCellTypeIR::Prism6 => "prism6",
        fullmag_ir::FemCellTypeIR::Pyramid5 => "pyramid5",
        fullmag_ir::FemCellTypeIR::Hex8 => "hex8",
    }
}

fn facet_type_family_name(facet_type: fullmag_ir::FemFacetTypeIR) -> &'static str {
    match facet_type {
        fullmag_ir::FemFacetTypeIR::Tri3 => "tri3",
        fullmag_ir::FemFacetTypeIR::Quad4 => "quad4",
    }
}

fn facet_role_name(role: fullmag_ir::FemFacetRoleIR) -> &'static str {
    match role {
        fullmag_ir::FemFacetRoleIR::Exterior => "exterior",
        fullmag_ir::FemFacetRoleIR::MaterialInterface => "material_interface",
        fullmag_ir::FemFacetRoleIR::PeriodicSeam => "periodic_seam",
    }
}

fn mesh_has_non_tet4_cells(mesh: &FemMeshPayload) -> bool {
    mesh.cells
        .types
        .iter()
        .any(|cell_type| *cell_type != fullmag_ir::FemCellTypeIR::Tet4)
}

fn mesh_cell_family_counts(mesh: &FemMeshPayload) -> BTreeMap<String, u64> {
    let mut counts = BTreeMap::new();
    for cell_type in &mesh.cells.types {
        *counts
            .entry(cell_type_family_name(*cell_type).to_string())
            .or_default() += 1;
    }
    counts
}

fn mesh_facet_counts_by_role(mesh: &FemMeshPayload) -> BTreeMap<String, BTreeMap<String, u64>> {
    let mut counts: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    for (facet_type, role) in mesh.facets.types.iter().zip(mesh.facets.roles.iter()) {
        *counts
            .entry(facet_role_name(*role).to_string())
            .or_default()
            .entry(facet_type_family_name(*facet_type).to_string())
            .or_default() += 1;
    }
    counts
}

fn typed_shared_domain_build_report_from_ir(
    snapshot: &SessionStateResponse,
    report: &fullmag_ir::FemSharedDomainBuildReportIR,
) -> Option<MeshSharedDomainBuildReportResource> {
    let mut resource = MeshSharedDomainBuildReportResource::from_ir(report)?;
    if let Some(mesh) = snapshot.fem_mesh.as_ref() {
        let is_swept_hex_mode = matches!(
            report.build_mode.as_str(),
            "swept_hex_mixed_shared_domain" | "swept_hex_pure_shared_domain"
        );
        let is_multi_object_mixed_mode =
            report.build_mode == "conformal_occ_multi_object_mixed";
        if resource.element_counts_by_type.is_empty()
            && (mesh_has_non_tet4_cells(mesh)
                || is_swept_hex_mode
                || is_multi_object_mixed_mode)
        {
            resource.element_counts_by_type = mesh_cell_family_counts(mesh);
            if resource.facet_counts_by_type_and_role.is_empty() && !mesh.facets.types.is_empty() {
                resource.facet_counts_by_type_and_role = mesh_facet_counts_by_role(mesh);
            }
            resource.topology_schema_version = Some(2);
        }
        if is_multi_object_mixed_mode && resource.mixed_topology_provenance.is_none() {
            let requested_device = snapshot
                .scene_document
                .as_ref()
                .map(|scene| scene.study.requested_device.clone())
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| snapshot.session.requested_device.clone());
            let has_hex = resource
                .element_counts_by_type
                .get("hex8")
                .copied()
                .unwrap_or(0)
                > 0;
            let has_prism = resource
                .element_counts_by_type
                .get("prism6")
                .copied()
                .unwrap_or(0)
                > 0;
            let resolved_topology = match (has_hex, has_prism) {
                (true, true) => "mixed_hex_prism_pyramid_tet",
                (true, false) => "mixed_hex_pyramid_tet",
                (false, true) => "mixed_prism_pyramid_tet",
                (false, false) => "mixed_p1",
            };
            resource.mixed_topology_provenance = Some(MeshMixedTopologyProvenanceResource {
                requested_topology: "multi_object_mixed".to_string(),
                resolved_topology: resolved_topology.to_string(),
                accepted_certificate_fingerprint: mesh.topology_fingerprint().to_string(),
                requested_device,
                precision: snapshot
                    .session
                    .resolved_precision
                    .clone()
                    .unwrap_or_else(|| "double".to_string()),
                capability_status: "supported".to_string(),
                capability_reason: Some(
                    "Conformal OCC multi-object mixed topology mesh realized with conforming interfaces."
                        .to_string(),
                ),
            });
        }
        if is_swept_hex_mode {
            let swept_status = report.operation_statuses.iter().find(|status| {
                status.kind == "swept_prism"
                    || status.actual_method.as_deref() == Some("swept_hex")
            });
            let details = swept_status.map(|s| &s.details);
            let layers = details
                .and_then(|d| d.get("through_thickness_elements"))
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(1);
            let requested_dir = details
                .and_then(|d| d.get("requested_sweep_direction"))
                .and_then(Value::as_str)
                .unwrap_or("auto")
                .to_string();
            let resolved_dir = details
                .and_then(|d| d.get("resolved_sweep_direction"))
                .and_then(Value::as_str)
                .unwrap_or("z")
                .to_string();
            let transition_policy = if report.build_mode == "swept_hex_pure_shared_domain" {
                "pure_hex"
            } else {
                "pyramid_to_tetrahedra"
            };
            if resource.requested_layered_policy.is_none() {
                resource.requested_layered_policy = Some(MeshLayeredPolicyResource {
                    topology: "hexahedral".to_string(),
                    sweep_direction: requested_dir,
                    layers,
                    node_planes: layers.saturating_add(1),
                    transition_policy: transition_policy.to_string(),
                    exact_layer_count: true,
                });
            }
            if resource.resolved_layered_policy.is_none() {
                resource.resolved_layered_policy = Some(MeshLayeredPolicyResource {
                    topology: "hexahedral".to_string(),
                    sweep_direction: resolved_dir,
                    layers,
                    node_planes: layers.saturating_add(1),
                    transition_policy: transition_policy.to_string(),
                    exact_layer_count: true,
                });
            }
            if resource.mixed_topology_provenance.is_none() {
                let requested_device = snapshot
                    .scene_document
                    .as_ref()
                    .map(|scene| scene.study.requested_device.clone())
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| snapshot.session.requested_device.clone());
                let resolved_topology = if report.build_mode == "swept_hex_pure_shared_domain" {
                    "pure_hex"
                } else {
                    "mixed_hex_pyramid_tet"
                };
                resource.mixed_topology_provenance = Some(MeshMixedTopologyProvenanceResource {
                    requested_topology: "swept_hex".to_string(),
                    resolved_topology: resolved_topology.to_string(),
                    accepted_certificate_fingerprint: mesh.topology_fingerprint().to_string(),
                    requested_device,
                    precision: snapshot
                        .session
                        .resolved_precision
                        .clone()
                        .unwrap_or_else(|| "double".to_string()),
                    capability_status: "supported".to_string(),
                    capability_reason: Some(
                        "Swept hexahedral shared-domain mesh realized with conforming topology."
                            .to_string(),
                    ),
                });
            }
        }
    }
    if let Some(provenance) = resource.mixed_topology_provenance.as_mut() {
        if provenance.capability_reason.is_none() {
            let capability_id = if report.mixed_layer_topology_certificate_v2.is_some() {
                "mesh.topology.mixed_p1.v2.disconnected_bodies"
            } else if matches!(
                report.build_mode.as_str(),
                "swept_hex_mixed_shared_domain" | "swept_hex_pure_shared_domain"
            ) {
                "mesh.swept.hex"
            } else {
                "mesh.topology.mixed_p1"
            };
            provenance.capability_reason = snapshot
                .capabilities
                .as_ref()
                .and_then(|capabilities| capabilities.feature_capabilities.get(capability_id))
                .map(|capability| capability.reason.clone());
        }
    }
    Some(resource)
}

fn mixed_layer_topology_rejection(
    mesh_workspace: &Value,
) -> Option<MeshMixedLayerTopologyRejectionResource> {
    first_workspace_value(
        mesh_workspace,
        &[
            &["last_build_summary", "mixed_layer_topology_rejection"],
            &["mixed_layer_topology_rejection"],
        ],
    )
    .and_then(|value| serde_json::from_value(value).ok())
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/builds",
    responses(
        (status = 200, description = "Mesh build history", body = MeshBuildHistoryResource),
        (status = 304, description = "Mesh build history not modified for the supplied ETag"),
        (status = 404, description = "No active workspace or mesh summary"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_build_history(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let mesh_workspace = current_mesh_workspace(&snapshot)?;
    let history = mesh_workspace
        .get("mesh_history")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let body = MeshBuildHistoryResource {
        revision: snapshot.mesh_build_revision,
        history,
    };
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "mesh-build-history:{}",
        snapshot.mesh_build_revision
    ));
    Ok(crate::router_v2::handlers::shared::conditional_json_response(&headers, &etag, &body))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/builds/latest-successful",
    responses(
        (status = 200, description = "Last successful mesh build projection", body = MeshLastSuccessfulBuildResource),
        (status = 304, description = "Last successful mesh build projection not modified for the supplied ETag"),
        (status = 404, description = "No active workspace or mesh summary"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_last_successful_build(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let mesh_workspace = current_mesh_workspace(&snapshot)?;
    let provenance = mesh_build_provenance(&snapshot);
    let body = MeshLastSuccessfulBuildResource {
        revision: snapshot.mesh_build_revision,
        source_scene_revision: provenance.source_scene_revision,
        geometry_realization_revision: provenance.geometry_realization_revision,
        last_success: mesh_workspace.get("last_build_summary").cloned(),
        effective_airbox_target: effective_airbox_target(mesh_workspace, snapshot.fem_mesh.as_deref()),
        effective_per_object_targets: mesh_workspace.get("effective_per_object_targets").cloned(),
        last_build_error: mesh_workspace
            .get("last_build_error")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
    };
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "mesh-build-last-success:{}",
        snapshot.mesh_build_revision
    ));
    Ok(crate::router_v2::handlers::shared::conditional_json_response(&headers, &etag, &body))
}

#[derive(Deserialize)]
struct AirboxPilotResult {
    bounds_m: [[f64; 3]; 2],
    converged: bool,
    maximum_ratio: Option<f64>,
    mesh_proposal: Option<MeshAirboxSizingProposal>,
}

static AIRBOX_PILOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

#[utoipa::path(
    post,
    path = "/v2/sessions/current/meshing/estimates/airbox",
    request_body = MeshAirboxEstimateRequest,
    responses(
        (status = 200, description = "Airbox estimate for the committed scene, in metres", body = MeshAirboxEstimateResource),
        (status = 404, description = "No active scene"),
        (status = 409, description = "The requested scene or session changed"),
        (status = 422, description = "The model does not support the FEM airbox pilot"),
        (status = 429, description = "Another airbox estimate is running"),
    ),
    tag = "meshing"
)]
pub async fn estimate_mesh_airbox(
    State(state): State<Arc<AppState>>,
    Json(request): Json<MeshAirboxEstimateRequest>,
) -> Result<Json<MeshAirboxEstimateResource>, ApiError> {
    // A pilot can build a large temporary mesh. Hold the permit in the blocking
    // task so a disconnected client cannot start another pilot on top of it.
    let stale = || {
        ApiError::conflict_with_code(
            "airbox_estimate_stale",
            "The scene changed. Estimate the airbox again.",
        )
    };
    let (snapshot, context) = current_snapshot_with_context(&state).await?;
    let scene = current_scene_document(&snapshot)?;
    if scene.revision != request.expected_scene_revision {
        return Err(stale());
    }
    let permit = AIRBOX_PILOT.try_acquire().map_err(|_| {
        ApiError::too_many_requests_with_code(
            "airbox_estimate_busy",
            "An airbox estimate is already running.",
        )
    })?;
    let scene = scene.clone();
    let workspace_root = state.current_workspace_root.clone();
    let asset_root = crate::imported_geometry_sources::script_asset_root(
        &snapshot.session.script_path,
        &workspace_root,
    );
    drop(snapshot);
    let repo_root = state.repo_root.clone();
    let cancel = crate::types::PythonHelperCancelHandle::new();
    struct AirboxCancelOnDrop(crate::types::PythonHelperCancelHandle);
    impl Drop for AirboxCancelOnDrop {
        fn drop(&mut self) {
            self.0.request_cancel();
        }
    }
    let _cancel_guard = AirboxCancelOnDrop(cancel.clone());
    let output = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let scene = crate::imported_geometry_sources::snapshot_pinned_stl_sources(
            &repo_root,
            &workspace_root,
            Some(&asset_root),
            &scene,
        )?;
        crate::script::estimate_airbox_for_scene_cancellable(
            &repo_root,
            &asset_root,
            &scene,
            request.include_mesh_proposal,
            &cancel,
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("airbox estimate task failed: {error}")))??;
    drop(_cancel_guard);

    let (latest, latest_context) = current_snapshot_with_context(&state).await?;
    if latest_context != context
        || current_scene_document(&latest)?.revision != request.expected_scene_revision
    {
        return Err(stale());
    }
    if output.status.code() == Some(3) {
        let message = serde_json::from_slice::<Value>(&output.stdout)
            .ok()
            .and_then(|error| error.get("message")?.as_str().map(str::to_owned))
            .unwrap_or_else(|| "This scene does not support airbox estimation.".to_string());
        return Err(ApiError::unprocessable_with_code(
            "airbox_estimate_unsupported",
            message,
        ));
    }
    if !output.status.success() {
        return Err(ApiError::internal("The FEM airbox pilot failed."));
    }
    let pilot: AirboxPilotResult = serde_json::from_slice(&output.stdout)
        .map_err(|error| ApiError::internal(format!("invalid airbox estimate: {error}")))?;
    if pilot.mesh_proposal.is_some() != request.include_mesh_proposal {
        return Err(ApiError::internal("The airbox pilot returned an unexpected proposal mode."));
    }
    let [low, high] = pilot.bounds_m;
    if (0..3).any(|axis| high[axis] <= low[axis] || !(high[axis] - low[axis]).is_finite())
        || pilot
            .maximum_ratio
            .is_some_and(|ratio| !ratio.is_finite() || ratio < 0.0)
        || (pilot.converged && !pilot.maximum_ratio.is_some_and(|ratio| ratio <= 1.0))
    {
        return Err(ApiError::internal(
            "Inconsistent airbox pilot measurements.",
        ));
    }
    Ok(Json(MeshAirboxEstimateResource {
        scene_revision: request.expected_scene_revision,
        bounds_min_m: low,
        bounds_max_m: high,
        converged: pilot.converged,
        maximum_ratio: pilot.maximum_ratio,
        mesh_proposal: pilot.mesh_proposal,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/policies/universe",
    responses(
        (status = 200, description = "Current universe mesh config", body = MeshUniverseConfigResource),
        (status = 404, description = "No active workspace or scene document"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_universe_config(
    State(state): State<Arc<AppState>>,
) -> Result<Json<MeshUniverseConfigResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let scene = current_scene_document(&snapshot)?;
    let config_state = current_universe_mesh_config(scene);
    let effective_config = Some(json_object_map(
        effective_universe_mesh_config(config_state)?,
        "effective universe mesh config",
    )?);
    let config = optional_json_object_map(config_state, "universe mesh config")?;
    Ok(Json(MeshUniverseConfigResource {
        revision: snapshot.mesh_revision,
        config,
        effective_config,
    }))
}

#[utoipa::path(
    put,
    path = "/v2/sessions/current/meshing/policies/universe",
    request_body = MeshUniverseConfigReplaceRequest,
    responses(
        (status = 200, description = "Committed universe mesh config", body = MeshUniverseConfigResource),
        (status = 400, description = "Invalid universe mesh config payload"),
        (status = 404, description = "No active workspace"),
        (status = 409, description = "Universe mesh config changed since the expected revision"),
    ),
    tag = "meshing"
)]
pub async fn replace_mesh_universe_config(
    State(state): State<Arc<AppState>>,
    Json(req): Json<MeshUniverseConfigReplaceRequest>,
) -> Result<Json<MeshUniverseConfigResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let config: ScriptBuilderUniverseState =
        serde_json::from_value(serde_json::to_value(req.config).map_err(|error| {
            ApiError::bad_request(format!("invalid universe mesh config payload: {error}"))
        })?)
        .map_err(|error| {
            ApiError::bad_request(format!("invalid universe mesh config payload: {error}"))
        })?;
    let mut scene =
        crate::get_or_load_current_live_scene_document_for_context(&state, &request_context)
            .await?;
    // The declared universe and the universe mesh policy are one authored
    // value; the scene lowering rejects a document where they differ, so a
    // second Airbox edit must update both (as the authoring routes do).
    scene.study.universe_mesh = Some(config.clone());
    scene.universe = Some(config.clone());
    // Scene hydration can acquire the transition guard. Check the revision only
    // after hydration, and hold the guard through the commit and revision read.
    let transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    if let Some(expected) = req.expected_revision {
        let current = state.current_live_state.read().await;
        let revision = current.as_ref().ok_or_else(crate::missing_current_live_workspace_error)?.mesh_revision;
        if revision != expected {
            return Err(ApiError::conflict_with_code(
                "universe_mesh_policy_stale_revision",
                format!(
                    "universe mesh policy changed since revision {expected} (current {revision}); refresh before applying"
                ),
            ));
        }
    }
    let committed = crate::commit_current_live_scene_document_for_context_under_transition_lock(
        &state,
        &request_context,
        scene,
        &transition,
    ).await?;
    let revision = state.current_live_state.read().await.as_ref()
        .ok_or_else(crate::missing_current_live_workspace_error)?.mesh_revision;
    drop(transition);
    let config = current_universe_mesh_config(&committed)
        .ok_or_else(|| ApiError::internal("committed universe mesh config missing"))?;
    let effective_config = Some(json_object_map(
        effective_universe_mesh_config(Some(config))?,
        "effective committed universe mesh config",
    )?);
    let config = json_object_map(
        serde_json::to_value(config).map_err(|error| {
            ApiError::internal(format!(
                "failed to serialize committed universe mesh config: {error}"
            ))
        })?,
        "committed universe mesh config",
    )?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(MeshUniverseConfigResource {
        revision,
        config: Some(config),
        effective_config,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/universe/report",
    responses(
        (status = 200, description = "Universe mesh report", body = MeshUniverseReportResource),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_universe_report(
    State(state): State<Arc<AppState>>,
) -> Result<Json<MeshUniverseReportResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let scene = current_scene_document(&snapshot)?;
    let mesh_workspace = current_mesh_workspace(&snapshot)?;
    let report = Some(json!({
        "config": current_universe_mesh_config(scene),
        "effective_airbox_target": effective_airbox_target(mesh_workspace, snapshot.fem_mesh.as_deref()),
        "shared_interface_node_count": snapshot.fem_mesh.as_deref().and_then(super::airbox_evidence::shared_interface_node_count),
        "mesh_summary": mesh_workspace.get("mesh_summary").cloned().unwrap_or(Value::Null),
        "last_build_summary": mesh_workspace.get("last_build_summary").cloned().unwrap_or(Value::Null),
    }));
    Ok(Json(MeshUniverseReportResource {
        revision: snapshot.mesh_revision,
        report,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/universe/quality",
    responses(
        (status = 200, description = "Universe mesh quality projection", body = MeshUniverseQualityResource),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_universe_quality(
    State(state): State<Arc<AppState>>,
) -> Result<Json<MeshUniverseQualityResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let mesh_workspace = current_mesh_workspace(&snapshot)?;
    let quality = Some(universe_quality(mesh_workspace, snapshot.fem_mesh.as_deref()));
    Ok(Json(MeshUniverseQualityResource {
        revision: snapshot.mesh_revision,
        quality,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/policies/shared-domain",
    responses(
        (status = 200, description = "Current shared-domain mesh config", body = MeshSharedDomainConfigResource),
        (status = 404, description = "No active workspace or scene document"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_shared_domain_config(
    State(state): State<Arc<AppState>>,
) -> Result<Json<MeshSharedDomainConfigResource>, ApiError> {
    let (snapshot, request_context) = current_snapshot_with_context(&state).await?;
    let scene = current_scene_document(&snapshot)?;
    let config = json_object_map(
        serde_json::to_value(scene.study.authored_shared_domain_mesh()).map_err(|error| {
            ApiError::internal(format!(
                "failed to serialize shared-domain mesh config: {error}"
            ))
        })?,
        "shared-domain mesh config",
    )?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(MeshSharedDomainConfigResource {
        revision: snapshot.mesh_revision,
        config,
    }))
}

#[utoipa::path(
    put,
    path = "/v2/sessions/current/meshing/policies/shared-domain",
    request_body = MeshSharedDomainConfigReplaceRequest,
    responses(
        (status = 200, description = "Committed shared-domain mesh config", body = MeshSharedDomainConfigResource),
        (status = 400, description = "Invalid shared-domain mesh config payload"),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn replace_mesh_shared_domain_config(
    State(state): State<Arc<AppState>>,
    Json(req): Json<MeshSharedDomainConfigReplaceRequest>,
) -> Result<Json<MeshSharedDomainConfigResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let config: ScriptBuilderMeshState =
        serde_json::from_value(serde_json::to_value(req.config).map_err(|error| {
            ApiError::bad_request(format!(
                "invalid shared-domain mesh config payload: {error}"
            ))
        })?)
        .map_err(|error| {
            ApiError::bad_request(format!(
                "invalid shared-domain mesh config payload: {error}"
            ))
        })?;
    let mut scene =
        crate::get_or_load_current_live_scene_document_for_context(&state, &request_context)
            .await?;
    scene.study.shared_domain_mesh = config.clone();
    scene.study.mesh_defaults = config.clone();
    let committed =
        crate::commit_current_live_scene_document_for_context(&state, &request_context, scene)
            .await?;
    let config = json_object_map(
        serde_json::to_value(&committed.study.shared_domain_mesh).map_err(|error| {
            ApiError::internal(format!(
                "failed to serialize committed shared-domain mesh config: {error}"
            ))
        })?,
        "committed shared-domain mesh config",
    )?;
    let revision = current_snapshot(&state).await?.mesh_revision;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(MeshSharedDomainConfigResource { revision, config }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/shared-domain/report",
    responses(
        (status = 200, description = "Shared-domain mesh report", body = MeshSharedDomainReportResource),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_shared_domain_report(
    State(state): State<Arc<AppState>>,
) -> Result<Json<MeshSharedDomainReportResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let workspace = current_mesh_workspace(&snapshot)?;
    let mesh_workspace = if workspace_describes_displayed_mesh(&snapshot, workspace) {
        workspace
    } else {
        &Value::Null
    };
    let mut build = typed_shared_domain_build_report(&snapshot, workspace);
    let fields = projected_size_fields(&snapshot, workspace, build.as_mut());
    let mut report = json!({
        "mesh_generation_id": snapshot.fem_mesh.as_ref().and_then(|mesh| mesh.generation_id.as_deref()),
        "mesh_summary": mesh_workspace.get("mesh_summary").cloned().unwrap_or(Value::Null),
        "mesh_statistics": workspace_mesh_statistics(mesh_workspace, snapshot.fem_mesh.as_deref()).unwrap_or(Value::Null),
        "mesh_cost_report": mesh_workspace.get("mesh_cost_report").cloned().unwrap_or(Value::Null),
        "mesh_pipeline_status": mesh_workspace.get("mesh_pipeline_status").cloned().unwrap_or(Value::Null),
        "last_build_summary": mesh_workspace.get("last_build_summary").cloned().unwrap_or(Value::Null),
    });
    if let Some(build_report) = build {
        if let Some(automatic) = build_report
            .operation_statuses
            .iter()
            .find(|status| status.kind == "automatic_mesh")
        {
            report["automatic_mesh"] = json!(automatic.details);
            report["source_scene_revision"] = json!(recorded_mesh_source_revision(mesh_workspace));
        }
        if let (Some(target), Ok(Value::Object(fields))) =
            (report.as_object_mut(), serde_json::to_value(build_report))
        {
            target.extend(fields);
        }
    }
    if fields.source.as_deref() == Some("unavailable") {
        report["size_fields_unavailable_reason"] = json!(fields.reason);
    } else {
        // Explicit zero survives the typed report's skip_serializing_if.
        report["size_fields_realized"] = json!(fields.fields);
    }
    Ok(Json(MeshSharedDomainReportResource {
        revision: snapshot.mesh_revision,
        report: Some(report),
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/shared-domain/quality",
    responses(
        (status = 200, description = "Shared-domain mesh quality", body = MeshSharedDomainQualityResource),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_shared_domain_quality(
    State(state): State<Arc<AppState>>,
) -> Result<Json<MeshSharedDomainQualityResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let mesh_workspace = current_mesh_workspace(&snapshot)?;
    Ok(Json(MeshSharedDomainQualityResource {
        revision: snapshot.mesh_revision,
        quality: mesh_workspace.get("mesh_quality_summary").cloned(),
    }))
}

// The quadratic carrier in MeshIR is defined only for Tet4 corner topology.
// Linear mixed cells have their own canonical decomposition and measurements.
fn validate_quadratic_topology(
    mesh: &FemMeshPayload,
    resource_label: &str,
) -> Result<(), ApiError> {
    if mesh.quadratic_geometry.is_some()
        && mesh
            .cells
            .types
            .iter()
            .any(|kind| *kind != fullmag_ir::FemCellTypeIR::Tet4)
    {
        return Err(ApiError::conflict_with_code(
            MIXED_TOPOLOGY_NOT_SUPPORTED,
            format!("{resource_label} supports quadratic geometry for tet4-only topology"),
        ));
    }
    Ok(())
}

fn cross_section_tetrahedral_decomposition(
    mesh: &FemMeshPayload,
    resource_label: &str,
) -> Result<(Vec<[u32; 4]>, Vec<u32>, Vec<u32>), ApiError> {
    validate_quadratic_topology(mesh, resource_label)?;
    if mesh.cells.types.is_empty() {
        return Err(ApiError::conflict(format!(
            "{resource_label} requires non-empty FEM cell topology"
        )));
    }
    let mut tets = Vec::with_capacity(mesh.cells.types.len());
    let mut markers = Vec::with_capacity(mesh.cells.types.len());
    let mut parent_ordinals = Vec::with_capacity(mesh.cells.types.len());
    for (ordinal, cell_type) in mesh.cells.types.iter().copied().enumerate() {
        let nodes = mesh.cells.item_nodes(ordinal).ok_or_else(|| {
            ApiError::conflict(format!(
                "{resource_label} has invalid connectivity range for cell {ordinal}"
            ))
        })?;
        if nodes.len() != cell_type.arity() {
            return Err(ApiError::conflict(format!(
                "{resource_label} cell {ordinal} has arity {}, expected {}",
                nodes.len(),
                cell_type.arity()
            )));
        }
        let marker = mesh.element_markers.get(ordinal).copied().unwrap_or(0);
        for local_tet in super::mesh_cell_geometry::canonical_cell_tets(cell_type) {
            tets.push([
                nodes[local_tet[0]],
                nodes[local_tet[1]],
                nodes[local_tet[2]],
                nodes[local_tet[3]],
            ]);
            markers.push(marker);
            parent_ordinals.push(ordinal as u32);
        }
    }
    Ok((tets, markers, parent_ordinals))
}

fn remap_overlay_parent_elements(
    overlay: &mut crate::fem_slice_overlay::FemSliceOverlay,
    parent_ordinals: &[u32],
) {
    for polygon in &mut overlay.polygons {
        if let Some(&parent) = parent_ordinals.get(polygon.parent_element_id as usize) {
            polygon.parent_element_id = parent;
        }
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/shared-domain/cross-section",
    params(MeshSharedDomainCrossSectionQuery),
    responses(
        (status = 200, description = "Binary shared-domain FEM cross-section geometry (FMCS)", content_type = "application/octet-stream"),
        (status = 304, description = "Cross-section geometry not modified for the supplied ETag"),
        (status = 204, description = "Not applicable (FDM)"),
        (status = 404, description = "No active workspace"),
        (status = 409, description = "FEM topology unavailable or quadratic geometry is incompatible with non-Tet4 cells", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_shared_domain_cross_section(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<MeshSharedDomainCrossSectionQuery>,
) -> Result<axum::response::Response, ApiError> {
    if !query.position_percent.is_finite()
        || query.position_percent < 0.0
        || query.position_percent > 100.0
    {
        return Err(ApiError::bad_request(
            "invalid_query: position_percent must be finite and in [0, 100]",
        ));
    }

    let (snapshot, request_context) = current_snapshot_with_context(&state).await?;
    let Some(mesh) = snapshot.fem_mesh.as_ref() else {
        crate::validate_current_live_request_context(&state, &request_context).await?;
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let (elements, element_markers, parent_ordinals) =
        cross_section_tetrahedral_decomposition(mesh, "cross-section")?;
    let cut_norm = query.position_percent / 100.0;
    let resolved = resolve_slice_query(
        &FieldSliceQuery {
            plane: query.plane,
            component: None,
            cut_world: None,
            cut_norm: Some(cut_norm),
            x_size: None,
            y_size: None,
            max_points: None,
            include_arrows: None,
            arrow_every: None,
            max_arrows: None,
        },
        1,
    )?;
    let mut overlay = collect_fem_slice_overlay(
        FemSliceOverlayInput {
            nodes: &mesh.nodes,
            elements: &elements,
            element_markers: &element_markers,
        },
        &resolved,
    )?;
    remap_overlay_parent_elements(&mut overlay, &parent_ordinals);
    let include_polygons = query.include_polygons.unwrap_or(true);
    let include_wireframe = query.include_wireframe.unwrap_or(true);
    let binary = serialize_cross_section_fmcs(&overlay, include_polygons, include_wireframe);
    let generation_id = mesh.generation_id.as_deref().unwrap_or("no-generation");
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "mesh-shared-domain-cross-section:{}:{generation_id}:{}:{:.17e}:{}:{}:fmcs-v2",
        snapshot.mesh_revision,
        overlay.plane.as_str(),
        overlay.cut_norm,
        include_polygons,
        include_wireframe,
    ));
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(crate::router_v2::handlers::shared::conditional_binary_response(&headers, &etag, binary))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/shared-domain/cross-section/image",
    params(MeshSharedDomainCrossSectionImageQuery),
    responses(
        (status = 200, description = "Server-rendered shared-domain FEM cross-section image", content_type = "image/png"),
        (status = 304, description = "Cross-section image not modified for the supplied ETag"),
        (status = 204, description = "No FEM mesh or no data for the requested metric"),
        (status = 400, description = "Invalid query parameters"),
        (status = 404, description = "No active workspace"),
        (status = 409, description = "FEM topology unavailable or quadratic geometry is incompatible with non-Tet4 cells (image)", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_shared_domain_cross_section_image(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<MeshSharedDomainCrossSectionImageQuery>,
) -> Result<axum::response::Response, ApiError> {
    let color_scale = query.color_scale.unwrap_or_default();
    let resolution = query.resolution.unwrap_or(1024);
    let rotation_degrees = query.rotation_degrees.unwrap_or(0.0);
    let wireframe = query.wireframe.unwrap_or(true);
    let legend = query.legend.unwrap_or(true);
    let shrink_factor = query.shrink_factor.unwrap_or(1.0);
    let edge_width = query.edge_width.unwrap_or(1.5);
    let dpr = query.dpr.unwrap_or(1.0);
    validate_cross_section_image_query(
        query.position_percent,
        resolution,
        rotation_degrees,
        shrink_factor,
        edge_width,
        dpr,
    )?;

    let (snapshot, request_context) = current_snapshot_with_context(&state).await?;
    let Some(mesh) = snapshot.fem_mesh.as_ref() else {
        crate::validate_current_live_request_context(&state, &request_context).await?;
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let (elements, element_markers, parent_ordinals) =
        cross_section_tetrahedral_decomposition(mesh, "cross-section image")?;
    let expected_topology_fingerprint = mesh.topology_fingerprint().to_owned();
    let artifact = snapshot
        .mesh_workspace
        .as_ref()
        .map(|workspace| {
            read_mesh_quality_data_artifact(workspace, Some(expected_topology_fingerprint.as_str()))
        })
        .transpose()?
        .flatten();
    let cut_norm = query.position_percent / 100.0;
    let resolved = resolve_slice_query(
        &FieldSliceQuery {
            plane: query.plane,
            component: None,
            cut_world: None,
            cut_norm: Some(cut_norm),
            x_size: None,
            y_size: None,
            max_points: None,
            include_arrows: None,
            arrow_every: None,
            max_arrows: None,
        },
        1,
    )?;
    let raw_overlay = collect_fem_slice_overlay(
        FemSliceOverlayInput {
            nodes: &mesh.nodes,
            elements: &elements,
            element_markers: &element_markers,
        },
        &resolved,
    )?;
    let mut overlay = raw_overlay.clone();
    remap_overlay_parent_elements(&mut overlay, &parent_ordinals);
    let (values, quality_source) = if let Some(artifact) = artifact.as_ref() {
        if let Some(values) =
            cross_section_quality_from_fmmq(&overlay, &artifact.bytes, query.metric)?
        {
            (
                values,
                format!(
                    "fmmq:{}:{}:{}",
                    artifact.path, artifact.byte_size, artifact.element_count
                ),
            )
        } else if let Some(values) =
            cross_section_quality_from_parent_tets(&raw_overlay, &mesh.nodes, &elements, query.metric)?
        {
            (values, "parent-tet-geometry-v1".to_string())
        } else {
            crate::validate_current_live_request_context(&state, &request_context).await?;
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
    } else if let Some(values) =
        cross_section_quality_from_parent_tets(&raw_overlay, &mesh.nodes, &elements, query.metric)?
    {
        (values, "parent-tet-geometry-v1".to_string())
    } else {
        crate::validate_current_live_request_context(&state, &request_context).await?;
        return Ok(StatusCode::NO_CONTENT.into_response());
    };

    let rendered = render_cross_section_png(
        &overlay,
        &values,
        CrossSectionImageRenderOptions {
            color_scale,
            legend,
            metric: query.metric,
            resolution,
            rotation_degrees,
            shrink_factor,
            wireframe,
            edge_width,
            dpr,
        },
        query.filter_expression.as_deref(),
    )?;
    let generation_id = mesh.generation_id.as_deref().unwrap_or("no-generation");
    let filter = query.filter_expression.as_deref().unwrap_or("");
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "mesh-shared-domain-cross-section-image:{}:{generation_id}:{}:{:.17e}:{}:{}:{}:{:.17e}:{}:{:.17e}:{}:{}:{}:{:.17e}:{:.17e}:png-v3",
        snapshot.mesh_revision,
        overlay.plane.as_str(),
        overlay.cut_norm,
        query.metric.as_str(),
        color_scale.as_str(),
        resolution,
        rotation_degrees,
        wireframe,
        shrink_factor,
        legend,
        filter,
        quality_source,
        edge_width,
        dpr,
    ));
    let mut response =
        crate::router_v2::handlers::shared::conditional_binary_response_with_content_type(
            &headers,
            &etag,
            rendered.png_bytes,
            HeaderValue::from_static("image/png"),
        );
    response.headers_mut().insert(
        "x-fullmag-resource-key",
        HeaderValue::from_static("meshing/meshes/shared-domain/cross-section/image"),
    );
    response.headers_mut().insert(
        "x-fullmag-renderer",
        HeaderValue::from_static("cross-section-image-v2"),
    );
    if let Ok(w) = HeaderValue::from_str(&rendered.width.to_string()) {
        response.headers_mut().insert("x-fullmag-image-width", w);
    }
    if let Ok(h) = HeaderValue::from_str(&rendered.height.to_string()) {
        response.headers_mut().insert("x-fullmag-image-height", h);
    }
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/shared-domain/cross-section/quality",
    params(MeshSharedDomainCrossSectionQualityQuery),
    responses(
        (status = 200, description = "Binary shared-domain FEM cross-section quality values (FMQS)", content_type = "application/octet-stream"),
        (status = 304, description = "Cross-section quality not modified for the supplied ETag"),
        (status = 204, description = "No per-element quality data artifact or requested metric available"),
        (status = 404, description = "No active workspace"),
        (status = 409, description = "FEM topology unavailable or quadratic geometry is incompatible with non-Tet4 cells (quality)", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_shared_domain_cross_section_quality(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<MeshSharedDomainCrossSectionQualityQuery>,
) -> Result<axum::response::Response, ApiError> {
    if !query.position_percent.is_finite()
        || query.position_percent < 0.0
        || query.position_percent > 100.0
    {
        return Err(ApiError::bad_request(
            "invalid_query: position_percent must be finite and in [0, 100]",
        ));
    }

    let (snapshot, request_context) = current_snapshot_with_context(&state).await?;
    let Some(mesh) = snapshot.fem_mesh.as_ref() else {
        crate::validate_current_live_request_context(&state, &request_context).await?;
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let (elements, element_markers, parent_ordinals) =
        cross_section_tetrahedral_decomposition(mesh, "cross-section quality")?;
    let expected_topology_fingerprint = mesh.topology_fingerprint().to_owned();
    let artifact = snapshot
        .mesh_workspace
        .as_ref()
        .map(|workspace| {
            read_mesh_quality_data_artifact(workspace, Some(expected_topology_fingerprint.as_str()))
        })
        .transpose()?
        .flatten();
    let cut_norm = query.position_percent / 100.0;
    let resolved = resolve_slice_query(
        &FieldSliceQuery {
            plane: query.plane,
            component: None,
            cut_world: None,
            cut_norm: Some(cut_norm),
            x_size: None,
            y_size: None,
            max_points: None,
            include_arrows: None,
            arrow_every: None,
            max_arrows: None,
        },
        1,
    )?;
    let raw_overlay = collect_fem_slice_overlay(
        FemSliceOverlayInput {
            nodes: &mesh.nodes,
            elements: &elements,
            element_markers: &element_markers,
        },
        &resolved,
    )?;
    let mut overlay = raw_overlay.clone();
    remap_overlay_parent_elements(&mut overlay, &parent_ordinals);
    let (values, quality_source) = if let Some(artifact) = artifact.as_ref() {
        if let Some(values) =
            cross_section_quality_from_fmmq(&overlay, &artifact.bytes, query.metric)?
        {
            (
                values,
                format!(
                    "fmmq:{}:{}:{}",
                    artifact.path, artifact.byte_size, artifact.element_count
                ),
            )
        } else if let Some(values) =
            cross_section_quality_from_parent_tets(&raw_overlay, &mesh.nodes, &elements, query.metric)?
        {
            (values, "parent-tet-geometry-v1".to_string())
        } else {
            crate::validate_current_live_request_context(&state, &request_context).await?;
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
    } else if let Some(values) =
        cross_section_quality_from_parent_tets(&raw_overlay, &mesh.nodes, &elements, query.metric)?
    {
        (values, "parent-tet-geometry-v1".to_string())
    } else {
        crate::validate_current_live_request_context(&state, &request_context).await?;
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let binary = serialize_cross_section_quality_fmqs(&values);
    let generation_id = mesh.generation_id.as_deref().unwrap_or("no-generation");
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "mesh-shared-domain-cross-section-quality:{}:{generation_id}:{}:{:.17e}:{:?}:{}:fmqs-v1",
        snapshot.mesh_revision,
        overlay.plane.as_str(),
        overlay.cut_norm,
        query.metric,
        quality_source,
    ));
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(crate::router_v2::handlers::shared::conditional_binary_response(&headers, &etag, binary))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/shared-domain/quality/per-element",
    params(
        ("If-None-Match" = Option<String>, Header, description = "Strong ETag from a previous per-element quality response")
    ),
    responses(
        (status = 200, description = "Binary per-element shared-domain mesh quality data (FMMQ)", content_type = "application/octet-stream"),
        (status = 304, description = "Per-element mesh quality data not modified for the supplied ETag"),
        (status = 204, description = "No per-element quality data artifact available"),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_shared_domain_quality_data(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    let (snapshot, request_context) = current_snapshot_with_context(&state).await?;
    let mesh_workspace = current_mesh_workspace(&snapshot)?;
    let expected_topology_fingerprint = snapshot
        .fem_mesh
        .as_ref()
        .map(|mesh| mesh.topology_fingerprint().to_owned());
    let Some(artifact) =
        read_mesh_quality_data_artifact(mesh_workspace, expected_topology_fingerprint.as_deref())?
    else {
        crate::validate_current_live_request_context(&state, &request_context).await?;
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "mesh-shared-domain-quality-data:{}:{}:{}:{}",
        snapshot.mesh_revision, artifact.path, artifact.byte_size, artifact.element_count,
    ));
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(
        crate::router_v2::handlers::shared::conditional_binary_response(
            &headers,
            &etag,
            artifact.bytes,
        ),
    )
}

struct MeshQualityDataArtifact {
    bytes: Vec<u8>,
    byte_size: u64,
    element_count: u64,
    path: String,
}

fn read_mesh_quality_data_artifact(
    mesh_workspace: &Value,
    expected_topology_fingerprint: Option<&str>,
) -> Result<Option<MeshQualityDataArtifact>, ApiError> {
    let Some(artifact) = first_workspace_value(
        mesh_workspace,
        &[
            &["quality_data_artifact_v2"],
            &["quality_data_artifact"],
            &["mesh_quality_data_artifact"],
            &["last_build_summary", "quality_data_artifact"],
        ],
    ) else {
        return Ok(None);
    };
    let Some(path) = artifact.get("path").and_then(Value::as_str) else {
        return Ok(None);
    };
    let bytes = fs::read(path).map_err(|error| {
        ApiError::internal(format!(
            "failed to read mesh quality data artifact {path}: {error}"
        ))
    })?;
    if !bytes.starts_with(b"FMMQ") {
        return Err(ApiError::internal(format!(
            "mesh quality data artifact {path} is not an FMMQ payload"
        )));
    }
    let manifest_kind = artifact.get("kind").and_then(Value::as_str);
    if bytes.get(4) == Some(&2) {
        if artifact.get("kind").and_then(Value::as_str) != Some("fmmq.v2")
            || artifact.get("schema_version").and_then(Value::as_u64) != Some(2)
        {
            return Err(ApiError::internal(format!(
                "mesh quality data artifact {path} has v2 bytes but not a v2 manifest"
            )));
        }
        for (field, prefix) in [
            ("topology_fingerprint", "sha256:"),
            ("policy_fingerprint", ""),
            ("digest", "sha256:"),
        ] {
            let value = artifact
                .get(field)
                .and_then(Value::as_str)
                .unwrap_or_default();
            if value.is_empty() || (!prefix.is_empty() && !value.starts_with(prefix)) {
                return Err(ApiError::internal(format!(
                    "mesh quality data artifact {path} has incomplete v2 identity field {field}"
                )));
            }
        }
        let validation = validate_fmmq_v2_payload(&bytes, expected_topology_fingerprint)?;
        let manifest_digest = artifact
            .get("digest")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ApiError::internal(format!(
                    "mesh quality data artifact {path} has no v2 payload digest"
                ))
            })?;
        if manifest_digest != validation.digest {
            return Err(ApiError::conflict(format!(
                "mesh quality data artifact {path} digest mismatch: manifest {manifest_digest}, payload {}",
                validation.digest
            )));
        }
        if artifact.get("topology_fingerprint").and_then(Value::as_str)
            != Some(validation.topology_fingerprint.as_str())
        {
            return Err(ApiError::conflict(format!(
                "mesh quality data artifact {path} topology identity does not match payload"
            )));
        }
        if artifact.get("policy_fingerprint").and_then(Value::as_str)
            != Some(validation.policy_fingerprint.as_str())
        {
            return Err(ApiError::conflict(format!(
                "mesh quality data artifact {path} policy identity does not match payload"
            )));
        }
        if artifact.get("mesh_revision").and_then(Value::as_str)
            != Some(validation.mesh_revision.as_str())
        {
            return Err(ApiError::conflict(format!(
                "mesh quality data artifact {path} mesh revision does not match payload"
            )));
        }
        if let Some(manifest_count) = artifact.get("element_count").and_then(Value::as_u64) {
            if manifest_count != validation.element_count as u64 {
                return Err(ApiError::conflict(format!(
                    "mesh quality data artifact {path} element count does not match payload"
                )));
            }
        }
    } else {
        if manifest_kind == Some("fmmq.v2") {
            return Err(ApiError::internal(format!(
                "mesh quality data artifact {path} declares v2 but payload version is not v2"
            )));
        }
        if bytes.get(4) != Some(&1) {
            return Err(ApiError::internal(format!(
                "mesh quality data artifact {path} uses unsupported FMMQ version"
            )));
        }
    }
    let byte_size = artifact
        .get("byte_size")
        .and_then(Value::as_u64)
        .unwrap_or(bytes.len() as u64);
    if byte_size != bytes.len() as u64 {
        return Err(ApiError::conflict(format!(
            "mesh quality data artifact {path} byte size does not match payload"
        )));
    }
    let element_count = artifact
        .get("element_count")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    Ok(Some(MeshQualityDataArtifact {
        bytes,
        byte_size,
        element_count,
        path: path.to_string(),
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/shared-domain/realized-size-fields",
    responses(
        (status = 200, description = "Shared-domain realized mesh size fields", body = MeshRealizedSizeFieldsResource),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_realized_size_fields(
    State(state): State<Arc<AppState>>,
) -> Result<Json<MeshRealizedSizeFieldsResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let mesh_workspace = current_mesh_workspace(&snapshot)?;
    let mesh_generation_id = snapshot.fem_mesh.as_ref().and_then(|mesh| mesh.generation_id.clone());
    let binding = &mesh_workspace["geometry_input_binding"];
    let input_sha256 = mesh_generation_id.as_ref()
        .filter(|id| binding["generation_id"].as_str() == Some(id.as_str()))
        .and_then(|_| binding["input_sha256"].as_str())
        .map(str::to_owned);
    Ok(Json(MeshRealizedSizeFieldsResource {
        revision: snapshot.mesh_revision,
        mesh_generation_id,
        input_sha256,
        realized_size_fields: current_size_fields(&snapshot, mesh_workspace),
    }))
}

fn unavailable_size_fields(reason: &str) -> MeshRealizedSizeFieldsPayload {
    MeshRealizedSizeFieldsPayload {
        source: Some("unavailable".into()),
        reason: Some(reason.into()),
        fields: Vec::new(),
    }
}

fn current_size_fields(
    snapshot: &SessionStateResponse,
    workspace: &Value,
) -> MeshRealizedSizeFieldsPayload {
    let mut report = typed_shared_domain_build_report(snapshot, workspace);
    projected_size_fields(snapshot, workspace, report.as_mut())
}

fn projected_size_fields(
    snapshot: &SessionStateResponse,
    workspace: &Value,
    report: Option<&mut MeshSharedDomainBuildReportResource>,
) -> MeshRealizedSizeFieldsPayload {
    let mesh = snapshot.fem_mesh.as_deref();
    let current_report = mesh.and_then(|mesh| mesh.build_report.as_ref()).is_some();
    let generation = mesh.and_then(|mesh| mesh.generation_id.as_deref());
    let summary = &workspace["last_build_summary"];
    let recorded_generation = summary["mesh_generation_id"].as_str();
    let bound = workspace_describes_displayed_mesh(snapshot, workspace);
    if !bound && !current_report {
        return unavailable_size_fields("No size field report is bound to the displayed mesh generation.");
    }

    // Use the same projection as the shared-domain report. Empty IR vectors
    // also represent missing metadata in older projects. Require explicit
    // evidence of zero from this generation before displaying a zero count.
    let workspace_report = [
        &workspace["shared_domain_build_report"],
        &summary["shared_domain_build_report"],
        &workspace["shared_domain_report"]["shared_domain_build_report"],
    ]
    .into_iter()
    .find(|report| !report.is_null());
    if let Some(report) = report {
        let explicit_zero = if current_report {
            bound && generation.is_some() && generation == recorded_generation
                && summary["size_field_count"].as_u64() == Some(0)
        } else {
            workspace_report
                .and_then(|raw| raw["size_fields_realized"].as_array())
                .is_some_and(Vec::is_empty)
        };
        if !report.size_fields_realized.is_empty() || explicit_zero {
            return MeshRealizedSizeFieldsPayload {
                source: Some("shared_domain_build_report".into()),
                reason: None,
                fields: std::mem::take(&mut report.size_fields_realized),
            };
        }
    }
    if current_report || workspace_report.is_some_and(|raw| raw.get("size_fields_realized").is_some()) {
        return unavailable_size_fields("The current build has no verifiable size field report.");
    }

    normalize_realized_size_fields_payload(first_workspace_value(
        workspace,
        &[
            &["size_fields_realized"],
            &["realized_size_fields"],
            &["last_build_summary", "size_fields_realized"],
            &["last_build_summary", "realized_size_fields"],
            &["shared_domain_report", "size_fields_realized"],
            &["shared_domain_report", "realized_size_fields"],
        ],
    ))
}

fn normalize_realized_size_fields_payload(raw: Option<Value>) -> MeshRealizedSizeFieldsPayload {
    let Some(value) = raw else {
        return unavailable_size_fields("The current mesh has no recorded size field report.");
    };
    let source = value.get("source").and_then(Value::as_str).map(str::to_owned);
    let reason = value.get("reason").and_then(Value::as_str).map(str::to_owned);
    if source.as_deref() == Some("unavailable") {
        return unavailable_size_fields(reason.as_deref().unwrap_or("Size field report unavailable."));
    }
    let entries = match value {
        Value::Array(entries) => entries,
        Value::Object(mut object) => match object.remove("fields") {
            Some(Value::Array(entries)) => entries,
            Some(entry) => vec![entry],
            None => vec![Value::Object(object)],
        },
        _ => return unavailable_size_fields("The size field report has an unsupported format."),
    };
    let Some(fields) = entries
        .into_iter()
        .map(realized_size_field_from_value)
        .collect::<Option<Vec<_>>>()
    else {
        return unavailable_size_fields("The size field report contains an invalid entry.");
    };
    MeshRealizedSizeFieldsPayload {
        // Empty vectors are omitted by the v2 serializer. Retain the source
        // so an explicit empty list remains distinguishable from missing data.
        source: if fields.is_empty() { Some("workspace".into()) } else { source },
        reason,
        fields,
    }
}

fn realized_size_field_from_value(value: Value) -> Option<MeshRealizedSizeFieldResource> {
    let Value::Object(mut object) = value else {
        return None;
    };
    let kind = object
        .remove("kind")
        .and_then(string_from_value)
        .filter(|value| !value.trim().is_empty())?;
    let applied = object.get("applied").and_then(Value::as_bool);
    let status = object
        .remove("status")
        .and_then(string_from_value)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| {
            if applied == Some(true) {
                "applied".to_string()
            } else {
                "requested".to_string()
            }
        });
    let source = object.remove("source").and_then(string_from_value);
    let reason = object.remove("reason").and_then(string_from_value);
    let gmsh_field_id = object
        .remove("gmsh_field_id")
        .and_then(|value| value.as_i64());
    let params = object.remove("params");
    Some(MeshRealizedSizeFieldResource {
        origin: serde_json::from_value(object.remove("origin").unwrap_or(Value::Null)).ok()?,
        field_origin: serde_json::from_value(object.remove("field_origin").unwrap_or(Value::Null)).ok()?,
        resolved_target: object.remove("resolved_target"),
        owner_object_id: object.remove("owner_object_id").and_then(string_from_value),
        rule_id: object.remove("rule_id").and_then(string_from_value),
        rule_name: object.remove("rule_name").and_then(string_from_value),
        hit_id: object.remove("hit_id").and_then(string_from_value),
        expected_hits: object.remove("expected_hits").and_then(|v| v.as_u64()),
        excluded_hits: object.remove("excluded_hits").and_then(|v| v.as_u64()),
        pair_components: serde_json::from_value(object.remove("pair_components").unwrap_or(Value::Null)).ok()?,
        pair_component_basis: serde_json::from_value(object.remove("pair_component_basis").unwrap_or(Value::Null)).ok()?,
        measurement: serde_json::from_value(object.remove("measurement").unwrap_or(Value::Null)).ok()?,
        coverage: serde_json::from_value(object.remove("coverage").unwrap_or(Value::Null)).ok()?,
        kind,
        status,
        source,
        reason,
        gmsh_field_id,
        applied,
        params,
    })
}

fn string_from_value(value: Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value),
        _ => None,
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/shared-domain/quality-gates",
    responses(
        (status = 200, description = "Shared-domain mesh quality gates", body = MeshQualityGatesResource),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_quality_gates(
    State(state): State<Arc<AppState>>,
) -> Result<Json<MeshQualityGatesResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    // Certificate evidence re-validates every cell on a miss; keep that walk
    // off the async workers that serve every other request.
    tokio::task::spawn_blocking(move || {
        let mesh_workspace = current_mesh_workspace(&snapshot)?;
        let gates = first_workspace_value(
            mesh_workspace,
            &[
                &["mesh_quality_gates"],
                &["quality_gates"],
                &["last_build_summary", "mesh_quality_gates"],
                &["last_build_summary", "quality_gates"],
                &["shared_domain_report", "mesh_quality_gates"],
                &["shared_domain_report", "quality_gates"],
            ],
        )
        .or_else(|| Some(derive_mesh_quality_gates(&snapshot, mesh_workspace)));
        let gates = if snapshot
            .fem_mesh
            .as_ref()
            .is_some_and(|mesh| mesh.quadratic_geometry.is_some())
        {
            Some(quadratic_quality_gates(gates))
        } else {
            gates
        };
        Ok(Json(MeshQualityGatesResource {
            revision: snapshot.mesh_revision,
            gates,
            mixed_certificate: mixed_certificate_quality_evidence(&snapshot),
        }))
    })
    .await
    .map_err(|error| ApiError::internal(format!("mesh quality gate task failed: {error}")))?
}

// SICN and gamma still refer to the corner mesh. Even exact Tet10 volumes
// alone cannot certify the minimum Jacobian.
fn quadratic_quality_gates(corner_gates: Option<Value>) -> Value {
    let mut result = json!({
        "source": "current_quadratic_geometry",
        "status": "unavailable",
        "geometry_order": 2,
        "tet10_jacobian_status": "unavailable",
        "reason": "No signed Tet10 Jacobian bounds were published for this mesh.",
        "checks": [],
    });
    result["corner_gates"] = corner_gates.unwrap_or(Value::Null);
    result
}

// Both wire versions must supply the same complete numerical quality evidence.
// This read view cannot synthesize missing v2 data from generic mesh statistics.
#[derive(serde::Deserialize)]
struct MixedCertificateQualityView {
    schema_version: String,
    certificate_status: String,
    topology_fingerprint_version: String,
    topology_fingerprint: String,
    deterministic_inputs: BTreeMap<String, Value>,
    cell_family_counts_by_part: BTreeMap<String, BTreeMap<String, u64>>,
    scaled_jacobian_p05_by_family: BTreeMap<String, f64>,
    jacobian_minima_m3_by_family: BTreeMap<String, f64>,
    quality_metric: String,
}

fn mixed_certificate_quality_evidence(
    snapshot: &SessionStateResponse,
) -> MeshMixedCertificateQualityEvidenceResource {
    match snapshot.fem_mesh.as_ref() {
        Some(mesh) => mesh.mixed_certificate_evidence(snapshot.mesh_revision, || {
            compute_mixed_certificate_quality_evidence(snapshot)
        }),
        None => compute_mixed_certificate_quality_evidence(snapshot),
    }
}

fn compute_mixed_certificate_quality_evidence(
    snapshot: &SessionStateResponse,
) -> MeshMixedCertificateQualityEvidenceResource {
    let Some(mesh) = snapshot.fem_mesh.as_ref() else {
        return mixed_certificate_quality_unavailable(
            snapshot.mesh_revision,
            None,
            None,
            MeshMixedCertificateQualityEvidenceStatus::Unavailable,
            "current FEM mesh is unavailable",
        );
    };
    let mesh_ir = periodic_mesh_ir(mesh);
    let mut topology_fingerprint = mesh_ir.topology_fingerprint_v6();
    let Some(report) = mesh.build_report.as_ref() else {
        return mixed_certificate_quality_unavailable(
            snapshot.mesh_revision,
            Some(topology_fingerprint),
            None,
            MeshMixedCertificateQualityEvidenceStatus::Unavailable,
            "accepted mixed-layer topology certificate is unavailable",
        );
    };
    let (serialized, validation) = match (
        report.mixed_layer_topology_certificate.as_ref(),
        report.mixed_layer_topology_certificate_v2.as_ref(),
    ) {
        (Some(certificate), None) => (
            serde_json::to_value(certificate),
            fullmag_ir::validate_mixed_layer_topology_certificate_against_mesh(&mesh_ir, certificate),
        ),
        (None, Some(certificate)) => (
            serde_json::to_value(certificate),
            fullmag_ir::validate_mixed_layer_topology_certificate_v2_against_mesh(&mesh_ir, certificate),
        ),
        (None, None) => return mixed_certificate_quality_unavailable(
            snapshot.mesh_revision, Some(topology_fingerprint), None,
            MeshMixedCertificateQualityEvidenceStatus::Unavailable,
            "accepted mixed-layer topology certificate is unavailable",
        ),
        (Some(_), Some(_)) => return mixed_certificate_quality_unavailable(
            snapshot.mesh_revision, Some(topology_fingerprint), None,
            MeshMixedCertificateQualityEvidenceStatus::Rejected,
            "mixed-layer certificate versions conflict",
        ),
    };
    let certificate: MixedCertificateQualityView = match serialized
        .ok()
        .and_then(|value| serde_json::from_value(value).ok())
    {
        Some(certificate) => certificate,
        None => return mixed_certificate_quality_unavailable(
            snapshot.mesh_revision, Some(topology_fingerprint), None,
            MeshMixedCertificateQualityEvidenceStatus::Rejected,
            "mixed certificate common quality evidence is incomplete",
        ),
    };
    let certificate_fingerprint = certificate.topology_fingerprint.clone();
    let certificate_schema_version = Some(certificate.schema_version.clone());
    let certificate_status = Some(certificate.certificate_status.clone());
    topology_fingerprint = match mesh_ir
        .mixed_topology_fingerprint_for_version(&certificate.topology_fingerprint_version)
    {
        Ok(fingerprint) => fingerprint,
        Err(error) => {
            return MeshMixedCertificateQualityEvidenceResource {
                status: MeshMixedCertificateQualityEvidenceStatus::Rejected,
                mesh_revision: snapshot.mesh_revision,
                topology_fingerprint: None,
                certificate_fingerprint: Some(certificate_fingerprint),
                certificate_schema_version,
                certificate_status,
                reason: Some(error),
                family_gates: Vec::new(),
            };
        }
    };
    if certificate_fingerprint != topology_fingerprint {
        return MeshMixedCertificateQualityEvidenceResource {
            status: MeshMixedCertificateQualityEvidenceStatus::Stale,
            mesh_revision: snapshot.mesh_revision,
            topology_fingerprint: Some(topology_fingerprint),
            certificate_fingerprint: Some(certificate_fingerprint),
            certificate_schema_version,
            certificate_status,
            reason: Some(
                "certificate fingerprint does not match live topology fingerprint".to_string(),
            ),
            family_gates: Vec::new(),
        };
    }
    if let Err(reasons) = validation {
        return MeshMixedCertificateQualityEvidenceResource {
            status: MeshMixedCertificateQualityEvidenceStatus::Rejected,
            mesh_revision: snapshot.mesh_revision,
            topology_fingerprint: Some(topology_fingerprint),
            certificate_fingerprint: Some(certificate_fingerprint),
            certificate_schema_version,
            certificate_status,
            reason: Some(reasons.join("; ")),
            family_gates: Vec::new(),
        };
    }
    let Some(threshold) = certificate
        .deterministic_inputs
        .get("scaled_jacobian_p05_min")
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
    else {
        return mixed_certificate_quality_unavailable(
            snapshot.mesh_revision,
            Some(topology_fingerprint),
            Some(certificate_fingerprint),
            MeshMixedCertificateQualityEvidenceStatus::Rejected,
            "mixed certificate quality threshold is unavailable",
        );
    };
    let families = certificate
        .cell_family_counts_by_part
        .values()
        .flat_map(|counts| counts.keys().cloned())
        .collect::<BTreeSet<_>>();
    let mut family_gates = Vec::with_capacity(families.len());
    for family in families {
        let Some(p05) = certificate
            .scaled_jacobian_p05_by_family
            .get(&family)
            .copied()
            .filter(|value| value.is_finite())
        else {
            return mixed_certificate_quality_unavailable(
                snapshot.mesh_revision,
                Some(topology_fingerprint),
                Some(certificate_fingerprint),
                MeshMixedCertificateQualityEvidenceStatus::Rejected,
                "mixed certificate per-family p05 evidence is incomplete",
            );
        };
        let Some(minimum_jacobian_m3) = certificate
            .jacobian_minima_m3_by_family
            .get(&family)
            .copied()
            .filter(|value| value.is_finite())
        else {
            return mixed_certificate_quality_unavailable(
                snapshot.mesh_revision,
                Some(topology_fingerprint),
                Some(certificate_fingerprint),
                MeshMixedCertificateQualityEvidenceStatus::Rejected,
                "mixed certificate positive-Jacobian evidence is incomplete",
            );
        };
        family_gates.push(MeshMixedCertificateFamilyQualityGateResource {
            family,
            metric: certificate.quality_metric.clone(),
            p05,
            threshold,
            passed: p05 >= threshold,
            minimum_jacobian_m3,
            positive_jacobian: minimum_jacobian_m3 > 0.0,
        });
    }
    MeshMixedCertificateQualityEvidenceResource {
        status: MeshMixedCertificateQualityEvidenceStatus::Valid,
        mesh_revision: snapshot.mesh_revision,
        topology_fingerprint: Some(topology_fingerprint),
        certificate_fingerprint: Some(certificate_fingerprint),
        certificate_schema_version,
        certificate_status,
        reason: None,
        family_gates,
    }
}

fn mixed_certificate_quality_unavailable(
    mesh_revision: u64,
    topology_fingerprint: Option<String>,
    certificate_fingerprint: Option<String>,
    status: MeshMixedCertificateQualityEvidenceStatus,
    reason: &str,
) -> MeshMixedCertificateQualityEvidenceResource {
    MeshMixedCertificateQualityEvidenceResource {
        status,
        mesh_revision,
        topology_fingerprint,
        certificate_fingerprint,
        certificate_schema_version: None,
        certificate_status: None,
        reason: Some(reason.to_string()),
        family_gates: Vec::new(),
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/mesh/periodic_pairs.v1",
    responses(
        (status = 200, description = "Shared-domain periodic mesh-pair diagnostics", body = MeshPeriodicPairsResource),
        (status = 304, description = "Periodic mesh-pair diagnostics not modified for the supplied ETag"),
        (status = 204, description = "No FEM mesh available"),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_periodic_pairs(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    let (snapshot, request_context) = current_snapshot_with_context(&state).await?;
    let Some((body, source_id)) = periodic_pairs_resource_for_snapshot(&snapshot)? else {
        crate::validate_current_live_request_context(&state, &request_context).await?;
        return Ok(StatusCode::NO_CONTENT.into_response());
    };

    let etag = periodic_pairs_etag(&source_id, &body)?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(crate::router_v2::handlers::shared::conditional_json_response(&headers, &etag, &body))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/mesh/periodic_pairs.v1.bin",
    params(
        ("If-None-Match" = Option<String>, Header, description = "Strong ETag from a previous periodic-pairs binary response"),
        ("Range" = Option<String>, Header, description = "Optional single byte range for chunked FMPP reads")
    ),
    responses(
        (status = 200, description = "Versioned binary FEM periodic node/face pairs", content_type = "application/vnd.fullmag.periodic-pairs.v1"),
        (status = 206, description = "Partial binary FEM periodic node/face pairs", content_type = "application/vnd.fullmag.periodic-pairs.v1"),
        (status = 304, description = "Periodic mesh-pair binary not modified for the supplied ETag"),
        (status = 204, description = "No FEM mesh available"),
        (status = 404, description = "No active workspace"),
        (status = 416, description = "Requested byte range is not satisfiable")
    ),
    tag = "meshing"
)]
pub async fn get_mesh_periodic_pairs_binary(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    let (snapshot, request_context) = current_snapshot_with_context(&state).await?;
    let Some((resource, source_id)) = periodic_pairs_resource_for_snapshot(&snapshot)? else {
        crate::validate_current_live_request_context(&state, &request_context).await?;
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let body = crate::periodic_pairs_binary::encode_periodic_pairs_binary_v1(&resource).map_err(
        |error| ApiError::internal(format!("failed to encode periodic-pairs binary: {error}")),
    )?;
    let etag = periodic_pairs_binary_etag(&source_id, &body);
    let content_type = HeaderValue::from_static("application/vnd.fullmag.periodic-pairs.v1");
    let mut response =
        crate::router_v2::handlers::shared::conditional_binary_response_with_content_type(
            &headers,
            &etag,
            body,
            content_type,
        );
    response.headers_mut().insert(
        "x-fullmag-periodic-pairs-format",
        HeaderValue::from_static("FMPP.v1"),
    );
    response.headers_mut().insert(
        "x-fullmag-periodic-pairs-revision",
        HeaderValue::from_str(&resource.revision.to_string()).expect("u64 header is valid"),
    );
    for (header, value) in [
        (
            "x-fullmag-mesh-generation-id",
            resource.mesh_generation_id.as_deref(),
        ),
        (
            "x-fullmag-mesh-topology-fingerprint",
            resource.topology_fingerprint.as_deref(),
        ),
        (
            "x-fullmag-mesh-certificate-fingerprint",
            resource.certificate_fingerprint.as_deref(),
        ),
    ] {
        if let Some(value) = value.and_then(|value| HeaderValue::from_str(value).ok()) {
            response.headers_mut().insert(header, value);
        }
    }
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(response)
}

fn periodic_pairs_resource_for_snapshot(
    snapshot: &SessionStateResponse,
) -> Result<Option<(MeshPeriodicPairsResource, String)>, ApiError> {
    if let Some(mesh) = snapshot.fem_mesh.as_ref() {
        if let Some(artifact) = periodic_pairs_resource_from_artifact(snapshot, Some(mesh))? {
            return Ok(Some((
                artifact,
                format!(
                    "artifact:{}",
                    mesh.generation_id.as_deref().unwrap_or("no-generation")
                ),
            )));
        }
        return Ok(Some((
            build_periodic_pairs_resource(snapshot, mesh),
            mesh.generation_id
                .as_deref()
                .unwrap_or("no-generation")
                .to_string(),
        )));
    }
    Ok(periodic_pairs_resource_from_artifact(snapshot, None)?
        .map(|artifact| (artifact, "artifact-file".to_string())))
}

fn periodic_pairs_binary_etag(source_id: &str, body: &[u8]) -> String {
    let mut identity = Sha256::new();
    identity.update(b"mesh-periodic-pairs-binary:v1\0");
    identity.update((source_id.len() as u64).to_be_bytes());
    identity.update(source_id.as_bytes());
    identity.update((body.len() as u64).to_be_bytes());
    identity.update(body);
    crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "mesh-periodic-pairs-binary:sha256:{:x}",
        identity.finalize()
    ))
}

/// Return the strong validator for the complete periodic-pairs snapshot.
///
/// The generation and persisted certificate fingerprint are explicit identity
/// inputs.  The canonical payload digest also covers pair ids, node/face
/// bijections, residuals, status, and stale reasons, so equal cardinality does
/// not accidentally preserve a validator after a semantic change.
fn periodic_pairs_etag(
    mesh_generation: &str,
    resource: &MeshPeriodicPairsResource,
) -> Result<String, ApiError> {
    let payload = serde_json::to_value(resource).map_err(|error| {
        ApiError::internal(format!(
            "failed to serialize periodic-pairs resource for ETag: {error}"
        ))
    })?;
    let canonical_payload = canonical_json(&payload);
    let certificate_fingerprint = resource
        .certificate_fingerprint
        .as_deref()
        .unwrap_or("none");
    let mut identity = Sha256::new();
    identity.update(b"mesh-periodic-pairs:v1\0");
    for part in [mesh_generation, certificate_fingerprint, &canonical_payload] {
        identity.update((part.len() as u64).to_be_bytes());
        identity.update(part.as_bytes());
    }
    Ok(crate::router_v2::handlers::shared::stable_strong_etag(
        &format!("mesh-periodic-pairs:sha256:{:x}", identity.finalize()),
    ))
}

/// Serialize a JSON value with object keys sorted recursively.
///
/// `MeshPeriodicPairsResource` contains `serde_json::Value` fields sourced
/// from persisted artifacts.  Canonicalizing those maps here keeps validators
/// independent of artifact serialization/insertion order.
fn canonical_json(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into()),
        Value::Array(values) => {
            let values = values.iter().map(canonical_json).collect::<Vec<_>>();
            format!("[{}]", values.join(","))
        }
        Value::Object(values) => {
            let mut keys = values.keys().collect::<Vec<_>>();
            keys.sort_unstable();
            let fields = keys
                .into_iter()
                .map(|key| {
                    let encoded_key = serde_json::to_string(key).unwrap_or_else(|_| "\"\"".into());
                    format!("{encoded_key}:{}", canonical_json(&values[key]))
                })
                .collect::<Vec<_>>();
            format!("{{{}}}", fields.join(","))
        }
    }
}

fn periodic_pairs_resource_from_artifact(
    snapshot: &SessionStateResponse,
    live_mesh: Option<&FemMeshPayload>,
) -> Result<Option<MeshPeriodicPairsResource>, ApiError> {
    let Some(artifact_dir) = current_artifact_dir(snapshot) else {
        return Ok(None);
    };
    let artifact_path = artifact_dir.join("mesh").join("periodic_pairs.v1.json");
    if !artifact_path.exists() {
        return Ok(None);
    }
    let content = fs::read_to_string(&artifact_path).map_err(|error| {
        ApiError::internal(format!(
            "failed to read periodic pairs artifact '{}': {error}",
            artifact_path.display()
        ))
    })?;
    let mut value = serde_json::from_str::<Value>(&content).map_err(|error| {
        ApiError::internal(format!(
            "failed to parse periodic pairs artifact '{}': {error}",
            artifact_path.display()
        ))
    })?;
    if let Some(mesh) = live_mesh {
        let expected_topology = periodic_mesh_ir(mesh).topology_fingerprint_v6();
        let actual_topology = value.get("topology_fingerprint").and_then(Value::as_str);
        if actual_topology != Some(expected_topology.as_str()) {
            return Ok(None);
        }
        if !persisted_periodic_certificate_matches_live_mesh(&value, mesh) {
            return Ok(None);
        }
    }
    let artifact_source_scene_revision = value.get("source_scene_revision").and_then(Value::as_u64);
    let current_scene_revision = snapshot.scene_document.as_ref().map(|scene| scene.revision);
    let expected_build_scene_revision = mesh_build_provenance(snapshot).source_scene_revision;
    let qualified_geometry = snapshot.scene_document.as_ref().is_some_and(|scene|
        bound_mesh_is_current(snapshot, scene) == Some(true));
    let artifact_stale_reason = match current_scene_revision {
        Some(current) if !qualified_geometry && artifact_source_scene_revision != Some(current) => Some(format!(
            "periodic pairs artifact source scene revision {:?} does not match current scene revision {}",
            artifact_source_scene_revision, current
        )),
        _ => match expected_build_scene_revision {
            Some(expected) if artifact_source_scene_revision != Some(expected) => Some(format!(
                "periodic pairs artifact source scene revision {:?} does not match mesh build revision {}",
                artifact_source_scene_revision, expected
            )),
            _ => None,
        },
    };
    if live_mesh.is_some() && artifact_stale_reason.is_some() {
        return Ok(None);
    }
    if let Some(object) = value.as_object_mut() {
        object
            .entry("revision".to_string())
            .or_insert_with(|| json!(snapshot.mesh_revision));
        if object.get("status").is_none() {
            let status = match (
                object.get("validation_status").and_then(Value::as_str),
                object.get("certificate_status").and_then(Value::as_str),
            ) {
                (Some("ok"), Some("accepted")) => "valid",
                (Some("failed"), _) | (_, Some("rejected")) => "invalid",
                _ => "unavailable",
            };
            object.insert("status".to_string(), json!(status));
        }
        if object.get("status_reasons").is_none() {
            let reasons = object
                .get("certificate_errors")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            object.insert("status_reasons".to_string(), Value::Array(reasons));
        }
        if object.get("certificate_revision").is_none() {
            object.insert(
                "certificate_revision".to_string(),
                json!(snapshot.mesh_revision),
            );
        }
        if let Some(reason) = artifact_stale_reason {
            if object.get("status").and_then(Value::as_str) == Some("valid") {
                object.insert("status".to_string(), json!("stale"));
            }
            let reasons = object
                .entry("status_reasons".to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Some(reasons) = reasons.as_array_mut() {
                reasons.push(json!(reason));
            }
        }
    }
    let resource = serde_json::from_value::<MeshPeriodicPairsResource>(value).map_err(|error| {
        ApiError::internal(format!(
            "periodic pairs artifact '{}' does not match periodic_pairs.v1: {error}",
            artifact_path.display()
        ))
    })?;
    Ok(Some(resource))
}

/// An artifact certificate is only current when its independently persisted
/// identity agrees with the live mesh.  Topology alone is insufficient: a
/// remesh can preserve node/face layout while changing the marker ownership
/// used to realize mirrored regions.  Material coefficient arrays are not
/// part of the thin live-mesh payload, so their full value comparison remains
/// owned by planner/runner revalidation; this check fail-closes the marker and
/// topology identity that the API can independently recompute.
fn persisted_periodic_certificate_matches_live_mesh(
    artifact: &Value,
    live_mesh: &FemMeshPayload,
) -> bool {
    let accepted = artifact
        .get("certificate_status")
        .and_then(Value::as_str)
        .is_some_and(|status| status == "accepted");
    if !accepted {
        return true;
    }
    let Some(certificate) = artifact.get("certificate").and_then(Value::as_object) else {
        return false;
    };
    let Ok(expected) = periodic_mesh_ir(live_mesh).periodic_mesh_certificate_v6() else {
        return false;
    };
    let expected_fields = [
        ("schema_version", expected.schema_version.as_str()),
        ("certificate_status", expected.certificate_status.as_str()),
        (
            "topology_fingerprint",
            expected.topology_fingerprint.as_str(),
        ),
        (
            "marker_map_fingerprint",
            expected.marker_map_fingerprint.as_str(),
        ),
    ];
    expected_fields.iter().all(|(field, expected_value)| {
        certificate
            .get(*field)
            .and_then(Value::as_str)
            .is_some_and(|actual| actual == *expected_value)
    })
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/shared-domain/manifest",
    responses(
        (status = 200, description = "Shared-domain mesh manifest for tree/selection metadata", body = MeshSharedDomainManifestResource),
        (status = 304, description = "Shared-domain mesh manifest not modified for the supplied ETag"),
        (status = 204, description = "No FEM mesh available"),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_shared_domain_manifest(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    let (snapshot, request_context) = current_snapshot_with_context(&state).await?;
    match snapshot.fem_mesh.as_ref() {
        Some(mesh) => {
            let provenance = mesh_build_provenance(&snapshot);
            let topology_hash = mesh.topology_fingerprint().to_owned();
            let generation_id = mesh.generation_id.as_deref().unwrap_or("no-generation");
            let validated_for_scene_revision = snapshot.scene_document.as_ref().and_then(|scene| {
                shared_domain_mesh_is_current(&snapshot, scene).then_some(scene.revision)
            });
            let representation = if mesh.quadratic_geometry.is_some() { "fmmt3:" } else { "" };
            let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
                "{representation}mesh-shared-domain-manifest:{generation_id}:{topology_hash}:{}:{}:{}:{validated_for_scene_revision:?}",
                snapshot.mesh_revision,
                provenance
                    .source_scene_revision
                    .map(|revision| revision.to_string())
                    .unwrap_or_else(|| "unknown".to_string()),
                provenance
                    .geometry_realization_revision
                    .map(|revision| revision.to_string())
                    .unwrap_or_else(|| "unknown".to_string())
            ));
            crate::validate_current_live_request_context(&state, &request_context).await?;
            // Revalidation is the common case; skip the per-part surface
            // extraction when the client already holds this manifest.
            Ok(
                crate::router_v2::handlers::shared::conditional_json_response_with(
                    &headers,
                    &etag,
                    || {
                        let topology_truth = mesh
                            .build_report
                            .as_ref()
                            .and_then(|report| typed_shared_domain_build_report_from_ir(&snapshot, report));
                        let facet_index =
                            crate::router_v2::handlers::shared::FacetGlobalOrdinalIndex::new(&mesh.facets);
                        MeshSharedDomainManifestResource {
                            revision: snapshot.mesh_revision,
                            source_scene_revision: provenance.source_scene_revision,
                            validated_for_scene_revision,
                            geometry_realization_revision: provenance.geometry_realization_revision,
                            mesh_name: mesh.mesh_name.clone(),
                            mesh_id: mesh.mesh_id.clone(),
                            topology_fingerprint: topology_hash.clone(),
                            topology_schema_version: Some(if mesh.quadratic_geometry.is_some() { 3 } else { 2 }),
                            topology_counts: Some(mesh_topology_counts(mesh)),
                            element_counts_by_type: topology_truth
                                .as_ref()
                                .map(|truth| truth.element_counts_by_type.clone())
                                .unwrap_or_default(),
                            facet_counts_by_type_and_role: topology_truth
                                .as_ref()
                                .map(|truth| truth.facet_counts_by_type_and_role.clone())
                                .unwrap_or_default(),
                            requested_layered_policy: topology_truth
                                .as_ref()
                                .and_then(|truth| truth.requested_layered_policy.clone()),
                            resolved_layered_policy: topology_truth
                                .as_ref()
                                .and_then(|truth| truth.resolved_layered_policy.clone()),
                            mixed_layer_topology_certificate: topology_truth
                                .as_ref()
                                .and_then(|truth| truth.mixed_layer_topology_certificate.clone()),
                            mixed_layer_topology_certificate_v2: topology_truth
                                .as_ref()
                                .and_then(|truth| truth.mixed_layer_topology_certificate_v2.clone()),
                            mixed_topology_provenance: topology_truth
                                .as_ref()
                                .and_then(|truth| truth.mixed_topology_provenance.clone()),
                            gmsh_version: topology_truth
                                .as_ref()
                                .and_then(|truth| truth.gmsh_version.clone()),
                            fallbacks_triggered: topology_truth
                                .as_ref()
                                .and_then(|truth| truth.fallbacks_triggered.clone()),
                            generation_id: mesh.generation_id.clone(),
                            domain_mesh_mode: mesh.domain_mesh_mode.clone(),
                            object_segments: mesh
                                .object_segments
                                .iter()
                                .map(MeshObjectSegmentResource::from)
                                .collect(),
                            mesh_parts: mesh
                                .mesh_parts
                                .iter()
                                .map(|part| {
                                    let mut resource = MeshPartResource::from(part);
                                    resource.region_id = snapshot
                                        .scene_document
                                        .as_ref()
                                        .and_then(|scene| mesh_part_region_id(scene, part));
                                    resource.element_counts_by_type = mesh_part_family_counts(mesh, part);
                                    if let Some((resolved_indices, surface_faces)) =
                                        crate::router_v2::handlers::shared::mesh_part_surface_faces_with_indices(
                                            mesh,
                                            part,
                                            &facet_index,
                                        )
                                    {
                                        resource.boundary_face_indices = resolved_indices;
                                        resource.surface_faces = surface_faces;
                                    }
                                    resource.surface_node_indices =
                                        (!resource.surface_faces.is_empty()).then(|| {
                                            crate::router_v2::handlers::shared::surface_node_indices_from_faces(
                                                &resource.surface_faces,
                                            )
                                        });
                                    resource
                                })
                                .collect(),
                            regions: snapshot
                                .scene_document
                                .as_ref()
                                .map(|scene| mesh_manifest_regions(scene, mesh))
                                .unwrap_or_default(),
                        }
                    },
                ),
            )
        }
        None => {
            crate::validate_current_live_request_context(&state, &request_context).await?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
    }
}

fn mesh_topology_counts(mesh: &FemMeshPayload) -> MeshTopologyCountsResource {
    MeshTopologyCountsResource {
        node_count: mesh.nodes.len() as u64,
        element_count: mesh.cell_count() as u64,
        boundary_face_count: mesh.facet_count() as u64,
    }
}
fn geometry_id_matches_region(
    geometry_id: &str,
    object_id: &str,
    aliases: &BTreeSet<String>,
) -> bool {
    if aliases.contains(geometry_id) {
        return true;
    }
    if let Some(stripped) = geometry_id.strip_prefix("region:") {
        if aliases.contains(stripped) {
            return true;
        }
    }
    if let Some((prefix, suffix)) = geometry_id.split_once(':') {
        if object_ids_match(prefix, object_id) && aliases.contains(suffix) {
            return true;
        }
    }
    false
}

fn mesh_part_region_id(
    scene: &SceneDocument,
    part: &FemMeshPartPayload,
) -> Option<String> {
    let part_object_id = part.object_id.as_deref()?;
    let part_geometry_id = part.geometry_id.as_deref().unwrap_or(part.id.as_str());
    let object = scene
        .objects
        .iter()
        .find(|obj| object_ids_match(part_object_id, &obj.id))?;
    for region in object.regions.iter().filter(|region| region.enabled) {
        let aliases = region_geometry_aliases(region.region_id.trim(), region.name.trim());
        if geometry_id_matches_region(part_geometry_id, &object.id, &aliases) {
            let rid = region.region_id.trim();
            return Some(if !rid.is_empty() {
                rid.to_string()
            } else {
                region.name.clone()
            });
        }
    }
    None
}

fn mesh_part_family_counts(
    mesh: &FemMeshPayload,
    part: &FemMeshPartPayload,
) -> BTreeMap<String, u64> {
    if let Some(certificate) = mesh.build_report.as_ref()
        .and_then(|report| report.mixed_layer_topology_certificate_v2.as_ref())
    {
        if let Some(object_id) = part.object_id.as_ref() {
            return certificate.magnetic_regions.iter()
                .find(|region| &region.object_id == object_id)
                .map(|region| region.cell_family_counts.clone())
                .unwrap_or_default();
        }
        if part.role == "air" || part.id == "airbox" {
            let mut counts = BTreeMap::new();
            for source_part in ["transition_air", "far_air"] {
                if let Some(families) = certificate.cell_family_counts_by_part.get(source_part) {
                    for (family, count) in families {
                        *counts.entry(family.clone()).or_default() += count;
                    }
                }
            }
            return counts;
        }
        return BTreeMap::new();
    }
    if let Some(certificate) = mesh
        .build_report
        .as_ref()
        .and_then(|report| report.mixed_layer_topology_certificate.as_ref())
    {
        let source_parts: &[&str] = if part.role == "air" || part.id == "airbox" {
            &["transition_air", "far_air"]
        } else if part.role == "magnetic_object" || part.object_id.is_some() {
            &["magnetic"]
        } else {
            &[]
        };
        let mut counts = BTreeMap::new();
        for source_part in source_parts {
            if let Some(families) = certificate.cell_family_counts_by_part.get(*source_part) {
                for (family, count) in families {
                    *counts.entry(family.clone()).or_default() += count;
                }
            }
        }
        return counts;
    }
    if !mesh_has_non_tet4_cells(mesh) {
        return BTreeMap::new();
    }
    let start = part.element_start as usize;
    let end = start.saturating_add(part.element_count as usize).min(mesh.cells.types.len());
    if start >= end {
        return BTreeMap::new();
    }
    let mut counts = BTreeMap::new();
    for cell_type in &mesh.cells.types[start..end] {
        *counts
            .entry(cell_type_family_name(*cell_type).to_string())
            .or_default() += 1;
    }
    counts
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/shared-domain/topology",
    params(
        ("If-None-Match" = Option<String>, Header, description = "Strong ETag from a previous shared-domain topology response"),
        ("Range" = Option<String>, Header, description = "Optional single byte range for chunked FMMT topology reads")
    ),
    responses(
        (status = 200, description = "Binary shared-domain FEM topology (FMMT v2 for affine geometry, FMMT v3 for quadratic geometry)", content_type = "application/octet-stream"),
        (status = 206, description = "Partial shared-domain FEM topology range (FMMT v2 for affine geometry, FMMT v3 for quadratic geometry)", content_type = "application/octet-stream"),
        (status = 304, description = "Shared-domain topology not modified for the supplied ETag"),
        (status = 409, description = "Active FEM topology is malformed"),
        (status = 416, description = "Requested topology byte range is not satisfiable"),
        (status = 204, description = "No FEM mesh available"),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_shared_domain_topology(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    let (snapshot, request_context) = current_snapshot_with_context(&state).await?;
    match snapshot.fem_mesh.as_ref() {
        Some(mesh) => {
            let generation_id = mesh.generation_id.as_deref().unwrap_or("no-generation");
            let topology_hash = mesh.topology_fingerprint().to_owned();
            let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
                "mesh-shared-domain-topology:{generation_id}:{topology_hash}:{}",
                snapshot.mesh_revision,
            ));
            let mut response =
                crate::router_v2::handlers::shared::conditional_fem_topology_response(
                    &state, &headers, &etag, mesh,
                )
                .map_err(ApiError::conflict)?;
            crate::router_v2::handlers::shared::insert_mesh_topology_hash_header(
                &mut response,
                &topology_hash,
            );
            crate::validate_current_live_request_context(&state, &request_context).await?;
            Ok(response)
        }
        None => {
            crate::validate_current_live_request_context(&state, &request_context).await?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/policies/objects/{object_id}",
    params(
        ("object_id" = String, Path, description = "Canonical scene object id")
    ),
    responses(
        (status = 200, description = "Current per-object mesh config", body = MeshObjectConfigResource),
        (status = 404, description = "No active workspace, scene document, or object"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_object_config(
    State(state): State<Arc<AppState>>,
    Path(object_id): Path<String>,
) -> Result<Json<MeshObjectConfigResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let scene = current_scene_document(&snapshot)?;
    let object = scene
        .objects
        .iter()
        .find(|entry| entry.id == object_id)
        .ok_or_else(|| ApiError::not_found(format!("object not found: {object_id}")))?;
    let config_state = current_object_mesh_config(object);
    let effective_config = Some(json_object_map(
        effective_object_mesh_config(config_state)?,
        "effective object mesh config",
    )?);
    let config = optional_json_object_map(config_state, "object mesh config")?;
    Ok(Json(MeshObjectConfigResource {
        revision: snapshot.mesh_revision,
        object_id,
        config,
        effective_config,
    }))
}

#[utoipa::path(
    put,
    path = "/v2/sessions/current/meshing/policies/objects/{object_id}",
    params(
        ("object_id" = String, Path, description = "Canonical scene object id")
    ),
    request_body = MeshObjectConfigReplaceRequest,
    responses(
        (status = 200, description = "Committed per-object mesh config", body = MeshObjectConfigResource),
        (status = 400, description = "Invalid per-object mesh config payload"),
        (status = 404, description = "No active workspace or object"),
        (status = 409, description = "Object mesh policy or CAD scene changed since the draft revision"),
        (status = 422, description = "CAD selection is unavailable or ambiguous"),
    ),
    tag = "meshing"
)]
pub async fn replace_mesh_object_config(
    State(state): State<Arc<AppState>>,
    Path(object_id): Path<String>,
    Json(req): Json<MeshObjectConfigReplaceRequest>,
) -> Result<Json<MeshObjectConfigResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let config = req
        .config
        .map(serde_json::to_value)
        .transpose()
        .map_err(|error| {
            ApiError::bad_request(format!("invalid object mesh config payload: {error}"))
        })?
        .map(serde_json::from_value::<ScriptBuilderPerGeometryMeshState>)
        .transpose()
        .map_err(|error| {
            ApiError::bad_request(format!("invalid object mesh config payload: {error}"))
        })?;
    let mut scene =
        crate::get_or_load_current_live_scene_document_for_context(&state, &request_context)
            .await?;
    let object = scene
        .objects
        .iter_mut()
        .find(|entry| entry.id == object_id)
        .ok_or_else(|| ApiError::not_found(format!("object not found: {object_id}")))?;
    object.object_mesh = config.clone();
    object.mesh_override = config.clone();
    if config.as_ref().is_some_and(|policy| {
        policy.size_fields.iter().any(|field| field.kind == "LocalRule")
    }) {
        fullmag_authoring::validate_scene_document_for_authoring(&scene)
            .map_err(|error| ApiError::bad_request(format!("invalid object mesh policy: {error}")))?;
    }

    let cad_rules = config.as_ref().into_iter()
        .flat_map(|policy| &policy.size_fields)
        .filter(|field| field.kind == "LocalRule" && field.params["enabled"] == true
            && field.params["target"]["kind"] == "cad")
        .map(|field| json!({"geometry": object_id, "params": field.params}))
        .collect::<Vec<_>>();
    if let Some(revision) = req.expected_scene_revision {
        super::cad_entities::check_revision(revision, scene.revision)?;
    } else if !cad_rules.is_empty() {
        return Err(ApiError::bad_request(
            "Active CAD rules require expected_scene_revision from the selected catalogue.",
        ));
    }
    if !cad_rules.is_empty() {
        if req.expected_revision.is_none() {
            return Err(ApiError::bad_request(
                "Active CAD rules require expected_revision from the saved mesh policy.",
            ));
        }
        super::cad_entities::inspect(&state, &request_context, &scene, Some(cad_rules)).await?;
    }

    // Hydration above can acquire the transition guard. Pin the revision only
    // afterwards and keep the guard through commit and response publication.
    let transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    if let Some(revision) = req.expected_scene_revision {
        super::cad_entities::check_live_revision(&state, revision).await?;
    }
    if let Some(expected) = req.expected_revision {
        let current = state.current_live_state.read().await;
        let revision = current.as_ref().ok_or_else(crate::missing_current_live_workspace_error)?.mesh_revision;
        if revision != expected {
            return Err(ApiError::conflict_with_code(
                "object_mesh_policy_stale_revision",
                format!("Object mesh policy changed since revision {expected} (current {revision}). Review the saved policy before applying."),
            ));
        }
    }
    let committed = crate::commit_current_live_scene_document_for_context_under_transition_lock(
        &state,
        &request_context,
        scene,
        &transition,
    ).await?;
    let revision = state.current_live_state.read().await.as_ref()
        .ok_or_else(crate::missing_current_live_workspace_error)?.mesh_revision;
    drop(transition);
    let object = committed
        .objects
        .iter()
        .find(|entry| entry.id == object_id)
        .ok_or_else(|| ApiError::internal(format!("committed object missing: {object_id}")))?;
    let config_state = current_object_mesh_config(object);
    let effective_config = Some(json_object_map(
        effective_object_mesh_config(config_state)?,
        "effective committed object mesh config",
    )?);
    let config = optional_json_object_map(config_state, "committed object mesh config")?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(MeshObjectConfigResource {
        revision,
        object_id,
        config,
        effective_config,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/objects/{object_id}/report",
    params(
        ("object_id" = String, Path, description = "Canonical scene object id")
    ),
    responses(
        (status = 200, description = "Per-object mesh report", body = MeshObjectReportResource),
        (status = 404, description = "No active workspace or object"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_object_report(
    State(state): State<Arc<AppState>>,
    Path(object_id): Path<String>,
) -> Result<Json<MeshObjectReportResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let scene = current_scene_document(&snapshot)?;
    let object = scene
        .objects
        .iter()
        .find(|entry| entry.id == object_id)
        .ok_or_else(|| ApiError::not_found(format!("object not found: {object_id}")))?;
    let mesh_workspace = current_mesh_workspace(&snapshot)?;
    let source_mesh = field_only_source_payload(&snapshot, &object_id)?;
    let last_build_summary = source_mesh.as_ref().map(|mesh| json!({
        "source": "pinned_current_source", "mesh_id": mesh.mesh_id,
        "generation_id": mesh.generation_id, "node_count": mesh.nodes.len(),
        "element_count": mesh.cells.len(), "boundary_face_count": mesh.facets.len(),
        "source_scene_revision": mesh_source_scene_revision(&snapshot),
        "markers": mesh.element_markers.iter().copied().collect::<BTreeSet<_>>(),
    })).unwrap_or_else(|| mesh_workspace.get("last_build_summary").cloned().unwrap_or(Value::Null));
    let report = Some(json!({
        "object_id": object.id,
        "object_name": object.name,
        "config": current_object_mesh_config(object),
        "effective_target": mesh_workspace
            .get("effective_per_object_targets")
            .and_then(|targets| targets.get(object_id.as_str()))
            .cloned()
            .unwrap_or(Value::Null),
        "last_build_summary": last_build_summary,
    }));
    Ok(Json(MeshObjectReportResource {
        revision: snapshot.mesh_revision,
        object_id,
        report,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/objects/{object_id}/quality",
    params(
        ("object_id" = String, Path, description = "Canonical scene object id")
    ),
    responses(
        (status = 200, description = "Per-object mesh quality", body = MeshObjectQualityResource),
        (status = 404, description = "No active workspace or object"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_object_quality(
    State(state): State<Arc<AppState>>,
    Path(object_id): Path<String>,
) -> Result<Json<MeshObjectQualityResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let scene = current_scene_document(&snapshot)?;
    scene
        .objects
        .iter()
        .find(|entry| entry.id == object_id)
        .ok_or_else(|| ApiError::not_found(format!("object not found: {object_id}")))?;
    let mesh_workspace = current_mesh_workspace(&snapshot)?;
    let quality = object_quality(&snapshot, mesh_workspace, &object_id)?;
    Ok(Json(MeshObjectQualityResource {
        revision: snapshot.mesh_revision,
        object_id,
        quality,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/regions/{region_id}/quality",
    params(
        ("region_id" = String, Path, description = "Authored or realized region id")
    ),
    responses(
        (status = 200, description = "Per-region mesh quality", body = MeshRegionQualityResource),
        (status = 404, description = "No active workspace, mesh, scene, or region membership"),
        (status = 422, description = "Authored region selection geometry cannot be evaluated", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_region_quality(
    State(state): State<Arc<AppState>>,
    Path(region_id): Path<String>,
) -> Result<Json<MeshRegionQualityResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let scene = current_scene_document(&snapshot)?;
    let mesh = snapshot
        .fem_mesh
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active FEM mesh"))?;
    let null_workspace = Value::Null;
    let mesh_workspace = snapshot.mesh_workspace.as_deref().unwrap_or(&null_workspace);
    let membership =
        crate::router_v2::handlers::data::mesh_region_membership::build_mesh_region_membership(
            scene,
            mesh,
            snapshot.mesh_revision,
            snapshot.region_realization_revisions.membership,
            &region_id,
        )?
        .ok_or_else(|| {
            ApiError::not_found(format!("mesh region membership '{region_id}' not found"))
        })?;
    let quality = region_quality(&snapshot, mesh_workspace, &membership)?;
    Ok(Json(MeshRegionQualityResource {
        revision: snapshot.mesh_revision,
        region_id,
        quality,
    }))
}

/// Keep the object resource small. Large crossing lists and measurements are
/// available on the shared-domain resource, keyed by owner and generation.
fn object_size_field_summary(
    snapshot: &SessionStateResponse,
    scene: &SceneDocument,
    workspace: &Value,
    object_id: &str,
) -> Value {
    let generation = snapshot.fem_mesh.as_ref().and_then(|mesh| mesh.generation_id.as_deref());
    let Some(id) = generation.filter(|id| !id.trim().is_empty()) else {
        return json!({"status":"unavailable","reason":"No published mesh generation."});
    };
    let fields = current_size_fields(snapshot, workspace);
    if fields.source.as_deref() == Some("unavailable") {
        return json!({"status":"unavailable","mesh_generation_id":id,"reason":fields.reason});
    }
    let current = bound_mesh_is_current(snapshot, scene).unwrap_or_else(|| {
        workspace_describes_displayed_mesh(snapshot, workspace)
            && recorded_mesh_source_revision(workspace) == Some(scene.revision)
    });
    if !current {
        return json!({"status":"stale","mesh_generation_id":id});
    }
    let mut reported = 0usize;
    let mut hits = 0usize;
    let mut applied = 0usize;
    let mut skipped = 0usize;
    let mut rejected = 0usize;
    let mut requested = 0usize;
    let mut missing_owner = false;
    for field in &fields.fields {
        let owner = field.owner_object_id.as_deref().or_else(|| {
            let source = field.source.as_deref()?;
            source.strip_prefix("object:").or_else(|| source.strip_prefix("object_mesh:"))
        });
        let Some(owner) = owner else {
            missing_owner |= field.rule_id.is_some();
            continue;
        };
        if owner != object_id { continue; }
        reported += 1;
        if field.hit_id.is_some() { hits += 1; }
        match field.status.as_str() {
            "applied" if field.applied != Some(false) => applied += 1,
            "skipped" | "ignored" => skipped += 1,
            "rejected" => rejected += 1,
            "requested" => requested += 1,
            _ => {}
        }
    }
    if reported == 0 && missing_owner {
        return json!({"status":"unavailable","mesh_generation_id":id,
            "reason":"The report does not identify the owner of all local rules."});
    }
    json!({
        "status":"current", "mesh_generation_id":id,
        "reported":reported, "hits":hits, "applied":applied, "skipped":skipped,
        "rejected":rejected, "requested":requested
    })
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/objects/{object_id}/size-field",
    params(
        ("object_id" = String, Path, description = "Canonical scene object id")
    ),
    responses(
        (status = 200, description = "Per-object size-field projection", body = MeshObjectSizeFieldResource),
        (status = 404, description = "No active workspace or object"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_object_size_field(
    State(state): State<Arc<AppState>>,
    Path(object_id): Path<String>,
) -> Result<Json<MeshObjectSizeFieldResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let scene = current_scene_document(&snapshot)?;
    let object = scene
        .objects
        .iter()
        .find(|entry| entry.id == object_id)
        .ok_or_else(|| ApiError::not_found(format!("object not found: {object_id}")))?;
    let config = current_object_mesh_config(object);
    let workspace = current_mesh_workspace(&snapshot)?;
    let size_field = (config.is_some() || snapshot.fem_mesh.is_some()).then(|| json!({
        // Legacy keys remain the saved authoring intent, even for disabled rules.
        "size_fields": config.map(|policy| policy.size_fields.as_slice()).unwrap_or_default(),
        "operations": config.map(|policy| policy.operations.as_slice()).unwrap_or_default(),
        "realization_summary": object_size_field_summary(&snapshot, scene, workspace, &object_id),
    }));
    Ok(Json(MeshObjectSizeFieldResource {
        revision: snapshot.mesh_revision,
        object_id,
        size_field,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/objects/{object_id}/topology",
    params(
        ("If-None-Match" = Option<String>, Header, description = "Strong ETag from a previous object-topology response"),
        ("Range" = Option<String>, Header, description = "Optional single byte range for chunked FMMT topology reads"),
        ("object_id" = String, Path, description = "Canonical scene object id")
    ),
    responses(
        (status = 200, description = "Binary per-object FEM topology (FMMT v2 for affine geometry, FMMT v3 for quadratic geometry)", content_type = "application/octet-stream"),
        (status = 206, description = "Partial per-object FEM topology range (FMMT v2 for affine geometry, FMMT v3 for quadratic geometry)", content_type = "application/octet-stream"),
        (status = 304, description = "Per-object topology not modified for the supplied ETag"),
        (status = 409, description = "Selected FEM topology is malformed"),
        (status = 416, description = "Requested topology byte range is not satisfiable"),
        (status = 204, description = "No FEM mesh available"),
        (status = 404, description = "No active workspace or object mesh"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_object_topology(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(object_id): Path<String>,
) -> Result<axum::response::Response, ApiError> {
    let (snapshot, request_context) = current_snapshot_with_context(&state).await?;
    let source_mesh = field_only_source_payload(&snapshot, &object_id)?;
    match source_mesh.as_ref().or(snapshot.fem_mesh.as_deref()) {
        Some(mesh) => {
            let object_mesh = if source_mesh.is_some() {
                // All electrical regions and both sides of the source cut
                // belong to this object; the first part is not the union.
                mesh.clone()
            } else {
                subset_object_mesh(mesh, &object_id)
                    .map_err(ApiError::conflict)?
                    .ok_or_else(|| ApiError::not_found(format!("object mesh not found: {object_id}")))?
            };
            let generation_id = mesh.generation_id.as_deref().unwrap_or("no-generation");
            let topology_hash = fullmag_runner::fem_mesh_topology_fingerprint(&object_mesh);
            let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
                "mesh-object-topology:{object_id}:{generation_id}:{topology_hash}:{}",
                snapshot.mesh_revision,
            ));
            let mut response =
                crate::router_v2::handlers::shared::conditional_fem_topology_response(
                    &state,
                    &headers,
                    &etag,
                    &object_mesh,
                )
                .map_err(ApiError::conflict)?;
            crate::router_v2::handlers::shared::insert_mesh_topology_hash_header(
                &mut response,
                &topology_hash,
            );
            crate::validate_current_live_request_context(&state, &request_context).await?;
            Ok(response)
        }
        None => {
            crate::validate_current_live_request_context(&state, &request_context).await?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/parts/{part_id}/topology",
    params(
        ("If-None-Match" = Option<String>, Header, description = "Strong ETag from a previous part-topology response"),
        ("Range" = Option<String>, Header, description = "Optional single byte range for chunked FMMT topology reads"),
        ("part_id" = String, Path, description = "Stable FEM mesh part id, for example an airbox part")
    ),
    responses(
        (status = 200, description = "Binary per-part FEM topology (FMMT v2 for affine geometry, FMMT v3 for quadratic geometry)", content_type = "application/octet-stream"),
        (status = 206, description = "Partial per-part FEM topology range (FMMT v2 for affine geometry, FMMT v3 for quadratic geometry)", content_type = "application/octet-stream"),
        (status = 304, description = "Per-part topology not modified for the supplied ETag"),
        (status = 409, description = "Selected FEM topology is malformed"),
        (status = 416, description = "Requested topology byte range is not satisfiable"),
        (status = 204, description = "No FEM mesh available"),
        (status = 404, description = "No active workspace or mesh part"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_part_topology(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(part_id): Path<String>,
) -> Result<axum::response::Response, ApiError> {
    let (snapshot, request_context) = current_snapshot_with_context(&state).await?;
    match snapshot.fem_mesh.as_ref() {
        Some(mesh) => {
            let part_mesh = subset_part_mesh(mesh, &part_id)
                .map_err(ApiError::conflict)?
                .ok_or_else(|| ApiError::not_found(format!("mesh part not found: {part_id}")))?;
            let generation_id = mesh.generation_id.as_deref().unwrap_or("no-generation");
            let topology_hash = fullmag_runner::fem_mesh_topology_fingerprint(&part_mesh);
            let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
                "mesh-part-topology:{part_id}:{generation_id}:{topology_hash}:{}",
                snapshot.mesh_revision,
            ));
            let mut response =
                crate::router_v2::handlers::shared::conditional_fem_topology_response(
                    &state, &headers, &etag, &part_mesh,
                )
                .map_err(ApiError::conflict)?;
            crate::router_v2::handlers::shared::insert_mesh_topology_hash_header(
                &mut response,
                &topology_hash,
            );
            crate::validate_current_live_request_context(&state, &request_context).await?;
            Ok(response)
        }
        None => {
            crate::validate_current_live_request_context(&state, &request_context).await?;
            Ok(StatusCode::NO_CONTENT.into_response())
        }
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/{mesh_id}/parts/{part_id}/histogram-bins/{metric}/{bin_index}/elements",
    params(
        ("mesh_id" = String, Path, description = "Shared-domain mesh id. The aliases shared-domain, shared_domain, and study_domain resolve to the current FEM solver mesh."),
        ("part_id" = String, Path, description = "Stable FEM mesh part id, for example airbox"),
        ("metric" = String, Path, description = "Histogram metric: characteristic_size, tetra_size, edge_length, volume, sicn, or gamma"),
        ("bin_index" = u32, Path, description = "Zero-based histogram bin index")
    ),
    responses(
        (status = 200, description = "Source element and node indices for a mesh histogram bin", body = MeshHistogramBinElementsResource),
        (status = 204, description = "No FEM mesh available"),
        (status = 400, description = "Invalid histogram metric or bin index"),
        (status = 404, description = "No active workspace, mesh, or mesh part"),
        (status = 409, description = "Mixed or otherwise non-tet4 topology is not supported for histogram selection", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_histogram_bin_elements(
    State(state): State<Arc<AppState>>,
    Path((mesh_id, part_id, metric, bin_index)): Path<(String, String, String, u32)>,
) -> Result<axum::response::Response, ApiError> {
    let (snapshot, request_context) = current_snapshot_with_context(&state).await?;
    let Some(mesh) = snapshot.fem_mesh.as_ref() else {
        crate::validate_current_live_request_context(&state, &request_context).await?;
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    if !matches_shared_domain_mesh_id(mesh, &mesh_id) {
        return Err(ApiError::not_found(format!("mesh not found: {mesh_id}")));
    }
    let metric = MeshHistogramMetric::from_path_segment(&metric)?;
    let quality_values = if let Some(quality_metric) = metric.quality_metric() {
        let mesh_workspace = current_mesh_workspace(&snapshot)?;
        let expected_topology_fingerprint =
            Some(mesh.topology_fingerprint().to_owned());
        let Some(artifact) = read_mesh_quality_data_artifact(
            mesh_workspace,
            expected_topology_fingerprint.as_deref(),
        )?
        else {
            return Err(ApiError::bad_request(format!(
                "histogram metric {} requires per-element mesh quality data",
                metric.as_str()
            )));
        };
        per_element_quality_metric_from_fmmq(&artifact.bytes, quality_metric)?.ok_or_else(|| {
            ApiError::bad_request(format!(
                "per-element mesh quality data does not include {}",
                metric.as_str()
            ))
        })?
    } else {
        Vec::new()
    };
    let resource = mesh_histogram_bin_elements(mesh, &part_id, metric, bin_index, &quality_values)?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(resource).into_response())
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/policies/interfaces/{interface_id}",
    params(
        ("interface_id" = String, Path, description = "Canonical stable interface id")
    ),
    responses(
        (status = 200, description = "Current per-interface mesh config", body = MeshInterfaceConfigResource),
        (status = 404, description = "No active workspace or scene document"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_interface_config(
    State(state): State<Arc<AppState>>,
    Path(interface_id): Path<String>,
) -> Result<Json<MeshInterfaceConfigResource>, ApiError> {
    let (snapshot, request_context) = current_snapshot_with_context(&state).await?;
    let scene = current_scene_document(&snapshot)?;
    let config = scene
        .study
        .mesh_interfaces
        .iter()
        .find(|entry| entry.interface_id == interface_id)
        .map(|entry| serde_json::to_value(&entry.config))
        .transpose()
        .map_err(|error| {
            ApiError::internal(format!(
                "failed to serialize interface mesh config: {error}"
            ))
        })?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    Ok(Json(MeshInterfaceConfigResource {
        revision: snapshot.mesh_revision,
        interface_id,
        config,
    }))
}

#[utoipa::path(
    put,
    path = "/v2/sessions/current/meshing/policies/interfaces/{interface_id}",
    params(
        ("interface_id" = String, Path, description = "Canonical stable interface id")
    ),
    request_body = MeshInterfaceConfigReplaceRequest,
    responses(
        (status = 200, description = "Committed per-interface mesh config", body = MeshInterfaceConfigResource),
        (status = 400, description = "Invalid interface mesh config payload"),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn replace_mesh_interface_config(
    State(state): State<Arc<AppState>>,
    Path(interface_id): Path<String>,
    Json(req): Json<MeshInterfaceConfigReplaceRequest>,
) -> Result<Json<MeshInterfaceConfigResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let config = req
        .config
        .map(serde_json::from_value::<ScriptBuilderPerGeometryMeshState>)
        .transpose()
        .map_err(|error| {
            ApiError::bad_request(format!("invalid interface mesh config payload: {error}"))
        })?;
    let (owner_a, owner_b) = resolve_interface_owners(&interface_id, req.owner_a, req.owner_b)?;

    let mut scene =
        crate::get_or_load_current_live_scene_document_for_context(&state, &request_context)
            .await?;
    if let Some(index) = scene
        .study
        .mesh_interfaces
        .iter()
        .position(|entry| entry.interface_id == interface_id)
    {
        if let Some(config) = config.clone() {
            scene.study.mesh_interfaces[index] = SceneMeshInterface {
                interface_id: interface_id.clone(),
                owner_a: owner_a.clone(),
                owner_b: owner_b.clone(),
                config,
            };
        } else {
            scene.study.mesh_interfaces.remove(index);
        }
    } else if let Some(config) = config.clone() {
        scene.study.mesh_interfaces.push(SceneMeshInterface {
            interface_id: interface_id.clone(),
            owner_a: owner_a.clone(),
            owner_b: owner_b.clone(),
            config,
        });
    }

    let _committed =
        crate::commit_current_live_scene_document_for_context(&state, &request_context, scene)
            .await?;
    let snapshot = current_snapshot(&state).await?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let committed_scene = current_scene_document(&snapshot)?;
    let config = committed_scene
        .study
        .mesh_interfaces
        .iter()
        .find(|entry| entry.interface_id == interface_id)
        .map(|entry| serde_json::to_value(&entry.config))
        .transpose()
        .map_err(|error| {
            ApiError::internal(format!(
                "failed to serialize committed interface mesh config: {error}"
            ))
        })?;
    Ok(Json(MeshInterfaceConfigResource {
        revision: snapshot.mesh_revision,
        interface_id,
        config,
    }))
}

/// An interface ID survives policy edits. Only the exact saved definition
/// or a validated current input binding can connect a row to today's policy.
fn interface_policy_matches_build(
    snapshot: &SessionStateResponse,
    scene: &SceneDocument,
    workspace: &Value,
    entry: &SceneMeshInterface,
) -> bool {
    if let Some(matches) = bound_mesh_is_current(snapshot, scene) {
        return matches;
    }
    if !workspace_describes_displayed_mesh(snapshot, workspace) {
        return false;
    }
    if let Some(saved) = workspace.pointer("/last_build_summary/canonical_policy_snapshot/mesh_interfaces") {
        let Some(entries) = saved.as_array() else { return false };
        let mut matching = entries.iter().filter(|item| {
            item["interface_id"].as_str() == Some(entry.interface_id.as_str())
        });
        return matching.next().is_some_and(|item| {
            serde_json::from_value::<SceneMeshInterface>(item.clone()).as_ref().ok() == Some(entry)
        }) && matching.next().is_none();
    }
    recorded_mesh_source_revision(workspace) == Some(scene.revision)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/interfaces/{interface_id}/report",
    params(
        ("interface_id" = String, Path, description = "Canonical stable interface id")
    ),
    responses(
        (status = 200, description = "Per-interface mesh report", body = MeshInterfaceReportResource),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_interface_report(
    State(state): State<Arc<AppState>>,
    Path(interface_id): Path<String>,
) -> Result<Json<MeshInterfaceReportResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let scene = current_scene_document(&snapshot)?;
    let workspace = current_mesh_workspace(&snapshot)?;
    let report = scene
        .study
        .mesh_interfaces
        .iter()
        .find(|entry| entry.interface_id == interface_id)
        .map(|entry| {
            let rule_id = format!("interface-{}", entry.interface_id);
            let mesh = snapshot.fem_mesh.as_deref();
            let generation = mesh.and_then(|mesh| mesh.generation_id.as_deref());
            let mut fields = if generation.is_some_and(|id| !id.trim().is_empty()) {
                current_size_fields(&snapshot, workspace)
            } else {
                unavailable_size_fields("No size field report is bound to this mesh generation.")
            };
            fields.fields.retain(|field| {
                field.rule_id.as_deref() == Some(rule_id.as_str())
                    && field.owner_object_id.as_deref().is_none_or(|id| id == entry.owner_a)
                    && field.hit_id.as_deref().is_none_or(|id| id == entry.owner_b)
            });
            let stale_policy = !fields.fields.is_empty() &&
                !interface_policy_matches_build(&snapshot, scene, workspace, entry);
            if stale_policy {
                fields.fields.clear();
            }
            let (status, reason) = match fields.fields.as_slice() {
                [] if stale_policy => ("out_of_date", Some("The saved interface policy does not match a confirmed build. Rebuild to verify it.")),
                [] if fields.source.as_deref() == Some("unavailable") => {
                    ("unavailable", fields.reason.as_deref())
                }
                [] => ("not_reported", Some("The current report has no row for this interface.")),
                [field] => (field.status.as_str(), field.reason.as_deref()),
                _ => ("ambiguous", Some("Multiple size fields match this interface.")),
            };
            json!({
                "interface_id": entry.interface_id,
                "owner_a": entry.owner_a,
                "owner_b": entry.owner_b,
                "config": entry.config,
                "mesh_generation_id": generation,
                "rule_id": rule_id,
                "realization_status": status,
                "realization_reason": reason,
                "size_fields_realized": fields.fields,
            })
        });
    Ok(Json(MeshInterfaceReportResource {
        revision: snapshot.mesh_revision,
        interface_id,
        report,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/meshes/interfaces/{interface_id}/quality",
    params(
        ("interface_id" = String, Path, description = "Canonical stable interface id")
    ),
    responses(
        (status = 200, description = "Per-interface mesh quality", body = MeshInterfaceQualityResource),
        (status = 404, description = "No active workspace"),
    ),
    tag = "meshing"
)]
pub async fn get_mesh_interface_quality(
    State(state): State<Arc<AppState>>,
    Path(interface_id): Path<String>,
) -> Result<Json<MeshInterfaceQualityResource>, ApiError> {
    let snapshot = current_snapshot(&state).await?;
    let quality = snapshot
        .fem_mesh
        .as_ref()
        .and_then(|mesh| interface_quality(mesh, &interface_id));
    Ok(Json(MeshInterfaceQualityResource {
        revision: snapshot.mesh_revision,
        interface_id,
        quality,
    }))
}

async fn current_snapshot(state: &Arc<AppState>) -> Result<SessionStateResponse, ApiError> {
    Ok(current_snapshot_with_context(state).await?.0)
}

async fn current_snapshot_with_context(
    state: &Arc<AppState>,
) -> Result<(SessionStateResponse, CurrentLiveRequestContext), ApiError> {
    let request_context = crate::capture_current_live_request_context(state).await?;
    let snapshot = state
        .current_live_state
        .read()
        .await
        .as_ref()
        .cloned()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        &snapshot,
        &request_context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;
    Ok((snapshot, request_context))
}

fn current_scene_document(snapshot: &SessionStateResponse) -> Result<&SceneDocument, ApiError> {
    snapshot
        .scene_document
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no scene document available for current workspace"))
}

fn current_mesh_workspace(snapshot: &SessionStateResponse) -> Result<&Value, ApiError> {
    // When no mesh build has occurred yet the workspace is None.
    // Return a static empty object so handlers can safely call .get()
    // and produce empty/default responses rather than HTTP 404.
    static EMPTY_MESH_WORKSPACE: std::sync::LazyLock<Value> =
        std::sync::LazyLock::new(|| Value::Object(serde_json::Map::new()));
    Ok(snapshot
        .mesh_workspace
        .as_deref()
        .unwrap_or(&EMPTY_MESH_WORKSPACE))
}

fn workspace_value_at<'a>(root: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = root;
    for key in path {
        current = current.get(*key)?;
    }
    Some(current)
}

fn first_workspace_value(root: &Value, paths: &[&[&str]]) -> Option<Value> {
    paths
        .iter()
        .find_map(|path| workspace_value_at(root, path).cloned())
}

fn first_workspace_string(root: &Value, paths: &[&[&str]]) -> Option<String> {
    paths
        .iter()
        .find_map(|path| workspace_value_at(root, path).and_then(Value::as_str))
        .map(ToOwned::to_owned)
}

fn first_workspace_u64(root: &Value, paths: &[&[&str]]) -> Option<u64> {
    paths
        .iter()
        .find_map(|path| workspace_value_at(root, path).and_then(Value::as_u64))
}

fn first_workspace_u128(root: &Value, paths: &[&[&str]]) -> Option<u128> {
    paths.iter().find_map(|path| {
        workspace_value_at(root, path)
            .and_then(Value::as_u64)
            .map(u128::from)
    })
}

fn workspace_mesh_statistics(workspace: &Value, mesh: Option<&FemMeshPayload>) -> Option<Value> {
    let attached = mesh.and_then(|m| m.build_report.as_ref())
        .and_then(|report| report.mesh_statistics.as_ref())
        .filter(|value| !value.is_null());
    let mut stats = attached
        .or_else(|| workspace_value_at(workspace, &["mesh_statistics"]).filter(|v| v.is_object()))
        .or_else(|| workspace_value_at(workspace, &["last_build_summary", "mesh_statistics"])
            .filter(|v| v.is_object()))?
        .clone();
    // Only the report carried by this very topology can inherit its identity.
    // Workspace fallbacks need the generation stored by their original publisher.
    if let Some(current) = mesh.and_then(|m| m.generation_id.as_deref()) {
        match stats.get("generation_id").and_then(Value::as_str) {
            Some(id) if id != current => return None,
            None if attached.is_some() && stats.is_object() => stats["generation_id"] = json!(current),
            _ => {}
        }
    }
    Some(stats)
}

fn derive_mesh_quality_gates(snapshot: &SessionStateResponse, mesh_workspace: &Value) -> Value {
    let mesh = snapshot.fem_mesh.as_ref();
    let element_count = mesh.map(|mesh| mesh.cell_count()).unwrap_or_default();
    let node_count = mesh.map(|mesh| mesh.nodes.len()).unwrap_or_default();
    let marker_coverage = mesh
        .map(|mesh| mesh.element_markers.len() == mesh.cell_count())
        .unwrap_or(false);
    let outer_boundary_present = mesh
        .map(|mesh| mesh.boundary_markers.iter().any(|marker| *marker == 99))
        .unwrap_or(false);
    json!({
        "source": "derived_from_current_fem_mesh",
        "status": if element_count > 0 && marker_coverage { "pass" } else { "pending" },
        "reason": "mesh_quality_gates is missing from the current mesh workspace/build report",
        "checks": [
            {
                "id": "non_empty_tetrahedra",
                "status": if element_count > 0 { "pass" } else { "pending" },
                "value": element_count
            },
            {
                "id": "non_empty_nodes",
                "status": if node_count > 0 { "pass" } else { "pending" },
                "value": node_count
            },
            {
                "id": "element_marker_coverage",
                "status": if marker_coverage { "pass" } else { "pending" },
                "value": marker_coverage
            },
            {
                "id": "outer_boundary_marker_present",
                "status": if outer_boundary_present { "pass" } else { "pending" },
                "value": outer_boundary_present
            }
        ],
        "mesh_quality_summary": mesh_workspace.get("mesh_quality_summary").cloned().unwrap_or(Value::Null),
        "mesh_statistics": workspace_mesh_statistics(mesh_workspace, snapshot.fem_mesh.as_deref()).unwrap_or(Value::Null)
    })
}

fn current_universe_mesh_config(scene: &SceneDocument) -> Option<&ScriptBuilderUniverseState> {
    scene
        .study
        .universe_mesh
        .as_ref()
        .or(scene.universe.as_ref())
}

fn current_object_mesh_config(object: &SceneObject) -> Option<&ScriptBuilderPerGeometryMeshState> {
    object
        .object_mesh
        .as_ref()
        .or(object.mesh_override.as_ref())
}

fn json_object_map(value: Value, context: &str) -> Result<BTreeMap<String, Value>, ApiError> {
    serde_json::from_value(value)
        .map_err(|error| ApiError::internal(format!("failed to serialize {context}: {error}")))
}

fn optional_json_object_map<T: Serialize>(
    value: Option<&T>,
    context: &str,
) -> Result<Option<BTreeMap<String, Value>>, ApiError> {
    value
        .map(|entry| {
            serde_json::to_value(entry)
                .map_err(|error| {
                    ApiError::internal(format!("failed to serialize {context}: {error}"))
                })
                .and_then(|value| json_object_map(value, context))
        })
        .transpose()
}

fn effective_universe_mesh_config(
    config: Option<&ScriptBuilderUniverseState>,
) -> Result<Value, ApiError> {
    let mut effective = json!({
        "mode": "auto",
        "padding": [0.0, 0.0, 0.0],
        "airbox_growth_rate": 1.3,
        "airbox_grading": "geometric",
    });
    if let Some(config) = config {
        merge_json_object(
            &mut effective,
            serde_json::to_value(config).map_err(|error| {
                ApiError::internal(format!(
                    "failed to serialize effective universe mesh config: {error}"
                ))
            })?,
        );
    }
    Ok(effective)
}

fn effective_object_mesh_config(
    config: Option<&ScriptBuilderPerGeometryMeshState>,
) -> Result<Value, ApiError> {
    let mut effective = json!({
        "mode": "inherit",
        "algorithm_2d": 6,
        "algorithm_3d": 1,
        "size_factor": 1.0,
        "size_from_curvature": 0,
        "narrow_regions": 0,
        "smoothing_steps": 1,
        "optimize_iterations": 1,
        "compute_quality": true,
        "per_element_quality": true,
        "through_thickness_symmetric": false,
        "build_requested": false,
    });
    if let Some(config) = config {
        merge_json_object(
            &mut effective,
            serde_json::to_value(config).map_err(|error| {
                ApiError::internal(format!(
                    "failed to serialize effective object mesh config: {error}"
                ))
            })?,
        );
    }
    Ok(effective)
}

fn merge_json_object(target: &mut Value, overlay: Value) {
    let (Some(target), Some(overlay)) = (target.as_object_mut(), overlay.as_object()) else {
        return;
    };
    for (key, value) in overlay {
        target.insert(key.clone(), value.clone());
    }
}

fn resolve_interface_owners(
    interface_id: &str,
    owner_a: Option<String>,
    owner_b: Option<String>,
) -> Result<(String, String), ApiError> {
    match (owner_a, owner_b) {
        (Some(owner_a), Some(owner_b)) => Ok((owner_a, owner_b)),
        (Some(owner_a), None) => {
            let (_, parsed_b) = parse_interface_owners(interface_id).ok_or_else(|| {
                ApiError::bad_request(format!(
                    "interface owners missing and interface_id is not parseable: {interface_id}"
                ))
            })?;
            Ok((owner_a, parsed_b))
        }
        (None, Some(owner_b)) => {
            let (parsed_a, _) = parse_interface_owners(interface_id).ok_or_else(|| {
                ApiError::bad_request(format!(
                    "interface owners missing and interface_id is not parseable: {interface_id}"
                ))
            })?;
            Ok((parsed_a, owner_b))
        }
        (None, None) => parse_interface_owners(interface_id).ok_or_else(|| {
            ApiError::bad_request(format!(
                "interface owners missing and interface_id is not parseable: {interface_id}"
            ))
        }),
    }
}

fn parse_interface_owners(interface_id: &str) -> Option<(String, String)> {
    let (owner_a, owner_b) = interface_id.split_once('|')?;
    if owner_a.is_empty() || owner_b.is_empty() {
        return None;
    }
    Some((owner_a.to_string(), owner_b.to_string()))
}

fn marker_from_value(value: &Value) -> Option<u32> {
    value.as_u64().and_then(|marker| u32::try_from(marker).ok())
}

fn scope_marker(scope: &Value) -> Option<u32> {
    scope.get("marker").and_then(marker_from_value)
}

fn scope_kind(scope: &Value) -> Option<&str> {
    scope.get("kind").and_then(Value::as_str)
}

fn filtered_worst_entries(value: Option<&Value>, marker: u32) -> Vec<Value> {
    value
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter(|entry| entry.get("marker").and_then(marker_from_value) == Some(marker))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn scoped_mesh_statistics(
    mesh_workspace: &Value,
    mesh: Option<&FemMeshPayload>,
    marker: Option<u32>,
    kind: Option<&str>,
) -> Option<Value> {
    let mesh_statistics = workspace_mesh_statistics(mesh_workspace, mesh)?;
    let scopes = mesh_statistics.get("scopes").and_then(Value::as_array)?;
    let scope = scopes.iter().find(|scope| {
        marker.is_some_and(|marker| scope_marker(scope) == Some(marker))
            || kind.is_some_and(|kind| scope_kind(scope) == Some(kind))
    })?;
    let mut projection = serde_json::Map::new();
    for key in ["mesh_name", "quality_source", "generation_id"] {
        if let Some(value) = mesh_statistics.get(key) {
            projection.insert(key.to_string(), value.clone());
        }
    }
    projection.insert("global".to_string(), scope.clone());
    projection.insert("scopes".to_string(), Value::Array(vec![scope.clone()]));

    if let Some(marker) = marker.or_else(|| scope_marker(scope)) {
        let scope_worst = scope
            .get("worst_elements")
            .and_then(Value::as_array)
            .filter(|entries| !entries.is_empty())
            .cloned();
        let worst_elements = scope_worst
            .unwrap_or_else(|| filtered_worst_entries(mesh_statistics.get("worst_elements"), marker));
        projection.insert("worst_elements".to_string(), Value::Array(worst_elements));

        let scope_worst_by_metric = scope
            .get("worst_elements_by_metric")
            .and_then(Value::as_object)
            .filter(|metrics| !metrics.is_empty());
        if let Some(metrics) = scope_worst_by_metric {
            projection.insert(
                "worst_elements_by_metric".to_string(),
                Value::Object(metrics.clone()),
            );
        } else if let Some(metrics) = mesh_statistics
            .get("worst_elements_by_metric")
            .and_then(Value::as_object)
        {
            let mut filtered_metrics = serde_json::Map::new();
            for (metric, entries) in metrics {
                filtered_metrics.insert(
                    metric.clone(),
                    Value::Array(filtered_worst_entries(Some(entries), marker)),
                );
            }
            projection.insert(
                "worst_elements_by_metric".to_string(),
                Value::Object(filtered_metrics),
            );
        }
    }

    Some(Value::Object(projection))
}

fn legacy_domain_volume_ratio(quality: &Value) -> Value {
    match (
        quality.get("volume_min").and_then(Value::as_f64),
        quality.get("volume_max").and_then(Value::as_f64),
    ) {
        (Some(min), Some(max)) if min.is_finite() && max.is_finite() && min > 0.0 => {
            json!(max / min)
        }
        _ => Value::Null,
    }
}

fn legacy_domain_quality_statistics(marker: u32, label: &str, quality: &Value) -> Option<Value> {
    if !quality.is_object() {
        return None;
    }
    Some(json!({
        "quality_source": "per_domain_quality",
        "global": {
            "scope_id": format!("marker:{marker}"),
            "kind": if marker == 0 { "airbox" } else { "domain" },
            "label": label,
            "role": if marker == 0 { "air" } else { "domain" },
            "marker": marker,
            "element_count": quality.get("n_elements").cloned().unwrap_or(Value::Null),
            "sicn": {
                "min": quality.get("sicn_min").cloned().unwrap_or(Value::Null),
                "max": quality.get("sicn_max").cloned().unwrap_or(Value::Null),
                "mean": quality.get("sicn_mean").cloned().unwrap_or(Value::Null),
                "p05": quality.get("sicn_p5").cloned().unwrap_or(Value::Null),
                "histogram": quality.get("sicn_histogram").cloned().unwrap_or(Value::Null)
            },
            "gamma": {
                "min": quality.get("gamma_min").cloned().unwrap_or(Value::Null),
                "mean": quality.get("gamma_mean").cloned().unwrap_or(Value::Null),
                "histogram": quality.get("gamma_histogram").cloned().unwrap_or(Value::Null)
            },
            "volume": {
                "min": quality.get("volume_min").cloned().unwrap_or(Value::Null),
                "max": quality.get("volume_max").cloned().unwrap_or(Value::Null),
                "mean": quality.get("volume_mean").cloned().unwrap_or(Value::Null),
                "std": quality.get("volume_std").cloned().unwrap_or(Value::Null),
                "ratio": legacy_domain_volume_ratio(quality)
            }
        }
    }))
}

const TET10_VOLUME_DEFINITION: &str = "quadratic_tet10_jacobian_integral";

fn merge_mesh_scope_size_statistics(
    quality: &mut Value,
    mesh: Option<&FemMeshPayload>,
    marker: u32,
) {
    // New publications already contain the bounded geometry summaries. Keep
    // legacy reconstruction off the request path for those meshes.
    let complete = quality.get("global").is_some_and(|global| {
        global.get("marker").and_then(Value::as_u64) == Some(u64::from(marker))
            && ["volume", "characteristic_size", "edge_length"]
                .iter()
                .all(|metric| {
                    global.get(*metric).is_some_and(|statistics| {
                        ["min", "max", "mean", "std"].iter().all(|field| {
                            statistics.get(*field).and_then(Value::as_f64)
                                .is_some_and(f64::is_finite)
                        }) && statistics.get("histogram").and_then(Value::as_array)
                            .is_some_and(|bins| !bins.is_empty())
                    })
                })
            && global.get("volume").and_then(|value| value.get("total"))
                .and_then(Value::as_f64).is_some_and(f64::is_finite)
    });
    let curved = mesh.is_some_and(|mesh| mesh.quadratic_geometry.is_some());
    if complete && (!curved || quality.pointer("/global/volume/definition")
        .and_then(Value::as_str) == Some(TET10_VOLUME_DEFINITION))
    {
        return;
    }
    let Some(size_statistics) = mesh.and_then(|mesh| mesh_scope_size_statistics(mesh, marker))
    else {
        return;
    };
    if !quality.is_object() {
        *quality = json!({});
    }
    let Some(root) = quality.as_object_mut() else {
        return;
    };
    if curved {
        // Replace entire legacy size summaries. Combining chord quantiles
        // with the curved total would silently mix two different measures.
        let refresh = |scope: &mut Value| {
            for key in ["volume", "characteristic_size", "edge_length", "geometry_source"] {
                scope[key] = size_statistics[key].clone();
            }
        };
        if let Some(global) = root.get_mut("global").filter(|s| s.is_object()) {
            refresh(global);
        }
        if let Some(scopes) = root.get_mut("scopes").and_then(Value::as_array_mut) {
            for scope in scopes.iter_mut().filter(|s| scope_marker(s) == Some(marker)) {
                refresh(scope);
            }
        }
    }
    match root.get_mut("global") {
        Some(Value::Object(global)) => {
            let Some(size_statistics) = size_statistics.as_object() else {
                return;
            };
            for (key, fallback) in size_statistics {
                match global.get_mut(key) {
                    Some(Value::Object(existing)) => {
                        let Some(fallback) = fallback.as_object() else {
                            continue;
                        };
                        for (field, value) in fallback {
                            let should_fill = match existing.get(field) {
                                Some(Value::Array(items)) => items.is_empty(),
                                Some(Value::Null) | None => true,
                                _ => false,
                            };
                            if should_fill {
                                existing.insert(field.clone(), value.clone());
                            }
                        }
                    }
                    Some(Value::Null) | None => {
                        global.insert(key.clone(), fallback.clone());
                    }
                    _ => {}
                }
            }
        }
        Some(Value::Null) | None => {
            root.insert("global".to_string(), size_statistics);
        }
        _ => {}
    }
}

fn mesh_scope_size_statistics(mesh: &FemMeshPayload, marker: u32) -> Option<Value> {
    mesh_size_statistics(mesh, Some(marker))
}

fn mesh_size_statistics(mesh: &FemMeshPayload, marker: Option<u32>) -> Option<Value> {
    if mesh.element_markers.len() != mesh.cell_count() {
        return None;
    }
    let mut volumes = Vec::new();
    let mut characteristic_sizes = Vec::new();
    let mut edge_lengths = Vec::new();

    for element_index in 0..mesh.cell_count() {
        if marker.is_some_and(|marker| mesh.element_markers[element_index] != marker) {
            continue;
        }
        let geometry = super::mesh_cell_geometry::cell_geometry(mesh, element_index)?;
        edge_lengths.extend_from_slice(&geometry.edges[..geometry.edge_count]);
        volumes.push(geometry.volume);
        characteristic_sizes.push((geometry.volume * 6.0 * 2.0_f64.sqrt()).cbrt());
    }

    if volumes.is_empty() && edge_lengths.is_empty() {
        return None;
    }

    let element_count = volumes.len();
    let mut volume_statistics = distribution_statistics(&volumes);
    volume_statistics["total"] = json!(volumes.iter().sum::<f64>());
    let curved = mesh.quadratic_geometry.is_some();
    volume_statistics["definition"] = if curved {
        json!(TET10_VOLUME_DEFINITION)
    } else {
        json!("absolute_canonical_tetrahedral_decomposition")
    };
    volume_statistics["unit"] = json!("m^3");
    let mut size_statistics = distribution_statistics(&characteristic_sizes);
    size_statistics["definition"] = json!("volume_equivalent_regular_tetrahedron");
    size_statistics["unit"] = json!("m");
    let mut edge_statistics = distribution_statistics(&edge_lengths);
    edge_statistics["definition"] = if curved {
        json!("corner_chords_per_cell")
    } else {
        json!("canonical_edges_per_cell")
    };
    edge_statistics["unit"] = json!("m");

    Some(json!({
        "scope_id": marker.map(|marker| format!("marker:{marker}")).unwrap_or_else(|| "mesh".into()),
        "kind": if marker == Some(0) { "airbox" } else { "domain" },
        "label": match marker { Some(0) => "Airbox".to_string(), Some(marker) => format!("Domain {marker}"), None => "Mesh".into() },
        "role": if marker == Some(0) { "air" } else { "domain" },
        "marker": marker,
        "element_count": element_count,
        "geometry_source": if curved { TET10_VOLUME_DEFINITION } else { "canonical_cell_decomposition" },
        "characteristic_size": size_statistics,
        "edge_length": edge_statistics,
        "volume": volume_statistics,
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MeshHistogramMetric {
    AspectRatio,
    CharacteristicSize,
    EdgeLength,
    Gamma,
    Sicn,
    Skewness,
    Volume,
}

impl MeshHistogramMetric {
    fn from_path_segment(value: &str) -> Result<Self, ApiError> {
        match value {
            "aspect_ratio" => Ok(Self::AspectRatio),
            "characteristic_size" | "tetra_size" => Ok(Self::CharacteristicSize),
            "edge_length" => Ok(Self::EdgeLength),
            "gamma" => Ok(Self::Gamma),
            "sicn" => Ok(Self::Sicn),
            "skewness" => Ok(Self::Skewness),
            "volume" => Ok(Self::Volume),
            other => Err(ApiError::bad_request(format!(
                "unsupported mesh histogram metric: {other}"
            ))),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::AspectRatio => "aspect_ratio",
            Self::CharacteristicSize => "characteristic_size",
            Self::EdgeLength => "edge_length",
            Self::Gamma => "gamma",
            Self::Sicn => "sicn",
            Self::Skewness => "skewness",
            Self::Volume => "volume",
        }
    }

    fn quality_metric(self) -> Option<CrossSectionQualityMetric> {
        match self {
            Self::Gamma => Some(CrossSectionQualityMetric::Gamma),
            Self::Sicn => Some(CrossSectionQualityMetric::Sicn),
            Self::AspectRatio
            | Self::CharacteristicSize
            | Self::EdgeLength
            | Self::Skewness
            | Self::Volume => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct MeshHistogramSample {
    element_index: u32,
    value: f64,
}

fn matches_shared_domain_mesh_id(mesh: &FemMeshPayload, mesh_id: &str) -> bool {
    matches!(mesh_id, "shared-domain" | "shared_domain" | "study_domain")
        || mesh.mesh_id == mesh_id
        || mesh.mesh_name == mesh_id
}

fn mesh_histogram_bin_elements(
    mesh: &FemMeshPayload,
    part_id: &str,
    metric: MeshHistogramMetric,
    bin_index: u32,
    quality_values: &[f64],
) -> Result<MeshHistogramBinElementsResource, ApiError> {
    let part = mesh
        .mesh_parts
        .iter()
        .find(|part| part.id == part_id)
        .ok_or_else(|| ApiError::not_found(format!("mesh part not found: {part_id}")))?;
    let element_indices = part_source_element_indices(mesh, part)?;
    let samples = mesh_histogram_samples(mesh, &element_indices, metric, quality_values)?;
    let values = samples
        .iter()
        .map(|sample| sample.value)
        .collect::<Vec<_>>();
    let edges = size_histogram_edges(&values, 30);
    let bin_index_usize = bin_index as usize;
    if edges.len() < 2 || bin_index_usize + 1 >= edges.len() {
        return Err(ApiError::bad_request(format!(
            "histogram bin {bin_index} is out of range for metric {}",
            metric.as_str()
        )));
    }

    let mut selected_elements = BTreeSet::new();
    for sample in samples {
        if value_in_histogram_bin(sample.value, &edges, bin_index_usize) {
            selected_elements.insert(sample.element_index);
        }
    }
    let mut selected_nodes = BTreeSet::new();
    for element_index in &selected_elements {
        let element = mesh
            .cells
            .item_nodes(*element_index as usize)
            .ok_or_else(|| {
                ApiError::internal(format!(
                    "mesh element index {element_index} is out of range"
                ))
            })?;
        selected_nodes.extend(element.iter().copied());
    }

    Ok(MeshHistogramBinElementsResource {
        mesh_id: mesh.mesh_id.clone(),
        part_id: part.id.clone(),
        metric: metric.as_str().to_string(),
        bin_index,
        element_indices: selected_elements.into_iter().collect(),
        node_indices: selected_nodes.into_iter().collect(),
    })
}

fn part_source_element_indices(
    mesh: &FemMeshPayload,
    part: &FemMeshPartPayload,
) -> Result<Vec<usize>, ApiError> {
    let start = part.element_start as usize;
    let end = start.saturating_add(part.element_count as usize);
    if end > mesh.cell_count() {
        return Err(ApiError::internal(format!(
            "mesh part {} references elements outside the solver mesh",
            part.id
        )));
    }
    Ok((start..end).collect())
}

fn mesh_histogram_samples(
    mesh: &FemMeshPayload,
    element_indices: &[usize],
    metric: MeshHistogramMetric,
    quality_values: &[f64],
) -> Result<Vec<MeshHistogramSample>, ApiError> {
    validate_quadratic_topology(mesh, "mesh histogram")?;
    let cell_count = mesh.cell_count();
    let mut samples = Vec::new();
    for element_index in element_indices {
        if *element_index >= cell_count {
            return Err(ApiError::internal(format!(
                "mesh element index {element_index} is out of range"
            )));
        }
        match metric {
            MeshHistogramMetric::CharacteristicSize | MeshHistogramMetric::Volume => {
                let geometry = super::mesh_cell_geometry::cell_geometry(mesh, *element_index)
                    .ok_or_else(|| ApiError::conflict(format!(
                        "Cannot determine mesh volume for element {element_index}"
                    )))?;
                let volume = geometry.volume;
                if volume > 0.0 && volume.is_finite() {
                    let value = if metric == MeshHistogramMetric::CharacteristicSize {
                        (volume * 6.0 * 2.0_f64.sqrt()).cbrt()
                    } else {
                        volume
                    };
                    samples.push(MeshHistogramSample {
                        element_index: *element_index as u32,
                        value,
                    });
                }
            }
            MeshHistogramMetric::EdgeLength => {
                let Some(cell) = super::mesh_cell_geometry::cell_geometry(mesh, *element_index)
                else {
                    continue;
                };
                samples.extend(cell.edges[..cell.edge_count].iter().filter_map(|&value| {
                    value.is_finite().then_some(MeshHistogramSample {
                        element_index: *element_index as u32,
                        value,
                    })
                }));
            }
            MeshHistogramMetric::Skewness => {
                let Some(cell) = super::mesh_cell_geometry::cell_geometry(mesh, *element_index)
                else {
                    continue;
                };
                if let Some(value) = cell.skewness() {
                    samples.push(MeshHistogramSample {
                        element_index: *element_index as u32,
                        value,
                    });
                }
            }
            MeshHistogramMetric::AspectRatio => {
                let Some(cell) = super::mesh_cell_geometry::cell_geometry(mesh, *element_index)
                else {
                    continue;
                };
                if let Some(value) = cell.aspect_ratio() {
                    samples.push(MeshHistogramSample {
                        element_index: *element_index as u32,
                        value,
                    });
                }
            }
            MeshHistogramMetric::Gamma | MeshHistogramMetric::Sicn => {
                let value = quality_values.get(*element_index).ok_or_else(|| {
                    ApiError::internal(format!(
                        "quality payload is missing value for mesh element {element_index}"
                    ))
                })?;
                if value.is_finite() {
                    samples.push(MeshHistogramSample {
                        element_index: *element_index as u32,
                        value: *value,
                    });
                }
            }
        }
    }
    if samples.is_empty() {
        return Err(ApiError::bad_request(format!(
            "mesh part has no finite {} histogram values",
            metric.as_str()
        )));
    }
    Ok(samples)
}

fn value_in_histogram_bin(value: f64, edges: &[f64], bin_index: usize) -> bool {
    let Some(lo) = edges.get(bin_index).copied() else {
        return false;
    };
    let Some(hi) = edges.get(bin_index + 1).copied() else {
        return false;
    };
    if bin_index + 2 == edges.len() {
        value >= lo && value <= hi
    } else {
        value >= lo && value < hi
    }
}

fn element_nodes(mesh: &FemMeshPayload, element: &[u32; 4]) -> Option<[[f64; 3]; 4]> {
    Some([
        *mesh.nodes.get(element[0] as usize)?,
        *mesh.nodes.get(element[1] as usize)?,
        *mesh.nodes.get(element[2] as usize)?,
        *mesh.nodes.get(element[3] as usize)?,
    ])
}

fn tet_edge_lengths(tet: [[f64; 3]; 4]) -> [f64; 6] {
    [
        distance(tet[0], tet[1]),
        distance(tet[0], tet[2]),
        distance(tet[0], tet[3]),
        distance(tet[1], tet[2]),
        distance(tet[1], tet[3]),
        distance(tet[2], tet[3]),
    ]
}

pub(super) fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

pub(super) fn tet_volume(tet: [[f64; 3]; 4]) -> f64 {
    let a = sub(tet[1], tet[0]);
    let b = sub(tet[2], tet[0]);
    let c = sub(tet[3], tet[0]);
    dot(a, cross(b, c)) / 6.0
}

pub(super) fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(super) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(super) fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn distribution_statistics(values: &[f64]) -> Value {
    let finite_values = values
        .iter()
        .copied()
        .filter(|value| value.is_finite())
        .collect::<Vec<_>>();
    if finite_values.is_empty() {
        return Value::Null;
    }
    let min = finite_values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = finite_values
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    let mean = finite_values.iter().sum::<f64>() / finite_values.len() as f64;
    let variance = finite_values
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / finite_values.len() as f64;
    json!({
        "min": min,
        "max": max,
        "mean": mean,
        "std": variance.sqrt(),
        "ratio": if min > 0.0 { Value::from(max / min) } else { Value::Null },
        "histogram": size_histogram_bins(&finite_values, 30),
    })
}

fn size_histogram_bins(values: &[f64], bin_count: usize) -> Vec<Value> {
    let edges = size_histogram_edges(values, bin_count);
    if edges.len() < 2 {
        return Vec::new();
    }
    if (edges[edges.len() - 1] - edges[0]).abs()
        <= f64::EPSILON * edges[edges.len() - 1].abs().max(edges[0].abs())
    {
        return vec![
            json!({ "lo": edges[0], "hi": edges[edges.len() - 1], "count": values.len() }),
        ];
    }

    let bins = edges.len() - 1;
    let mut counts = vec![0usize; bins];
    for value in values {
        let bin_index = edges[1..].partition_point(|edge| *edge <= *value).min(bins - 1);
        counts[bin_index] += 1;
    }

    counts
        .into_iter()
        .enumerate()
        .map(|(index, count)| {
            json!({
                "lo": edges[index],
                "hi": edges[index + 1],
                "count": count,
            })
        })
        .collect()
}

fn size_histogram_edges(values: &[f64], bin_count: usize) -> Vec<f64> {
    if values.is_empty() {
        return Vec::new();
    }
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !min.is_finite() || !max.is_finite() {
        return Vec::new();
    }
    if (max - min).abs() <= f64::EPSILON * max.abs().max(min.abs()) {
        return vec![min, max];
    }

    let bins = bin_count.max(1);
    if min > 0.0 {
        let ratio = (max / min).powf(1.0 / bins as f64);
        (0..=bins)
            .map(|index| {
                if index == bins {
                    max
                } else {
                    min * ratio.powf(index as f64)
                }
            })
            .collect()
    } else {
        let width = (max - min) / bins as f64;
        (0..=bins)
            .map(|index| {
                if index == bins {
                    max
                } else {
                    min + width * index as f64
                }
            })
            .collect()
    }
}

fn merge_quality_field(target: &mut Value, key: &str, value: Value) {
    if let Value::Object(fields) = target {
        fields.insert(key.to_string(), value);
    }
}

fn object_marker_from_mesh(mesh: Option<&FemMeshPayload>, object_id: &str) -> Option<u32> {
    let mesh = mesh?;
    let segment = mesh
        .object_segments
        .iter()
        .find(|segment| segment.object_id == object_id)?;
    let start = segment.element_start as usize;
    let end = start.saturating_add(segment.element_count as usize);
    let markers = mesh
        .element_markers
        .get(start..end)?
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    if markers.len() == 1 {
        markers.first().copied()
    } else {
        None
    }
}

fn effective_airbox_target(mesh_workspace: &Value, mesh: Option<&FemMeshPayload>) -> Option<Value> {
    [
        &["effective_airbox_target"][..],
        &["last_build_summary", "effective_airbox_target"],
        &[
            "last_build_summary",
            "shared_domain_build_report",
            "effective_airbox_target",
        ],
        &["shared_domain_build_report", "effective_airbox_target"],
    ]
    .iter()
    .find_map(|path| {
        workspace_value_at(mesh_workspace, path)
            .filter(|value| value.is_object())
            .cloned()
    })
    .or_else(|| {
        mesh?.build_report
            .as_ref()?
            .effective_airbox_target
            .as_ref()
            .and_then(|target| serde_json::to_value(target).ok())
    })
}

fn universe_quality(mesh_workspace: &Value, mesh: Option<&FemMeshPayload>) -> Value {
    let per_domain_quality = mesh
        .and_then(|mesh| mesh.per_domain_quality.get(&0))
        .and_then(|quality| serde_json::to_value(quality).ok());
    let mut quality = scoped_mesh_statistics(mesh_workspace, mesh, Some(0), Some("airbox"))
        .or_else(|| {
            per_domain_quality
                .as_ref()
                .and_then(|quality| legacy_domain_quality_statistics(0, "Airbox", quality))
        })
        .unwrap_or_else(|| json!({}));
    merge_mesh_scope_size_statistics(&mut quality, mesh, 0);
    merge_quality_field(&mut quality, "marker", json!(0));
    merge_quality_field(
        &mut quality,
        "effective_airbox_target",
        effective_airbox_target(mesh_workspace, mesh).unwrap_or(Value::Null),
    );
    merge_quality_field(
        &mut quality,
        "mesh_quality_summary",
        mesh_workspace
            .get("mesh_quality_summary")
            .cloned()
            .unwrap_or(Value::Null),
    );
    merge_quality_field(
        &mut quality,
        "per_domain_quality",
        per_domain_quality.unwrap_or(Value::Null),
    );
    if mesh.is_some_and(|mesh| !super::airbox_evidence::airbox_gamma_supported(mesh)) {
        // Historical Gmsh publications can contain numeric gamma placeholders
        // for unsupported cell families. Do not expose them as measurements.
        let unavailable = json!({
            "status": "unavailable",
            "reason": "Gmsh gamma is undefined for pyramid and hexahedron cells."
        });
        if let Some(global) = quality.get_mut("global").and_then(Value::as_object_mut) {
            global.insert("gamma".to_string(), unavailable.clone());
        }
        if let Some(scopes) = quality.get_mut("scopes").and_then(Value::as_array_mut) {
            for scope in scopes {
                if let Some(scope) = scope.as_object_mut() {
                    scope.insert("gamma".to_string(), unavailable.clone());
                }
            }
        }
        if let Some(legacy) = quality
            .get_mut("per_domain_quality")
            .and_then(Value::as_object_mut)
        {
            for key in ["gamma_min", "gamma_mean", "gamma_histogram"] {
                legacy.insert(key.to_string(), Value::Null);
            }
        }
    }
    let gates = super::airbox_evidence::airbox_quality_gates(&quality, mesh);
    merge_quality_field(&mut quality, "airbox_quality_gates", gates);
    quality
}

fn object_quality(
    snapshot: &SessionStateResponse,
    mesh_workspace: &Value,
    object_id: &str,
) -> Result<Option<Value>, ApiError> {
    if let Some(source) = field_only_source_payload(snapshot, object_id)? {
        let mut global = mesh_size_statistics(&source, None).unwrap_or_else(|| json!({}));
        // Shape-quality summaries belong to individual electrical markers.
        // Percentiles cannot be combined without the per-cell measurements.
        global["scope_id"] = json!(format!("object:{object_id}"));
        global["kind"] = json!("object");
        global["role"] = json!("conductor");
        global["label"] = json!(object_id);
        return Ok(Some(json!({
            "quality_source": "pinned_current_source", "global": global,
            "markers": source.element_markers.iter().copied().collect::<BTreeSet<_>>(),
            "per_domain_quality": if source.per_domain_quality.len() == 1 {
                source.per_domain_quality.values().next().and_then(|quality| serde_json::to_value(quality).ok())
            } else { None },
            "per_marker_quality": source.per_domain_quality,
        })));
    }
    let effective_target = mesh_workspace
        .get("effective_per_object_targets")
        .and_then(|targets| targets.get(object_id))
        .cloned();
    let marker = effective_target
        .as_ref()
        .and_then(|target| target.get("marker"))
        .and_then(Value::as_u64)
        .and_then(|marker| u32::try_from(marker).ok())
        .or_else(|| object_marker_from_mesh(snapshot.fem_mesh.as_deref(), object_id));
    let per_domain_quality = marker
        .and_then(|marker| {
            snapshot
                .fem_mesh
                .as_ref()?
                .per_domain_quality
                .get(&marker)
                .cloned()
        })
        .and_then(|quality| serde_json::to_value(quality).ok());
    let mut quality = marker
        .and_then(|marker| {
            scoped_mesh_statistics(mesh_workspace, snapshot.fem_mesh.as_deref(), Some(marker), None)
        })
        .or_else(|| {
            marker.and_then(|marker| {
                per_domain_quality.as_ref().and_then(|quality| {
                    legacy_domain_quality_statistics(marker, &format!("Domain {marker}"), quality)
                })
            })
        })
        .unwrap_or_else(|| json!({}));
    if let Some(marker) = marker {
        merge_mesh_scope_size_statistics(&mut quality, snapshot.fem_mesh.as_deref(), marker);
    }
    merge_quality_field(
        &mut quality,
        "marker",
        marker.map(Value::from).unwrap_or(Value::Null),
    );
    merge_quality_field(
        &mut quality,
        "effective_target",
        effective_target.unwrap_or(Value::Null),
    );
    merge_quality_field(
        &mut quality,
        "per_domain_quality",
        per_domain_quality.unwrap_or(Value::Null),
    );
    Ok(Some(quality))
}

fn region_quality(
    snapshot: &SessionStateResponse,
    mesh_workspace: &Value,
    membership: &MeshRegionMembershipResource,
) -> Result<Option<Value>, ApiError> {
    let Some(mesh) = snapshot.fem_mesh.as_ref() else {
        return Ok(None);
    };
    let element_indices = normalize_membership_element_indices(mesh, &membership.element_indices);
    let Some(mut global) = mesh_region_size_statistics(mesh, membership, &element_indices) else {
        return Ok(Some(json!({
            "quality_source": "region_membership",
            "membership_source": membership.source.clone(),
            "realization_method": membership.realization_method.clone(),
            "global": {
                "scope_id": format!("region:{}", membership.region_id),
                "kind": "region",
                "label": membership.region_id.clone(),
                "role": "region",
                "element_count": 0,
                "warnings": membership.realization_warnings.clone(),
            }
        })));
    };

    let expected_topology_fingerprint = Some(mesh.topology_fingerprint().to_owned());
    if let Some(artifact) =
        read_mesh_quality_data_artifact(mesh_workspace, expected_topology_fingerprint.as_deref())?
    {
        if let Some(values) =
            per_element_quality_metric_from_fmmq(&artifact.bytes, CrossSectionQualityMetric::Sicn)?
        {
            merge_region_quality_metric(&mut global, "sicn", &element_indices, &values, 0.1)?;
        }
        if let Some(values) =
            per_element_quality_metric_from_fmmq(&artifact.bytes, CrossSectionQualityMetric::Gamma)?
        {
            merge_region_quality_metric(&mut global, "gamma", &element_indices, &values, 0.08)?;
        }
    }

    Ok(Some(json!({
        "quality_source": "region_membership",
        "membership_source": membership.source.clone(),
        "realization_method": membership.realization_method.clone(),
        "global": global,
    })))
}

fn normalize_membership_element_indices(
    mesh: &FemMeshPayload,
    element_indices: &[u32],
) -> Vec<usize> {
    let mut indices = BTreeSet::new();
    for element_index in element_indices {
        let index = *element_index as usize;
        if index < mesh.cell_count() {
            indices.insert(index);
        }
    }
    indices.into_iter().collect()
}

fn mesh_region_size_statistics(
    mesh: &FemMeshPayload,
    membership: &MeshRegionMembershipResource,
    element_indices: &[usize],
) -> Option<Value> {
    let mut volumes = Vec::new();
    let mut characteristic_sizes = Vec::new();
    let mut edge_lengths = Vec::new();
    let mut skewness_samples = Vec::new();
    let mut aspect_ratio_samples = Vec::new();

    for element_index in element_indices {
        let Some(cell) = super::mesh_cell_geometry::cell_geometry(mesh, *element_index) else {
            continue;
        };
        edge_lengths.extend(cell.edges[..cell.edge_count].iter().copied());
        if cell.volume > 0.0 && cell.volume.is_finite() {
            volumes.push(cell.volume);
            characteristic_sizes.push((cell.volume * 6.0 * 2.0_f64.sqrt()).cbrt());
        }
        if let Some(skewness) = cell.skewness() {
            skewness_samples.push(skewness);
        }
        if let Some(aspect_ratio) = cell.aspect_ratio() {
            aspect_ratio_samples.push(aspect_ratio);
        }
    }

    if volumes.is_empty() && edge_lengths.is_empty() {
        return None;
    }

    let mut result = json!({
        "scope_id": format!("region:{}", membership.region_id),
        "kind": "region",
        "label": membership.region_id.clone(),
        "role": "region",
        "element_count": element_indices.len(),
        "membership_source": membership.source.clone(),
        "mesh_part_ids": membership.mesh_part_ids.clone(),
        "warnings": membership.realization_warnings.clone(),
        "characteristic_size": distribution_statistics(&characteristic_sizes),
        "edge_length": distribution_statistics(&edge_lengths),
        "volume": distribution_statistics(&volumes),
    });
    if mesh.quadratic_geometry.is_some() {
        result["volume"]["total"] = json!(volumes.iter().sum::<f64>());
        result["volume"]["definition"] = json!(TET10_VOLUME_DEFINITION);
        result["volume"]["unit"] = json!("m^3");
        result["edge_length"]["definition"] = json!("corner_chords_per_cell");
        result["characteristic_size"]["definition"] = json!("volume_equivalent_regular_tetrahedron");
    }
    if !skewness_samples.is_empty() {
        let threshold = 0.25_f64;
        let below = skewness_samples.iter().filter(|v| **v < threshold).count();
        let p05 = percentile_f64(skewness_samples.clone(), 0.05);
        let mut metric = distribution_statistics(&skewness_samples);
        if let Some(obj) = metric.as_object_mut() {
            obj.insert("threshold".to_string(), json!(threshold));
            obj.insert("p05".to_string(), json!(p05));
            obj.insert("below_threshold_count".to_string(), json!(below));
            obj.insert(
                "below_threshold_fraction".to_string(),
                json!(below as f64 / skewness_samples.len() as f64),
            );
        }
        result["skewness"] = metric;
    }
    if !aspect_ratio_samples.is_empty() {
        let threshold = 10.0_f64;
        let above = aspect_ratio_samples
            .iter()
            .filter(|v| **v > threshold)
            .count();
        let p95 = percentile_f64(aspect_ratio_samples.clone(), 0.95);
        let mut metric = distribution_statistics(&aspect_ratio_samples);
        if let Some(obj) = metric.as_object_mut() {
            obj.insert("threshold".to_string(), json!(threshold));
            obj.insert("p95".to_string(), json!(p95));
            obj.insert("above_threshold_count".to_string(), json!(above));
            obj.insert(
                "above_threshold_fraction".to_string(),
                json!(above as f64 / aspect_ratio_samples.len() as f64),
            );
        }
        result["aspect_ratio"] = metric;
    }
    Some(result)
}

fn merge_region_quality_metric(
    global: &mut Value,
    key: &str,
    element_indices: &[usize],
    values: &[f64],
    threshold: f64,
) -> Result<(), ApiError> {
    let mut samples = Vec::new();
    for element_index in element_indices {
        let value = values.get(*element_index).ok_or_else(|| {
            ApiError::internal(format!(
                "quality payload is missing value for mesh element {element_index}"
            ))
        })?;
        if value.is_finite() {
            samples.push(*value);
        }
    }
    if samples.is_empty() {
        return Ok(());
    }

    let below_threshold_count = samples.iter().filter(|value| **value < threshold).count();
    let p05 = percentile_f64(samples.clone(), 0.05);
    let mut metric = distribution_statistics(&samples);
    if let Some(metric) = metric.as_object_mut() {
        metric.insert("threshold".to_string(), json!(threshold));
        metric.insert("p05".to_string(), json!(p05));
        metric.insert(
            "below_threshold_count".to_string(),
            json!(below_threshold_count),
        );
        metric.insert(
            "below_threshold_fraction".to_string(),
            json!(below_threshold_count as f64 / samples.len() as f64),
        );
    }
    if let Some(global) = global.as_object_mut() {
        global.insert(key.to_string(), metric);
    }
    Ok(())
}

fn percentile_f64(mut values: Vec<f64>, quantile: f64) -> f64 {
    values.sort_by(|left, right| left.total_cmp(right));
    let index = ((values.len().saturating_sub(1)) as f64 * quantile)
        .round()
        .clamp(0.0, values.len().saturating_sub(1) as f64) as usize;
    values[index]
}

#[derive(Debug, Clone, Copy, Default)]
struct MeshBuildProvenance {
    source_scene_revision: Option<u64>,
    geometry_realization_revision: Option<u64>,
}

// Only a recorded build revision can authorize copying numerical settings
// into a manual policy. Object coverage alone says nothing about airbox edits.
fn recorded_mesh_source_revision(workspace: &Value) -> Option<u64> {
    first_workspace_u64(
        workspace,
        &[
            &["last_build_summary", "source_scene_revision"],
            &["last_build_summary", "geometry_realization", "source_scene_revision"],
            &["source_scene_revision"],
        ],
    )
}

fn mesh_build_provenance(snapshot: &SessionStateResponse) -> MeshBuildProvenance {
    // Field-only preparation owns a source mesh; independent sampling objects
    // intentionally do not belong to that mesh. Invalid prepared ownership must
    // not fall back to the all-visible-objects heuristic.
    if [snapshot.mesh_workspace.as_ref(), snapshot.metadata.as_ref()].into_iter().flatten().any(|document|
        document.pointer("/execution_plan/backend_plan/kind").and_then(Value::as_str)
            == Some("antenna_retained_current_field_inspection")) {
        // Retained H sampling is not a newly prepared current-source mesh.
        // Its dedicated accepted preparation binding must supply provenance.
        return MeshBuildProvenance::default();
    }
    let field_only_publication = [snapshot.mesh_workspace.as_ref(), snapshot.metadata.as_ref()]
        .into_iter().flatten().any(|document|
            document.pointer("/execution_plan/backend_plan/kind").and_then(Value::as_str)
                == Some("antenna_field_only"));
    if field_only_publication {
        return field_only_source_mesh_for_inspection(snapshot).map(|_| MeshBuildProvenance {
            source_scene_revision: snapshot.scene_document.as_ref().map(|scene| scene.revision),
            geometry_realization_revision: None,
        }).unwrap_or_default();
    }
    let workspace = snapshot.mesh_workspace.as_deref();
    let provenance = MeshBuildProvenance {
        source_scene_revision: workspace.and_then(recorded_mesh_source_revision),
        geometry_realization_revision: workspace
            .and_then(|value| value.pointer("/last_build_summary/geometry_realization/realization_revision"))
            .and_then(Value::as_u64),
    };

    if provenance.source_scene_revision.is_some() {
        return provenance;
    }

    clean_scene_mesh_provenance(snapshot).unwrap_or(provenance)
}

pub(crate) fn mesh_source_scene_revision(snapshot: &SessionStateResponse) -> Option<u64> {
    mesh_build_provenance(snapshot).source_scene_revision
}

fn bound_mesh_is_current(
    snapshot: &SessionStateResponse,
    scene: &fullmag_authoring::SceneDocument,
) -> Option<bool> {
    crate::live_geometry_mesh_build::bound_geometry_mesh_is_current(snapshot, scene)
        .or_else(|| crate::live_authored_damping::desktop::published_mesh_is_current(snapshot, scene))
        .or_else(|| {
            let workspace = snapshot.mesh_workspace.as_ref()?;
            if workspace["schema_version"].as_str()
                != Some(crate::live_scene_preparation::LIVE_SCENE_PREPARATION_READ_MODEL_SCHEMA)
            {
                return None;
            }
            let recorded_sha = workspace
                .get("authored_mesh_input_sha256")
                .and_then(Value::as_str)?;
            let expected_sha = fullmag_session::canonical_json_sha256(
                &crate::scene_mesh_signature(scene),
            );
            Some(
                snapshot.fem_mesh.is_some()
                    && workspace["status"].as_str() == Some("completed")
                    && workspace["active_build"].is_null()
                    && workspace["last_build_error"].is_null()
                    && recorded_sha == expected_sha,
            )
        })
}

/// Currentness is an independent fact. A qualified mesh can retain its original
/// build provenance after a compatible edit.
pub(crate) fn shared_domain_mesh_is_current(
    snapshot: &SessionStateResponse,
    scene: &fullmag_authoring::SceneDocument,
) -> bool {
    snapshot.fem_mesh.is_some()
        && bound_mesh_is_current(snapshot, scene)
            .unwrap_or_else(|| mesh_source_scene_revision(snapshot) == Some(scene.revision))
}


pub(crate) fn prepared_field_only_source_mesh(snapshot: &SessionStateResponse) -> Option<&Value> {
    let preparation = snapshot.simulation_preparation.as_ref()?;
    let workspace = snapshot.mesh_workspace.as_ref()?;
    if preparation.preparation_id.is_empty() || preparation.status != "ready"
        || workspace["preparation_id"].as_str() != Some(preparation.preparation_id.as_str())
    { return None; }
    field_only_source_mesh_binding(snapshot)
}

// Persistent geometry identity alone never grants live execution readiness.
pub(crate) fn field_only_source_mesh_binding(snapshot: &SessionStateResponse) -> Option<&Value> {
    let scene = snapshot.scene_document.as_ref()?;
    let workspace = snapshot.mesh_workspace.as_ref()?;
    let mesh = snapshot.fem_mesh.as_ref()?;
    let plan = workspace.pointer("/execution_plan/backend_plan")?;
    let metadata_plan = snapshot.metadata.as_ref()?.pointer("/execution_plan/backend_plan")?;
    if scene.study.requested_backend != "fem"
        || workspace["schema_version"].as_str()
            != Some(crate::live_scene_preparation::LIVE_SCENE_PREPARATION_READ_MODEL_SCHEMA)
        || workspace["status"].as_str() != Some("completed")
        || workspace["source_scene_revision"].as_u64() != Some(scene.revision)
        || workspace["preparation_id"].as_str().is_none_or(str::is_empty)
        || workspace.get("accepted_run_id")
            .is_some_and(|run| run.as_str() != Some(snapshot.session.run_id.as_str()))
        || plan["kind"].as_str() != Some("antenna_field_only")
        || plan["schema_version"].as_str() != Some("antenna_field_only_plan.v1")
        || mesh.nodes.is_empty() || mesh.cells.is_empty()
    {
        return None;
    }
    // Both projections were published atomically by the canonical preparation owner.
    // Compare only its small identity, never deserialize or clone the numerical plan.
    for key in ["kind", "schema_version", "stage_id", "port_mode_id", "source_object_id"] {
        let value = plan.get(key)?.as_str()?;
        if value.is_empty() || metadata_plan.get(key)?.as_str()? != value { return None; }
    }
    let generation = mesh.generation_id.as_deref()?;
    if generation.is_empty() || mesh.mesh_id != format!("{}:{generation}", mesh.mesh_name) {
        return None;
    }
    if plan.pointer("/field_sampling/domain") != metadata_plan.pointer("/field_sampling/domain")
        || plan.pointer("/field_sampling/carrier_kind") != metadata_plan.pointer("/field_sampling/carrier_kind")
    { return None; }
    let global = plan.pointer("/field_sampling/domain/kind").and_then(Value::as_str) == Some("global");
    if global {
        let binding = snapshot.metadata.as_ref()?.get("antenna_domain_publication")?;
        if binding["mesh_generation_id"].as_str() != Some(generation)
            || binding["mesh_name"].as_str() != Some(mesh.mesh_name.as_str())
            || binding.get("sampling_topology_digest") != plan.pointer("/field_sampling/topology_digest")
            || plan.pointer("/field_sampling/topology_digest") != metadata_plan.pointer("/field_sampling/topology_digest")
        { return None; }
    } else if plan.pointer("/source_mesh/mesh_name").and_then(Value::as_str) != Some(mesh.mesh_name.as_str()) {
        return None;
    }
    let source_id = plan["source_object_id"].as_str()?;
    let source = scene.objects.iter().find(|object| object.id == source_id)?;
    if source.tags.iter().any(|tag| tag == "mesh:dirty")
        || !(plan.get("source_object_segments").and_then(Value::as_array).is_some_and(|segments|
                segments.iter().any(|segment| segment["object_id"].as_str() == Some(source_id)))
            || plan.get("source_mesh_parts").and_then(Value::as_array).is_some_and(|parts|
                parts.iter().any(|part| part["object_id"].as_str() == Some(source_id))))
    {
        return None;
    }
    Some(plan)
}

fn field_only_source_mesh_for_inspection(snapshot: &SessionStateResponse) -> Option<&Value> {
    prepared_field_only_source_mesh(snapshot).or_else(|| {
        snapshot.imported_antenna_mesh_proof.as_ref()
            .filter(|proof| proof.valid_for(snapshot))?;
        field_only_source_mesh_binding(snapshot)
    })
}

fn clean_scene_mesh_provenance(snapshot: &SessionStateResponse) -> Option<MeshBuildProvenance> {
    let scene = snapshot.scene_document.as_ref()?;
    let mesh = snapshot.fem_mesh.as_ref()?;
    if scene
        .objects
        .iter()
        .any(|object| object.tags.iter().any(|tag| tag == "mesh:dirty"))
    {
        return None;
    }

    let scene_object_ids = scene
        .objects
        .iter()
        .filter(|object| object.visible)
        .map(|object| object.id.clone())
        .collect::<BTreeSet<_>>();
    if scene_object_ids.is_empty() {
        return None;
    }

    let mesh_object_ids = mesh
        .object_segments
        .iter()
        .map(|segment| segment.object_id.clone())
        .chain(
            mesh.mesh_parts
                .iter()
                .filter_map(|part| part.object_id.clone()),
        )
        .collect::<BTreeSet<_>>();
    if !scene_object_ids.is_subset(&mesh_object_ids) {
        return None;
    }

    Some(MeshBuildProvenance {
        source_scene_revision: Some(scene.revision),
        geometry_realization_revision: Some(scene.revision),
    })
}

fn periodic_marker_pairs(
    mesh: &FemMeshPayload,
    certificate: Option<&fullmag_ir::PeriodicMeshCertificateV6IR>,
) -> Vec<MeshPeriodicPairResource> {
    let boundary_nodes_by_marker = boundary_nodes_by_marker(mesh);
    let node_pairs_by_id = mesh.periodic_node_pairs.iter().fold(
        HashMap::<String, Vec<&fullmag_ir::MeshPeriodicNodePairIR>>::new(),
        |mut acc, pair| {
            acc.entry(pair.pair_id.clone()).or_default().push(pair);
            acc
        },
    );

    mesh.periodic_boundary_pairs
        .iter()
        .map(|boundary_pair| {
            let source_nodes = boundary_nodes_by_marker
                .get(&boundary_pair.marker_a)
                .cloned()
                .unwrap_or_default();
            let destination_nodes = boundary_nodes_by_marker
                .get(&boundary_pair.marker_b)
                .cloned()
                .unwrap_or_default();
            // The magnet and air can share an axis ID. Use the same marker
            // membership as the v6 certificate, including shared edge nodes.
            let node_pairs = node_pairs_by_id
                .get(&boundary_pair.pair_id)
                .into_iter()
                .flatten()
                .copied()
                .filter(|pair| {
                    source_nodes.contains(&pair.node_a) && destination_nodes.contains(&pair.node_b)
                })
                .collect::<Vec<_>>();
            let paired_source_nodes = node_pairs
                .iter()
                .map(|pair| pair.node_a)
                .collect::<BTreeSet<_>>();
            let paired_destination_nodes = node_pairs
                .iter()
                .map(|pair| pair.node_b)
                .collect::<BTreeSet<_>>();
            let diagnostics = periodic_pair_residuals(mesh, boundary_pair, &node_pairs);
            let domain_node_pair_counts = periodic_domain_node_pair_counts(mesh, &node_pairs);
            let boundary_face_pairs = periodic_boundary_face_pairs(certificate, boundary_pair);
            let paired_source_faces = boundary_face_pairs
                .iter()
                .map(|pair| pair.face_a)
                .collect::<BTreeSet<_>>();
            let paired_destination_faces = boundary_face_pairs
                .iter()
                .map(|pair| pair.face_b)
                .collect::<BTreeSet<_>>();
            let source_face_count =
                boundary_face_indices_by_marker(mesh, boundary_pair.marker_a).len();
            let destination_face_count =
                boundary_face_indices_by_marker(mesh, boundary_pair.marker_b).len();
            let unpaired_source_node_count =
                source_nodes.difference(&paired_source_nodes).count() as u32;
            let unpaired_destination_node_count = destination_nodes
                .difference(&paired_destination_nodes)
                .count() as u32;
            let mixed_domain_pair = domain_node_pair_counts.magnetic
                + domain_node_pair_counts.airbox
                < node_pairs.len() as u32;
            let mixed_domain_node_pair_count = (node_pairs.len() as u32)
                .saturating_sub(domain_node_pair_counts.magnetic + domain_node_pair_counts.airbox);
            let status = if mixed_domain_pair {
                "mixed_domain_pair".to_string()
            } else if diagnostics.status == "valid"
                && (unpaired_source_node_count > 0 || unpaired_destination_node_count > 0)
            {
                "unpaired_boundary_nodes".to_string()
            } else if diagnostics.status == "valid"
                && (source_face_count > paired_source_faces.len()
                    || destination_face_count > paired_destination_faces.len())
            {
                "unpaired_boundary_faces".to_string()
            } else {
                diagnostics.status
            };

            MeshPeriodicPairResource {
                pair_id: boundary_pair.pair_id.clone(),
                source_marker: boundary_pair.source_marker.clone(),
                destination_marker: boundary_pair.destination_marker.clone(),
                marker_a: boundary_pair.marker_a,
                marker_b: boundary_pair.marker_b,
                expected_translation_m: boundary_pair.translation,
                paired_node_count: node_pairs.len() as u32,
                node_pairs: node_pairs
                    .iter()
                    .map(|pair| [pair.node_a, pair.node_b])
                    .collect(),
                domain_node_pair_counts: Some(domain_node_pair_counts),
                mixed_domain_node_pair_count,
                unpaired_source_node_count,
                unpaired_destination_node_count,
                unpaired_source_face_count: source_face_count
                    .saturating_sub(paired_source_faces.len())
                    as u32,
                unpaired_destination_face_count: destination_face_count
                    .saturating_sub(paired_destination_faces.len())
                    as u32,
                boundary_face_pairs,
                max_residual_m: diagnostics.max_residual_m,
                rms_residual_m: diagnostics.rms_residual_m,
                status,
            }
        })
        .collect()
}

fn build_periodic_pairs_resource(
    snapshot: &SessionStateResponse,
    mesh: &FemMeshPayload,
) -> MeshPeriodicPairsResource {
    let mesh_ir = periodic_mesh_ir(mesh);
    let certificate = mesh_ir.periodic_mesh_certificate_v6();
    let pairs = periodic_marker_pairs(mesh, certificate.as_ref().ok());
    let topology_fingerprint = Some(mesh_ir.topology_fingerprint_v6());
    let mut status = if pairs.is_empty() {
        PeriodicValidationStatus::Unavailable
    } else {
        PeriodicValidationStatus::Valid
    };
    let mut status_reasons = Vec::new();
    if pairs.iter().any(|pair| pair.status != "valid") {
        status = PeriodicValidationStatus::Invalid;
        status_reasons.extend(pairs.iter().filter_map(|pair| {
            (pair.status != "valid")
                .then(|| format!("periodic pair '{}' status is {}", pair.pair_id, pair.status))
        }));
    }
    let certificate_fingerprint = match certificate {
        Ok(certificate) => {
            let payload = serde_json::to_vec(&certificate).unwrap_or_default();
            Some(format!("sha256:{:x}", Sha256::digest(payload)))
        }
        Err(errors) => {
            if status == PeriodicValidationStatus::Valid {
                status = PeriodicValidationStatus::Invalid;
            }
            status_reasons.extend(errors);
            None
        }
    };
    let provenance = mesh_build_provenance(snapshot);
    let provenance_is_current = snapshot.scene_document.as_ref()
        .is_some_and(|scene| shared_domain_mesh_is_current(snapshot, scene));
    if status == PeriodicValidationStatus::Valid && !provenance_is_current {
        status = PeriodicValidationStatus::Stale;
        status_reasons.push(
            "periodic certificate has no source scene revision matching the current scene"
                .to_string(),
        );
    }

    MeshPeriodicPairsResource {
        revision: snapshot.mesh_revision,
        schema_version: "periodic_pairs.v1".to_string(),
        status,
        status_reasons,
        topology_fingerprint,
        certificate_fingerprint,
        certificate_revision: Some(snapshot.mesh_revision),
        mesh_generation_id: mesh.generation_id.clone(),
        source_scene_revision: provenance.source_scene_revision,
        pairs,
    }
}

pub(crate) fn periodic_mesh_ir(mesh: &FemMeshPayload) -> fullmag_ir::MeshIR {
    fullmag_ir::MeshIR {
        quadratic_geometry: mesh.quadratic_geometry.clone(),
        mesh_name: mesh.mesh_name.clone(),
        nodes: mesh.nodes.clone(),
        cells: mesh.cells.clone(),
        element_markers: mesh.element_markers.clone(),
        facets: mesh.facets.clone(),
        boundary_markers: mesh.boundary_markers.clone(),
        periodic_boundary_pairs: mesh.periodic_boundary_pairs.clone(),
        periodic_node_pairs: mesh.periodic_node_pairs.clone(),
        per_domain_quality: HashMap::new(),
    }
}

#[derive(Debug, Clone)]
struct PeriodicResidualDiagnostics {
    max_residual_m: Option<f64>,
    rms_residual_m: Option<f64>,
    status: String,
}

fn periodic_pair_residuals(
    mesh: &FemMeshPayload,
    boundary_pair: &fullmag_ir::MeshPeriodicBoundaryPairIR,
    node_pairs: &[&fullmag_ir::MeshPeriodicNodePairIR],
) -> PeriodicResidualDiagnostics {
    if node_pairs.is_empty() {
        return PeriodicResidualDiagnostics {
            max_residual_m: None,
            rms_residual_m: None,
            status: "empty".to_string(),
        };
    }
    let Some(translation) = boundary_pair.translation else {
        return PeriodicResidualDiagnostics {
            max_residual_m: None,
            rms_residual_m: None,
            status: "missing_translation".to_string(),
        };
    };

    let mut max_residual = 0.0f64;
    let mut sum_sq = 0.0f64;
    let mut valid_count = 0usize;
    for pair in node_pairs {
        let Some(src) = mesh.nodes.get(pair.node_a as usize) else {
            return PeriodicResidualDiagnostics {
                max_residual_m: None,
                rms_residual_m: None,
                status: "invalid_node_reference".to_string(),
            };
        };
        let Some(dst) = mesh.nodes.get(pair.node_b as usize) else {
            return PeriodicResidualDiagnostics {
                max_residual_m: None,
                rms_residual_m: None,
                status: "invalid_node_reference".to_string(),
            };
        };
        let residual = [
            dst[0] - src[0] - translation[0],
            dst[1] - src[1] - translation[1],
            dst[2] - src[2] - translation[2],
        ];
        let norm =
            (residual[0] * residual[0] + residual[1] * residual[1] + residual[2] * residual[2])
                .sqrt();
        max_residual = max_residual.max(norm);
        sum_sq += norm * norm;
        valid_count += 1;
    }
    let rms = (sum_sq / valid_count as f64).sqrt();
    let tolerance = boundary_pair.tolerance.unwrap_or(1e-9).max(0.0);
    let status = if max_residual > tolerance {
        "residual_exceeds_tolerance"
    } else {
        "valid"
    };

    PeriodicResidualDiagnostics {
        max_residual_m: Some(max_residual),
        rms_residual_m: Some(rms),
        status: status.to_string(),
    }
}

fn boundary_nodes_by_marker(mesh: &FemMeshPayload) -> HashMap<u32, BTreeSet<u32>> {
    let mut nodes_by_marker = HashMap::<u32, BTreeSet<u32>>::new();
    for face in mesh.facets.iter() {
        let face_index = face.ordinal;
        let Some(marker) = mesh.boundary_markers.get(face_index).copied() else {
            continue;
        };
        let nodes = nodes_by_marker.entry(marker).or_default();
        nodes.extend(face.nodes.iter().copied());
    }
    nodes_by_marker
}

fn periodic_domain_node_pair_counts(
    mesh: &FemMeshPayload,
    node_pairs: &[&fullmag_ir::MeshPeriodicNodePairIR],
) -> MeshPeriodicDomainNodePairCountsResource {
    let (magnetic_nodes, airbox_nodes) = mesh_node_domain_sets(mesh);
    let mut magnetic = 0u32;
    let mut airbox = 0u32;
    for pair in node_pairs {
        let node_a_is_magnetic = magnetic_nodes.contains(&pair.node_a);
        let node_b_is_magnetic = magnetic_nodes.contains(&pair.node_b);
        let node_a_is_airbox = airbox_nodes.contains(&pair.node_a);
        let node_b_is_airbox = airbox_nodes.contains(&pair.node_b);
        if node_a_is_magnetic && node_b_is_magnetic {
            magnetic += 1;
        } else if node_a_is_airbox && node_b_is_airbox {
            airbox += 1;
        }
    }
    MeshPeriodicDomainNodePairCountsResource { magnetic, airbox }
}

fn mesh_node_domain_sets(mesh: &FemMeshPayload) -> (BTreeSet<u32>, BTreeSet<u32>) {
    let mut magnetic_nodes = BTreeSet::new();
    let mut airbox_nodes = BTreeSet::new();
    for element in mesh.cells.iter() {
        let element_index = element.ordinal;
        let marker = mesh
            .element_markers
            .get(element_index)
            .copied()
            .unwrap_or(1);
        let target = if marker == 0 {
            &mut airbox_nodes
        } else {
            &mut magnetic_nodes
        };
        target.extend(element.nodes.iter().copied());
    }
    (magnetic_nodes, airbox_nodes)
}

fn periodic_boundary_face_pairs(
    certificate: Option<&fullmag_ir::PeriodicMeshCertificateV6IR>,
    boundary_pair: &fullmag_ir::MeshPeriodicBoundaryPairIR,
) -> Vec<MeshPeriodicBoundaryFacePairResource> {
    let translation = boundary_pair.translation.unwrap_or([0.0; 3]);
    certificate
        .into_iter()
        .flat_map(|cert| &cert.axis_pairs)
        .filter(|axis| axis.pair_id == boundary_pair.pair_id)
        .flat_map(|axis| &axis.face_pairs)
        .filter(|pair| {
            pair.source_marker == boundary_pair.marker_a
                && pair.destination_marker == boundary_pair.marker_b
        })
        .map(|pair| MeshPeriodicBoundaryFacePairResource {
            face_a: pair.face_a as u32,
            face_b: pair.face_b as u32,
            vertex_pairs: pair.vertex_pairs.clone(),
            translation_m: translation,
            translation_residual_m: pair.translation_residual_max_m,
            area_residual_m2: pair.area_residual_m2,
            source_marker: pair.source_marker,
            destination_marker: pair.destination_marker,
            normal_dot: Some(pair.normal_dot),
            orientation: if pair.normal_dot <= -0.999 {
                "opposed_normals".to_string()
            } else {
                "not_opposed".to_string()
            },
        })
        .collect()
}

fn boundary_face_indices_by_marker(mesh: &FemMeshPayload, marker: u32) -> Vec<usize> {
    mesh.boundary_markers
        .iter()
        .enumerate()
        .filter_map(|(index, face_marker)| (*face_marker == marker).then_some(index))
        .collect()
}

fn mesh_manifest_regions(scene: &SceneDocument, mesh: &FemMeshPayload) -> Vec<MeshRegionResource> {
    scene
        .objects
        .iter()
        .flat_map(|object| {
            let mut regions = Vec::new();
            if let Some(region) = mesh_manifest_region_for_object(object, mesh) {
                regions.push(region);
            }
            regions.extend(
                object
                    .regions
                    .iter()
                    .filter(|region| region.enabled)
                    .filter_map(|region| {
                        mesh_manifest_region_for_object_region(object, region, mesh)
                    }),
            );
            regions
        })
        .collect()
}

fn mesh_manifest_region_for_object(
    object: &SceneObject,
    mesh: &FemMeshPayload,
) -> Option<MeshRegionResource> {
    let mesh_part_ids = mesh
        .mesh_parts
        .iter()
        .filter(|part| part.object_id.as_deref() == Some(object.id.as_str()))
        .map(|part| part.id.clone())
        .collect::<Vec<_>>();
    let element_count = mesh
        .object_segments
        .iter()
        .filter(|segment| segment.object_id == object.id)
        .map(|segment| segment.element_count)
        .sum::<u32>();
    let element_count = if element_count == 0 {
        mesh.mesh_parts.iter().filter(|part| part.object_id.as_deref() == Some(object.id.as_str()))
            .map(|part| part.element_count).sum()
    } else { element_count };
    if mesh_part_ids.is_empty() && element_count == 0 {
        return None;
    }
    let bounds = object_mesh_bounds(object, mesh);
    let region_id = object
        .region_name
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| format!("region:{}", object.id));
    Some(MeshRegionResource {
        region_id: region_id.clone(),
        name: object
            .region_name
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| object.name.clone()),
        source_object_ids: vec![object.id.clone()],
        source_region_candidate_id: Some(region_id),
        material_ref: object.material_ref.clone(),
        magnetization_ref: object.magnetization_ref.clone(),
        mesh_part_ids,
        element_count: Some(element_count),
        cell_count: None,
        bounds_min: bounds.map(|(min, _)| min),
        bounds_max: bounds.map(|(_, max)| max),
    })
}

fn mesh_manifest_region_for_object_region(
    object: &SceneObject,
    region: &fullmag_authoring::SceneObjectRegion,
    mesh: &FemMeshPayload,
) -> Option<MeshRegionResource> {
    let region_id = region.region_id.trim();
    let region_name = region.name.trim();
    if region_id.is_empty() && region_name.is_empty() {
        return None;
    }
    let geometry_aliases = region_geometry_aliases(region_id, region_name);
    let matches_region_geometry = |geometry_id: Option<&str>| {
        geometry_id
            .map(|id| geometry_id_matches_region(id, &object.id, &geometry_aliases))
            .unwrap_or(false)
    };
    let mesh_part_ids = mesh
        .mesh_parts
        .iter()
        .filter(|part| {
            part.object_id
                .as_deref()
                .map(|id| object_ids_match(id, &object.id))
                .unwrap_or(false)
                && matches_region_geometry(part.geometry_id.as_deref())
        })
        .map(|part| part.id.clone())
        .collect::<Vec<_>>();
    let element_count = mesh
        .object_segments
        .iter()
        .filter(|segment| {
            object_ids_match(&segment.object_id, &object.id)
                && matches_region_geometry(segment.geometry_id.as_deref())
        })
        .map(|segment| segment.element_count)
        .sum::<u32>();
    if mesh_part_ids.is_empty() && element_count == 0 {
        return None;
    }
    let bounds = region_mesh_bounds(object, region, mesh);
    let candidate_id = if !region_id.is_empty() {
        region_id.to_string()
    } else {
        region.name.clone()
    };
    Some(MeshRegionResource {
        region_id: candidate_id.clone(),
        name: region.name.clone(),
        source_object_ids: vec![object.id.clone()],
        source_region_candidate_id: Some(candidate_id),
        material_ref: object.material_ref.clone(),
        magnetization_ref: object.magnetization_ref.clone(),
        mesh_part_ids,
        element_count: Some(element_count),
        cell_count: None,
        bounds_min: bounds.map(|(min, _)| min),
        bounds_max: bounds.map(|(_, max)| max),
    })
}

fn object_mesh_bounds(object: &SceneObject, mesh: &FemMeshPayload) -> Option<([f64; 3], [f64; 3])> {
    mesh.mesh_parts
        .iter()
        .filter(|part| part.object_id.as_deref() == Some(object.id.as_str()))
        .filter_map(|part| part.bounds_min.zip(part.bounds_max))
        .fold(None, |current, (min, max)| {
            Some(match current {
                Some((current_min, current_max)) => {
                    (min_vec3(current_min, min), max_vec3(current_max, max))
                }
                None => (min, max),
            })
        })
        .or_else(|| object.geometry.bounds_min.zip(object.geometry.bounds_max))
}

fn region_mesh_bounds(
    object: &SceneObject,
    region: &fullmag_authoring::SceneObjectRegion,
    mesh: &FemMeshPayload,
) -> Option<([f64; 3], [f64; 3])> {
    let region_id = region.region_id.trim();
    let region_name = region.name.trim();
    let geometry_aliases = region_geometry_aliases(region_id, region_name);
    mesh.mesh_parts
        .iter()
        .filter(|part| {
            part.object_id
                .as_deref()
                .map(|id| object_ids_match(id, &object.id))
                .unwrap_or(false)
                && part
                    .geometry_id
                    .as_deref()
                    .map(|id| geometry_id_matches_region(id, &object.id, &geometry_aliases))
                    .unwrap_or(false)
        })
        .filter_map(|part| part.bounds_min.zip(part.bounds_max))
        .fold(None, |current, (min, max)| {
            Some(match current {
                Some((current_min, current_max)) => {
                    (min_vec3(current_min, min), max_vec3(current_max, max))
                }
                None => (min, max),
            })
        })
}

fn min_vec3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])]
}

fn max_vec3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])]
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

/// The current solve and Global sampling have independent topology. Object
/// reads must retain the cut conductor used by V/J, not subset the air mesh.
pub(crate) fn field_only_source_payload(
    snapshot: &SessionStateResponse,
    object_id: &str,
) -> Result<Option<FemMeshPayload>, ApiError> {
    let expected_source = [snapshot.metadata.as_ref(), snapshot.mesh_workspace.as_ref()]
        .into_iter()
        .flatten()
        .any(|document| {
            let plan = document.pointer("/execution_plan/backend_plan");
            plan.is_some_and(|plan| {
                plan["kind"].as_str() == Some("antenna_field_only")
                    && plan["source_object_id"].as_str() == Some(object_id)
            })
        });
    if !expected_source {
        return Ok(None);
    }
    let execution = snapshot
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.execution_plan())
        .ok_or_else(|| {
            ApiError::conflict_with_code(
                "antenna_source_mesh_invalid",
                "current-source execution plan is missing or not typed",
            )
        })?;
    let fullmag_ir::BackendPlanIR::AntennaFieldOnly(plan) = &execution.backend_plan else {
        return Err(ApiError::conflict("current-source plan changed backend"));
    };
    if plan.source_object_id != object_id {
        return Err(ApiError::conflict(
            "current-source plan changed object identity",
        ));
    }
    // The guard also remains valid after Solve: it binds preparation, scene,
    // run and mesh identity, rather than requiring a running solver.
    field_only_source_mesh_for_inspection(snapshot).ok_or_else(|| {
        ApiError::conflict_with_code(
            "antenna_source_mesh_stale",
            "current-source mesh has no valid preparation binding",
        )
    })?;
    Ok(Some(
        fullmag_runner::StageFemMeshAsset::build_from_antenna_field_only_plan(plan).payload,
    ))
}

fn subset_object_mesh(
    mesh: &FemMeshPayload,
    object_id: &str,
) -> Result<Option<FemMeshPayload>, String> {
    let parts = mesh
        .mesh_parts
        .iter()
        .filter(|part| {
            matches!(
                part.role.as_str(),
                "magnetic_object" | "conductor" | "geometry"
            ) && part
                .object_id
                .as_deref()
                .is_some_and(|id| object_ids_match(id, object_id))
        })
        .collect::<Vec<_>>();
    if let [part] = parts.as_slice() {
        return subset_part_payload(mesh, part, object_id).map(Some);
    }
    if !parts.is_empty() {
        let mut part = (*parts[0]).clone();
        let mut nodes = BTreeSet::new();
        let mut elements = BTreeSet::new();
        let mut facets = BTreeSet::new();
        let mut facet_ordinals = BTreeSet::new();
        for source in parts {
            nodes.extend(collect_part_source_node_indices(mesh, source)?);
            elements
                .extend(part_source_element_indices(mesh, source).map_err(|error| error.message)?);
            if source.boundary_face_indices.is_empty() {
                facets.extend(
                    source.boundary_face_start
                        ..source
                            .boundary_face_start
                            .saturating_add(source.boundary_face_count),
                );
            } else {
                facets.extend(source.boundary_face_indices.iter().copied());
            }
            facet_ordinals.extend(source.facet_global_ordinals.iter().copied());
        }
        part.id = object_id.to_owned();
        part.label = object_id.to_owned();
        part.geometry_id = None;
        part.element_start = 0;
        // Explicit elements below own the union, not a fabricated range.
        part.element_count = 0;
        part.node_start = 0;
        part.node_count = nodes.len() as u32;
        part.node_indices = nodes.into_iter().collect();
        part.boundary_face_start = 0;
        part.boundary_face_count = facets.len() as u32;
        part.boundary_face_indices = facets.into_iter().collect();
        part.facet_global_ordinals = facet_ordinals.into_iter().collect();
        part.bounds_min = None;
        part.bounds_max = None;
        return subset_part_payload_with_elements(
            mesh,
            &part,
            object_id,
            Some(&elements.into_iter().collect::<Vec<_>>()),
        )
        .map(Some);
    }

    let Some(segment) = mesh
        .object_segments
        .iter()
        .find(|segment| object_ids_match(&segment.object_id, object_id))
    else {
        return Ok(None);
    };
    let part = FemMeshPartPayload {
        id: object_id.to_string(),
        label: object_id.to_string(),
        role: "magnetic_object".to_string(),
        object_id: Some(object_id.to_string()),
        geometry_id: segment.geometry_id.clone(),
        material_id: None,
        element_start: segment.element_start,
        element_count: segment.element_count,
        boundary_face_start: segment.boundary_face_start,
        boundary_face_count: segment.boundary_face_count,
        boundary_face_indices: Vec::new(),
        node_start: segment.node_start,
        node_count: segment.node_count,
        node_indices: Vec::new(),
        facet_global_ordinals: Vec::new(),
        bounds_min: None,
        bounds_max: None,
    };

    subset_part_payload(mesh, &part, object_id).map(Some)
}

fn interface_quality(mesh: &FemMeshPayload, interface_id: &str) -> Option<Value> {
    let owners = parse_interface_owners(interface_id);
    let interface_part = mesh.mesh_parts.iter().find(|part| {
        if part.role != "interface" {
            return false;
        }
        if part.id == interface_id || part.label == interface_id {
            return true;
        }
        let Some((left, right)) = owners.as_ref() else {
            return false;
        };
        (part.id.contains(left) && part.id.contains(right))
            || (part.label.contains(left) && part.label.contains(right))
    })?;

    let mut interface_faces = Vec::<Vec<u32>>::new();
    if !interface_part.facet_global_ordinals.is_empty() {
        for global_ordinal in &interface_part.facet_global_ordinals {
            let index = mesh
                .facets
                .global_ordinals
                .iter()
                .position(|candidate| candidate == global_ordinal)?;
            interface_faces.push(mesh.facets.item_nodes(index)?.to_vec());
        }
    } else if !interface_part.boundary_face_indices.is_empty() {
        for index in &interface_part.boundary_face_indices {
            if let Some(face) = mesh.facets.item_nodes(*index as usize) {
                interface_faces.push(face.to_vec());
            }
        }
    } else {
        let start = interface_part.boundary_face_start as usize;
        let end = start.saturating_add(interface_part.boundary_face_count as usize);
        for index in start..end.min(mesh.facets.len()) {
            interface_faces.push(mesh.facets.item_nodes(index)?.to_vec());
        }
    }

    let mut adjacent_markers = BTreeSet::new();
    for face in &interface_faces {
        for cell in mesh.cells.iter() {
            if face.iter().all(|node| cell.nodes.contains(node)) {
                if let Some(marker) = mesh.element_markers.get(cell.ordinal) {
                    adjacent_markers.insert(*marker);
                }
            }
        }
    }

    let per_domain_quality = adjacent_markers
        .iter()
        .filter_map(|marker| {
            mesh.per_domain_quality
                .get(marker)
                .and_then(|quality| serde_json::to_value(quality).ok())
                .map(|quality| (marker.to_string(), quality))
        })
        .collect::<serde_json::Map<_, _>>();

    let bounds = bounds_for_node_indices(mesh, &interface_part.node_indices)
        .or_else(|| bounds_for_surface_faces(mesh, &interface_faces));

    Some(json!({
        "part_id": interface_part.id,
        "label": interface_part.label,
        "face_count": interface_faces.len(),
        "node_count": interface_part.node_count,
        "adjacent_markers": adjacent_markers.into_iter().collect::<Vec<_>>(),
        "per_domain_quality": Value::Object(per_domain_quality),
        "bounds_min": bounds.map(|(min, _)| min).unwrap_or([0.0, 0.0, 0.0]),
        "bounds_max": bounds.map(|(_, max)| max).unwrap_or([0.0, 0.0, 0.0]),
    }))
}

fn bounds_for_node_indices(
    mesh: &FemMeshPayload,
    node_indices: &[u32],
) -> Option<([f64; 3], [f64; 3])> {
    let mut iter = node_indices
        .iter()
        .filter_map(|index| mesh.nodes.get(*index as usize).copied());
    let first = iter.next()?;
    let mut min = first;
    let mut max = first;
    for node in iter {
        for axis in 0..3 {
            min[axis] = min[axis].min(node[axis]);
            max[axis] = max[axis].max(node[axis]);
        }
    }
    Some((min, max))
}

fn bounds_for_surface_faces(
    mesh: &FemMeshPayload,
    faces: &[Vec<u32>],
) -> Option<([f64; 3], [f64; 3])> {
    let node_indices = faces
        .iter()
        .flat_map(|face| face.iter().copied())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    bounds_for_node_indices(mesh, &node_indices)
}

fn subset_part_mesh(
    mesh: &FemMeshPayload,
    part_id: &str,
) -> Result<Option<FemMeshPayload>, String> {
    let Some(part) = mesh.mesh_parts.iter().find(|part| part.id == part_id) else {
        return Ok(None);
    };
    subset_part_payload(mesh, part, &format!("part:{part_id}")).map(Some)
}

fn subset_part_payload(
    mesh: &FemMeshPayload,
    part: &FemMeshPartPayload,
    mesh_suffix: &str,
) -> Result<FemMeshPayload, String> {
    subset_part_payload_with_elements(mesh, part, mesh_suffix, None)
}

fn subset_part_payload_with_elements(
    mesh: &FemMeshPayload,
    part: &FemMeshPartPayload,
    mesh_suffix: &str,
    explicit_elements: Option<&[usize]>,
) -> Result<FemMeshPayload, String> {
    let has_cell_mesh_parts = !mesh.cells.mesh_parts.is_empty();
    if has_cell_mesh_parts && mesh.cells.mesh_parts.len() != mesh.cells.types.len() {
        return Err(malformed_part_topology(
            part,
            format!(
                "cell mesh parts length {} does not match cell count {}",
                mesh.cells.mesh_parts.len(),
                mesh.cells.types.len()
            ),
        ));
    }
    let source_node_indices = collect_part_source_node_indices(mesh, part)?;
    let mut node_map = HashMap::with_capacity(source_node_indices.len());
    let mut nodes = Vec::with_capacity(source_node_indices.len());
    for source_index in source_node_indices {
        let node = *mesh
            .nodes
            .get(source_index as usize)
            .ok_or_else(|| malformed_part_topology(part, format!("missing node {source_index}")))?;
        let target_index = nodes.len() as u32;
        node_map.insert(source_index, target_index);
        nodes.push(node);
    }

    let element_start = part.element_start as usize;
    let element_count =
        explicit_elements.map_or(part.element_count as usize, |indices| indices.len());
    let mut cell_types = Vec::new();
    let mut cell_offsets = vec![0];
    let mut cell_nodes = Vec::new();
    let mut cell_global_ordinals = Vec::new();
    let mut cell_mesh_parts = Vec::new();
    let mut element_markers = Vec::new();
    for ordinal in 0..element_count {
        let source_element_index =
            explicit_elements.map_or(element_start + ordinal, |indices| indices[ordinal]);
        let cell_type = *mesh.cells.types.get(source_element_index).ok_or_else(|| {
            malformed_part_topology(
                part,
                format!("missing cell type at index {source_element_index}"),
            )
        })?;
        let global_ordinal = *mesh
            .cells
            .global_ordinals
            .get(source_element_index)
            .ok_or_else(|| {
                malformed_part_topology(
                    part,
                    format!("missing cell global ordinal at index {source_element_index}"),
                )
            })?;
        let source_nodes = mesh.cells.item_nodes(source_element_index).ok_or_else(|| {
            malformed_part_topology(
                part,
                format!("invalid cell CSR range at index {source_element_index}"),
            )
        })?;
        for node in source_nodes {
            cell_nodes.push(*node_map.get(node).ok_or_else(|| {
                malformed_part_topology(
                    part,
                    format!("cell {source_element_index} references unmapped node {node}"),
                )
            })?);
        }
        cell_types.push(cell_type);
        cell_offsets.push(cell_nodes.len() as u32);
        cell_global_ordinals.push(global_ordinal);
        if has_cell_mesh_parts {
            let mesh_part = mesh
                .cells
                .mesh_parts
                .get(source_element_index)
                .ok_or_else(|| {
                    malformed_part_topology(
                        part,
                        format!("missing cell mesh part at index {source_element_index}"),
                    )
                })?;
            cell_mesh_parts.push(*mesh_part);
        }
        if let Some(marker) = mesh.element_markers.get(source_element_index) {
            element_markers.push(*marker);
        }
    }
    let cells = fullmag_ir::FemConnectivityIR {
        types: cell_types,
        offsets: cell_offsets,
        nodes: cell_nodes,
        global_ordinals: cell_global_ordinals,
        mesh_parts: cell_mesh_parts,
    };

    let mut face_indices = if part.boundary_face_indices.is_empty() {
        let start = part.boundary_face_start as usize;
        let end = start.saturating_add(part.boundary_face_count as usize);
        (start..end).map(|index| index as u32).collect::<Vec<_>>()
    } else {
        part.boundary_face_indices.clone()
    };
    for global_ordinal in &part.facet_global_ordinals {
        let face_index = mesh
            .facets
            .global_ordinals
            .iter()
            .position(|candidate| candidate == global_ordinal)
            .ok_or_else(|| {
                malformed_part_topology(
                    part,
                    format!("missing facet global ordinal {global_ordinal}"),
                )
            })? as u32;
        if !face_indices.contains(&face_index) {
            face_indices.push(face_index);
        }
    }
    let mut facet_types = Vec::new();
    let mut facet_roles = Vec::new();
    let mut facet_offsets = vec![0];
    let mut facet_nodes = Vec::new();
    let mut facet_global_ordinals = Vec::new();
    let mut boundary_markers = Vec::new();
    for face_index in face_indices {
        let face_index = face_index as usize;
        facet_types.push(*mesh.facets.types.get(face_index).ok_or_else(|| {
            malformed_part_topology(part, format!("missing facet type at index {face_index}"))
        })?);
        facet_roles.push(*mesh.facets.roles.get(face_index).ok_or_else(|| {
            malformed_part_topology(part, format!("missing facet role at index {face_index}"))
        })?);
        facet_global_ordinals.push(*mesh.facets.global_ordinals.get(face_index).ok_or_else(
            || {
                malformed_part_topology(
                    part,
                    format!("missing facet global ordinal at index {face_index}"),
                )
            },
        )?);
        let source_nodes = mesh.facets.item_nodes(face_index).ok_or_else(|| {
            malformed_part_topology(
                part,
                format!("invalid facet CSR range at index {face_index}"),
            )
        })?;
        for node in source_nodes {
            facet_nodes.push(*node_map.get(node).ok_or_else(|| {
                malformed_part_topology(
                    part,
                    format!("facet {face_index} references unmapped node {node}"),
                )
            })?);
        }
        facet_offsets.push(facet_nodes.len() as u32);
        if let Some(marker) = mesh.boundary_markers.get(face_index as usize) {
            boundary_markers.push(*marker);
        }
    }
    let facets = fullmag_ir::FemFacetConnectivityIR {
        types: facet_types,
        roles: facet_roles,
        offsets: facet_offsets,
        nodes: facet_nodes,
        global_ordinals: facet_global_ordinals,
    };

    let quality_markers = element_markers.iter().copied().collect::<BTreeSet<_>>();
    let per_domain_quality = quality_markers
        .iter()
        .filter_map(|marker| {
            mesh.per_domain_quality
                .get(marker)
                .cloned()
                .map(|quality| (*marker, quality))
        })
        .collect::<HashMap<_, _>>();
    let object_segments = part
        .object_id
        .as_ref()
        .map(|object_id| {
            vec![FemMeshObjectSegment {
                object_id: object_id.clone(),
                geometry_id: part.geometry_id.clone(),
                node_start: 0,
                node_count: nodes.len() as u32,
                element_start: 0,
                element_count: cells.len() as u32,
                boundary_face_start: 0,
                boundary_face_count: facets.len() as u32,
            }]
        })
        .unwrap_or_default();
    let mesh_part = FemMeshPartPayload {
        id: part.id.clone(),
        label: part.label.clone(),
        role: part.role.clone(),
        object_id: part.object_id.clone(),
        geometry_id: part.geometry_id.clone(),
        material_id: part.material_id.clone(),
        element_start: 0,
        element_count: cells.len() as u32,
        boundary_face_start: 0,
        boundary_face_count: facets.len() as u32,
        boundary_face_indices: (0..facets.len() as u32).collect(),
        node_start: 0,
        node_count: nodes.len() as u32,
        node_indices: (0..nodes.len() as u32).collect(),
        facet_global_ordinals: facets.global_ordinals.clone(),
        bounds_min: part.bounds_min,
        bounds_max: part.bounds_max,
    };

    Ok(FemMeshPayload {
        quadratic_geometry: mesh
            .quadratic_geometry_for_subset(&node_map, &nodes, &cells, &facets)
            .map_err(|detail| malformed_part_topology(part, detail))?,
        mesh_name: format!("{}:{mesh_suffix}", mesh.mesh_name),
        mesh_id: format!("{}:{mesh_suffix}", mesh.mesh_id),
        nodes,
        cells,
        element_markers,
        facets,
        boundary_markers,
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        object_segments,
        mesh_parts: vec![mesh_part],
        domain_mesh_mode: mesh.domain_mesh_mode.clone(),
        domain_frame: mesh.domain_frame.clone(),
        generation_id: mesh.generation_id.clone(),
        per_domain_quality,
        build_report: mesh.build_report.clone(),
    })
}

fn malformed_part_topology(part: &FemMeshPartPayload, detail: impl AsRef<str>) -> String {
    format!(
        "malformed FEM topology for mesh part '{}': {}",
        part.id,
        detail.as_ref()
    )
}

fn collect_part_source_node_indices(
    mesh: &FemMeshPayload,
    part: &FemMeshPartPayload,
) -> Result<Vec<u32>, String> {
    let mut source_node_indices = BTreeSet::new();
    if part.node_indices.is_empty() {
        let node_start = part.node_start as usize;
        let node_end = node_start.saturating_add(part.node_count as usize);
        if node_start < node_end {
            mesh.nodes.get(node_start..node_end).ok_or_else(|| {
                malformed_part_topology(
                    part,
                    format!("node range {node_start}..{node_end} is out of bounds"),
                )
            })?;
            source_node_indices.extend((node_start..node_end).map(|index| index as u32));
        }
    } else {
        for node_index in &part.node_indices {
            mesh.nodes.get(*node_index as usize).ok_or_else(|| {
                malformed_part_topology(part, format!("missing node {node_index}"))
            })?;
            source_node_indices.insert(*node_index);
        }
    }

    let element_start = part.element_start as usize;
    let element_end = element_start.saturating_add(part.element_count as usize);
    if element_start < element_end {
        if element_end > mesh.cells.len() {
            return Err(malformed_part_topology(
                part,
                format!("cell range {element_start}..{element_end} is out of bounds"),
            ));
        }
        for element_index in element_start..element_end {
            let nodes = mesh.cells.item_nodes(element_index).ok_or_else(|| {
                malformed_part_topology(
                    part,
                    format!("invalid cell CSR range at index {element_index}"),
                )
            })?;
            source_node_indices.extend(nodes.iter().copied());
        }
    }

    if part.boundary_face_indices.is_empty() {
        let face_start = part.boundary_face_start as usize;
        let face_end = face_start.saturating_add(part.boundary_face_count as usize);
        if face_start < face_end {
            if face_end > mesh.facets.len() {
                return Err(malformed_part_topology(
                    part,
                    format!("facet range {face_start}..{face_end} is out of bounds"),
                ));
            }
            for face_index in face_start..face_end {
                let nodes = mesh.facets.item_nodes(face_index).ok_or_else(|| {
                    malformed_part_topology(
                        part,
                        format!("invalid facet CSR range at index {face_index}"),
                    )
                })?;
                source_node_indices.extend(nodes.iter().copied());
            }
        }
    } else {
        for face_index in &part.boundary_face_indices {
            let face = mesh
                .facets
                .item_nodes(*face_index as usize)
                .ok_or_else(|| {
                    malformed_part_topology(
                        part,
                        format!("invalid facet CSR range at index {face_index}"),
                    )
                })?;
            source_node_indices.extend(face.iter().copied());
        }
    }

    for global_ordinal in &part.facet_global_ordinals {
        let face_index = mesh
            .facets
            .global_ordinals
            .iter()
            .position(|candidate| candidate == global_ordinal)
            .ok_or_else(|| {
                malformed_part_topology(
                    part,
                    format!("missing facet global ordinal {global_ordinal}"),
                )
            })?;
        let nodes = mesh.facets.item_nodes(face_index).ok_or_else(|| {
            malformed_part_topology(
                part,
                format!("invalid facet CSR range at index {face_index}"),
            )
        })?;
        source_node_indices.extend(nodes.iter().copied());
    }

    Ok(source_node_indices.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passing_corner_gates_are_not_a_tet10_jacobian_certificate() {
        let gates = quadratic_quality_gates(Some(json!({"status": "pass"})));
        assert_eq!(gates["status"], "unavailable");
        assert_eq!(gates["geometry_order"], 2);
        assert_eq!(gates["tet10_jacobian_status"], "unavailable");
        assert_eq!(gates["corner_gates"]["status"], "pass");
    }

    #[test]
    fn automatic_mesh_settings_require_recorded_build_provenance() {
        let mut workspace = json!({
            "active_build": {"source_scene_revision": 12},
            "last_build_summary": {"status": "completed"},
        });
        assert_eq!(recorded_mesh_source_revision(&workspace), None);
        workspace["source_scene_revision"] = json!(11);
        assert_eq!(recorded_mesh_source_revision(&workspace), Some(11));
        workspace["last_build_summary"]["geometry_realization"] = json!({"source_scene_revision": 10});
        assert_eq!(recorded_mesh_source_revision(&workspace), Some(10));
        workspace["last_build_summary"]["source_scene_revision"] = json!(9);
        assert_eq!(recorded_mesh_source_revision(&workspace), Some(9));
    }

    #[test]
    fn curved_volume_and_histogram_use_the_same_geometry() {
        let h = 1e-8_f64;
        let mut mesh = mesh_for_size_field_tests();
        mesh.nodes = vec![
            [0., 0., 0.], [h, 0., 0.], [0., h, 0.], [0., 0., h],
        ];
        mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
        mesh.element_markers = vec![7];
        mesh.facets = fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 2, 1]]);
        mesh.boundary_markers = vec![1];
        mesh.quadratic_geometry = Some(fullmag_ir::QuadraticGeometryIR {
            edges: vec![[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
            points_m: vec![
                [h / 2., 0., 0.], [0., h / 2., 0.], [0., 0., h / 2.],
                [0.7 * h, h / 2., 0.], [h / 2., 0., h / 2.], [0., h / 2., h / 2.],
            ],
        });
        let expected = h.powi(3) / 5.;
        let summary = mesh_scope_size_statistics(&mesh, 7).unwrap();
        assert_eq!(summary["volume"]["definition"], "quadratic_tet10_jacobian_integral");
        assert!((summary["volume"]["total"].as_f64().unwrap() / expected - 1.).abs() < 1e-12);
        for (metric, value) in [
            (MeshHistogramMetric::Volume, expected),
            (MeshHistogramMetric::CharacteristicSize, (expected * 6. * 2_f64.sqrt()).cbrt()),
        ] {
            let samples = mesh_histogram_samples(&mesh, &[0], metric, &[]).unwrap();
            assert_eq!(samples.len(), 1);
            assert!((samples[0].value / value - 1.).abs() < 1e-12);
        }
        let mut legacy = json!({"global": {"volume": {"total": h.powi(3) / 6.}}});
        merge_mesh_scope_size_statistics(&mut legacy, Some(&mesh), 7);
        assert_eq!(legacy["global"]["volume"], summary["volume"]);
        mesh.quadratic_geometry.as_mut().unwrap().edges.pop();
        assert!(mesh_scope_size_statistics(&mesh, 7).is_none());
        assert!(mesh_histogram_samples(&mesh, &[0], MeshHistogramMetric::Volume, &[]).is_err());
    }

    #[test]
    fn size_histograms_preserve_si_volume_variation() {
        let values = [1e-27, 2e-27, 9e-27];
        let bins = size_histogram_bins(&values, 3);
        assert_eq!(bins.len(), 3);
        assert_eq!(bins.iter().map(|bin| bin["count"].as_u64().unwrap()).sum::<u64>(), 3);
        assert_eq!(size_histogram_bins(&[0.0, 0.0], 3).len(), 1);
        assert_eq!(size_histogram_bins(&[1e-27, 1e-27], 3).len(), 1);
    }

    fn mesh_for_size_field_tests() -> FemMeshPayload {
        FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "counts-test".to_string(),
            mesh_id: "counts-test:1".to_string(),
            nodes: vec![[0.0, 0.0, 0.0]; 5],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [1, 2, 3, 4]]),
            element_markers: Vec::new(),
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
                [0, 1, 2],
                [1, 2, 3],
                [2, 3, 4],
            ]),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            domain_mesh_mode: Some("shared_domain".to_string()),
            domain_frame: None,
            generation_id: Some("counts-generation".to_string()),
            per_domain_quality: Default::default(),
            build_report: None,
        }
    }

    #[test]
    fn cad_entities_report_preserves_hit_counts_owner_and_measurement() {
        let field = realized_size_field_from_value(json!({
            "kind":"LocalZone", "status":"applied", "rule_id":"sharp-body",
            "owner_object_id":"body", "hit_id":"edge-24", "expected_hits":17, "excluded_hits":1,
            "resolved_target":{"kind":"cad", "level":"edge", "entity_id":"edge-24",
                "scope":"material", "hmin":1e-9, "growth":1.2, "effective_transition":4e-9},
            "measurement":{"status":"measured", "basis":"cad_edge", "count":6, "p95_m":1.9e-9}
        })).unwrap();
        assert_eq!(field.expected_hits, Some(17));
        assert_eq!(field.excluded_hits, Some(1));
        assert_eq!(field.owner_object_id.as_deref(), Some("body"));
        assert_eq!(field.resolved_target.unwrap()["entity_id"], "edge-24");
        assert_eq!(field.measurement.unwrap().basis.as_deref(), Some("cad_edge"));
    }

    #[tokio::test]
    async fn mesh_realized_size_fields_match_current_report_over_legacy_workspace() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mut mesh = mesh_for_size_field_tests();
        mesh.build_report = Some(serde_json::from_value(json!({
            "build_mode": "shared_domain",
            "size_fields_realized": [
                {"kind":"Box", "status":"requested"},
                {
                    "kind":"Box", "status":"applied", "gmsh_field_id":4,
                    "rule_id":"r1", "rule_name":"Joint", "hit_id":"L0:R0/L1:R1",
                    "owner_object_id":"bars",
                    "field_origin":{"generation_id":"previous", "part_id":"bars-1",
                        "field_revision":"8", "metric":"max_neighbor_angle",
                        "angle_rad":0.23, "edge_length_m":5e-9},
                    "resolved_target":{"kind":"ball", "center":[0,0,0], "radius":2e-9},
                    "coverage":{
                        "expected":1, "found":1, "excluded":0, "applied":1,
                        "measured":1, "unmeasured":0, "complete":true
                    },
                    "measurement":{
                        "metric":"tet4_longest_edge", "status":"measured", "count":2,
                        "basis":"cell_centroid", "weak_count":1,
                        "magnetic_count":2, "air_count":0, "median_m":1e-9,
                        "p95_m":1.5e-9, "max_m":2e-9, "min_mean_ratio":0.08,
                        "invalid_count":0, "weak_groups_truncated":false,
                        "weak_groups":[{"count":1, "center_m":[0,0,0], "size_m":[1e-9,1e-9,1e-9],
                            "min_mean_ratio":0.08, "invalid_count":0}]
                    }
                },
                {"kind":"LocalZone", "status":"applied", "rule_id":"interface", "hit_id":"b",
                    "resolved_target":{"kind":"pair","other_id":"b"},
                    "pair_components":2, "pair_component_basis":"shared_triangles"},
                {"kind":"Box", "status":"ignored", "reason":"no recovered component volumes"},
                {"kind":"Box", "status":"rejected", "reason":"invalid owner"}
            ]
        })).unwrap());
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.fem_mesh = Some(mesh.into());
            snapshot.mesh_revision = 27;
            snapshot.mesh_workspace = Some(json!({
                "size_fields_realized": [{"kind":"StaleBox", "applied":true}],
                "geometry_input_binding": {"generation_id":"counts-generation", "input_sha256":"input-one"}
            }).into());
        }

        let Json(report) = get_mesh_shared_domain_report(State(state.clone())).await.unwrap();
        let Json(result) = get_mesh_realized_size_fields(State(state)).await.unwrap();
        assert_eq!(result.revision, 27);
        assert_eq!(result.mesh_generation_id.as_deref(), Some("counts-generation"));
        assert_eq!(result.input_sha256.as_deref(), Some("input-one"));
        assert_eq!(result.revision, report.revision);
        let fields = result.realized_size_fields.fields;
        assert_eq!(fields.len(), 5);
        assert_eq!(fields[2].pair_components, Some(2));
        assert_eq!(fields[2].pair_component_basis.as_deref(), Some("shared_triangles"));
        assert!(fields[0].pair_components.is_none());
        assert_eq!(fields[1].owner_object_id.as_deref(), Some("bars"));
        assert_eq!(fields[1].field_origin.as_ref().unwrap().field_revision, "8");
        assert_eq!(fields[1].rule_id.as_deref(), Some("r1"));
        assert_eq!(fields[1].hit_id.as_deref(), Some("L0:R0/L1:R1"));
        assert!(fields[1].coverage.as_ref().unwrap().complete);
        let measurement = fields[1].measurement.as_ref().unwrap();
        assert_eq!(measurement.p95_m, Some(1.5e-9));
        assert_eq!(measurement.weak_count, Some(1));
        assert_eq!(measurement.basis.as_deref(), Some("cell_centroid"));
        assert_eq!(fields[1].resolved_target.as_ref().unwrap()["kind"], "ball");
        assert_eq!(measurement.weak_groups[0].center_m, [0.0; 3]);
        assert_eq!(serde_json::to_value(fields).unwrap(), report.report.unwrap()["size_fields_realized"]);
    }

    #[tokio::test]
    async fn mesh_realized_size_fields_distinguish_missing_and_explicit_empty_evidence() {
        let legacy = normalize_realized_size_fields_payload(Some(json!([{
            "kind":"LocalZone", "status":"applied",
            "pair_components":1, "pair_component_basis":"gap_tet4_centroids"
        }])));
        assert_eq!(legacy.fields[0].pair_components, Some(1));
        assert_eq!(legacy.fields[0].pair_component_basis.as_deref(), Some("gap_tet4_centroids"));
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        for (workspace, available) in [
            (json!({}), false),
            (json!({"shared_domain_build_report":{"build_mode":"legacy"}}), false),
            (json!({"shared_domain_build_report":{"build_mode":"manual","size_fields_realized":[]}}), true),
            (json!({"last_build_summary":{"size_fields_realized":[]}}), true),
            (json!({"size_fields_realized":{"unexpected":true}}), false),
            (json!({"size_fields_realized":[{"status":"applied"}]}), false),
        ] {
            state.current_live_state.write().await.as_mut().unwrap().mesh_workspace =
                Some(workspace.clone().into());
            let Json(response) = get_mesh_realized_size_fields(State(state.clone())).await.unwrap();
            let payload = response.realized_size_fields;
            assert!(payload.fields.is_empty());
            assert_eq!(payload.source.as_deref() == Some("unavailable"), !available, "{workspace}");
            assert!(payload.source.is_some(), "empty fields are omitted on the wire: {workspace}");
        }
    }

    #[test]
    fn mesh_realized_size_fields_preserve_legacy_status_and_empty_list_evidence() {
        let legacy = normalize_realized_size_fields_payload(Some(json!({
            "source": "legacy",
            "fields": [{"kind":"Box", "applied":true}, {"kind":"Ball"}],
        })));
        assert_eq!(legacy.source.as_deref(), Some("legacy"));
        assert_eq!(legacy.fields[0].status, "applied");
        assert_eq!(legacy.fields[1].status, "requested");
        let empty = normalize_realized_size_fields_payload(Some(json!({
            "source": "legacy", "fields": []
        })));
        assert_eq!(empty.source.as_deref(), Some("workspace"));
        assert!(empty.fields.is_empty());
    }

    #[tokio::test]
    async fn mesh_realized_size_fields_never_relabel_an_unbound_workspace_as_the_displayed_mesh() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let old = json!([{"kind":"LocalZone","status":"applied","owner_object_id":"body"}]);
        for (generation, local, expected) in [
            (json!("older"), Value::Null, false),
            (Value::Null, Value::Null, false),
            (json!("counts-generation"), json!("older"), false),
            (json!("counts-generation"), Value::Null, true),
        ] {
            let workspace = json!({
                "last_build_summary":{"mesh_generation_id":generation, "size_fields_realized":old},
                "shared_domain_build_report":{
                    "build_mode":"manual", "generation_id":local, "size_fields_realized":old
                },
                "size_fields_realized":old
            });
            {
                let mut guard = state.current_live_state.write().await;
                let snapshot = guard.as_mut().unwrap();
                snapshot.fem_mesh = Some(mesh_for_size_field_tests().into());
                snapshot.mesh_workspace = Some(workspace.into());
            }
            let Json(fields) = get_mesh_realized_size_fields(State(state.clone())).await.unwrap();
            let Json(shared) = get_mesh_shared_domain_report(State(state.clone())).await.unwrap();
            let report = shared.report.unwrap();
            assert_eq!(fields.mesh_generation_id.as_deref(), Some("counts-generation"));
            assert_eq!(report["mesh_generation_id"], "counts-generation");
            if expected {
                assert_eq!(fields.realized_size_fields.fields.len(), 1);
                assert_eq!(report["size_fields_realized"], old);
            } else {
                assert_eq!(fields.realized_size_fields.source.as_deref(), Some("unavailable"));
                assert!(fields.realized_size_fields.fields.is_empty());
                assert!(report.get("size_fields_realized").is_none());
                assert!(report["last_build_summary"].is_null());
                assert!(report["size_fields_unavailable_reason"].is_string());
            }
        }
    }

    #[tokio::test]
    async fn mesh_realized_size_fields_preserve_a_confirmed_flat_report_in_both_endpoints() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        for rows in [json!([]), json!([{"kind":"Box","status":"requested"}])] {
            {
                let mut guard = state.current_live_state.write().await;
                let snapshot = guard.as_mut().unwrap();
                snapshot.fem_mesh = Some(mesh_for_size_field_tests().into());
                snapshot.mesh_workspace = Some(json!({
                    "mesh_summary":{"generation_id":"counts-generation"},
                    "size_fields_realized": rows,
                }).into());
            }
            let Json(fields) = get_mesh_realized_size_fields(State(state.clone())).await.unwrap();
            let Json(shared) = get_mesh_shared_domain_report(State(state.clone())).await.unwrap();
            assert_ne!(fields.realized_size_fields.source.as_deref(), Some("unavailable"));
            assert_eq!(shared.report.unwrap()["size_fields_realized"],
                       serde_json::to_value(fields.realized_size_fields.fields).unwrap());
        }
    }

    #[tokio::test]
    async fn mesh_realized_size_fields_do_not_apply_old_interface_evidence_after_put() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mut scene = crate::router_v2::tests::sample_scene_document();
        let interface = "object:body|air";
        let initial: SceneMeshInterface = serde_json::from_value(json!({
            "interface_id":interface, "owner_a":"object:body", "owner_b":"air",
            "config":{"mode":"custom","interface_hmax":"2e-9"}
        })).unwrap();
        scene.study.mesh_interfaces.push(initial.clone());
        let mut mesh = mesh_for_size_field_tests();
        mesh.build_report = Some(serde_json::from_value(json!({
            "build_mode":"manual",
            "size_fields_realized":[{
                "kind":"LocalZone", "rule_id":"interface-object:body|air", "owner_object_id":"object:body",
                "hit_id":"air", "status":"applied", "params":{"SizeMin":2e-9}
            }]
        })).unwrap());
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.fem_mesh = Some(mesh.into());
            snapshot.mesh_workspace = Some(json!({
                "last_build_summary":{"mesh_generation_id":"counts-generation",
                    "source_scene_revision":scene.revision,
                    "canonical_policy_snapshot":{"mesh_interfaces":[initial]}}
            }).into());
            snapshot.scene_document = Some(scene);
        }
        let read = || get_mesh_interface_report(State(state.clone()), Path(interface.into()));
        let Json(before) = read().await.unwrap();
        assert_eq!(before.report.unwrap()["realization_status"], "applied");
        let Json(_) = replace_mesh_interface_config(
            State(state.clone()), Path(interface.into()), Json(MeshInterfaceConfigReplaceRequest {
                config: Some(json!({"mode":"custom", "interface_hmax":"1e-9"})),
                owner_a: None, owner_b: None,
            })
        ).await.unwrap();
        let Json(after) = read().await.unwrap();
        let report = after.report.unwrap();
        assert_eq!(report["config"]["interface_hmax"], "1e-9");
        assert_ne!(report["realization_status"], "applied");
        assert!(report["realization_reason"].is_string());
        assert_eq!(report["size_fields_realized"], json!([]));
    }

    #[tokio::test]
    async fn mesh_realized_size_fields_separate_object_intent_from_owner_scoped_build_counts() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mut scene = crate::router_v2::tests::sample_scene_document();
        let body = scene.objects.iter_mut().find(|object| object.id == "body").unwrap();
        body.object_mesh = Some(serde_json::from_value(json!({
            "mode":"custom", "size_fields":[
                {"kind":"LocalRule","params":{"id":"off","enabled":false}},
                {"kind":"LocalRule","params":{"id":"layers","enabled":true}}
            ]
        })).unwrap());
        let mut rows = vec![
            json!({"kind":"LocalRule","owner_object_id":"body","rule_id":"off",
                "status":"skipped","reason":"disabled"}),
            json!({"kind":"LocalZone","owner_object_id":"another","status":"applied"})
        ];
        for i in 0..9 {
            rows.push(json!({"kind":"LocalZone","owner_object_id":"body","rule_id":"layers",
                "hit_id":format!("L0:R{}/L1:R{}",i/3,i%3),
                "status": if i == 0 { "skipped" } else { "applied" }
            }));
        }
        for available in [true, false] {
            let mut mesh = mesh_for_size_field_tests();
            if available {
                mesh.build_report = Some(serde_json::from_value(json!({
                    "build_mode":"manual","size_fields_realized":rows
                })).unwrap());
            }
            {
                let mut guard = state.current_live_state.write().await;
                let snapshot = guard.as_mut().unwrap();
                snapshot.fem_mesh = Some(mesh.into());
                snapshot.mesh_workspace = Some(json!({
                    "last_build_summary":{"mesh_generation_id":"counts-generation",
                        "source_scene_revision":scene.revision}
                }).into());
                snapshot.scene_document = Some(scene.clone());
            }
            let Json(resource) = get_mesh_object_size_field(State(state.clone()), Path("body".into())).await.unwrap();
            let data = resource.size_field.unwrap();
            assert_eq!(data["size_fields"].as_array().unwrap().len(), 2);
            let summary = &data["realization_summary"];
            if available {
                assert_eq!(summary["mesh_generation_id"], "counts-generation");
                assert_eq!(summary["reported"], 10);
                assert_eq!(summary["hits"], 9);
                assert_eq!(summary["applied"], 8);
                assert_eq!(summary["skipped"], 2);
            } else {
                assert_eq!(summary["status"], "unavailable");
                assert!(summary.get("applied").is_none());
            }
        }
    }

    #[tokio::test]
    async fn mesh_realized_size_fields_require_same_generation_for_zero_count() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mut mesh = mesh_for_size_field_tests();
        mesh.build_report = Some(serde_json::from_value(json!({"build_mode":"manual"})).unwrap());
        state.current_live_state.write().await.as_mut().unwrap().fem_mesh = Some(mesh.into());
        for (generation, available) in [("older", false), ("counts-generation", true)] {
            let workspace = json!({
                "last_build_summary": {"mesh_generation_id": generation, "size_field_count": 0},
                "size_fields_realized": [{"kind":"StaleBox", "applied":true}]
            });
            state.current_live_state.write().await.as_mut().unwrap().mesh_workspace =
                Some(workspace.into());
            let Json(response) = get_mesh_realized_size_fields(State(state.clone())).await.unwrap();
            let payload = response.realized_size_fields;
            assert!(payload.fields.is_empty());
            assert_eq!(payload.source.as_deref() == Some("unavailable"), !available);
        }
    }

    #[tokio::test]
    async fn mesh_realized_size_fields_bind_interface_to_current_pair_and_generation() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mut scene = SceneDocument::default();
        scene.study.mesh_interfaces.push(SceneMeshInterface {
            interface_id: "bars|tip".into(),
            owner_a: "bars".into(),
            owner_b: "tip".into(),
            config: Default::default(),
        });
        let policy = json!({"mesh_interfaces":scene.study.mesh_interfaces});
        let fields = json!([
            {"kind":"Pair", "rule_id":"interface-bars|tip", "status":"applied",
             "owner_object_id":"bars", "hit_id":"tip", "gmsh_field_id":17},
            {"kind":"Pair", "rule_id":"interface-bars|tip", "status":"ignored",
             "owner_object_id":"other", "hit_id":"tip"},
            {"kind":"Pair", "rule_id":"interface-bars|tip", "status":"skipped",
             "owner_object_id":"bars", "hit_id":"other"},
            {"kind":"Pair", "rule_id":"interface-bars|elsewhere", "status":"requested"}
        ]);
        let mut mesh = mesh_for_size_field_tests();
        mesh.build_report = Some(serde_json::from_value(json!({
            "build_mode":"shared_domain", "size_fields_realized":fields
        })).unwrap());
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.scene_document = Some(scene);
            snapshot.fem_mesh = Some(mesh.into());
            snapshot.mesh_workspace = Some(json!({
                "last_build_summary":{"mesh_generation_id":"counts-generation","canonical_policy_snapshot":policy},
                "size_fields_realized":[{"kind":"StaleBox","applied":true}]
            }).into());
        }
        let Json(resource) = get_mesh_interface_report(
            State(state.clone()), Path("bars|tip".into())
        ).await.unwrap();
        let report = resource.report.unwrap();
        assert_eq!(report["mesh_generation_id"], "counts-generation");
        assert_eq!(report["rule_id"], "interface-bars|tip");
        assert_eq!(report["realization_status"], "applied");
        assert_eq!(report["size_fields_realized"], json!([fields[0]]));
        assert!(report["config"].is_object());

        for (generation, rows, expected) in [
            (json!("old"), fields.clone(), "unavailable"),
            (Value::Null, fields.clone(), "unavailable"),
            (json!("counts-generation"), json!([]), "not_reported"),
            (json!("counts-generation"), fields.clone(), "applied"),
        ] {
            {
                let mut guard = state.current_live_state.write().await;
                let snapshot = guard.as_mut().unwrap();
                snapshot.fem_mesh = Some(mesh_for_size_field_tests().into());
                snapshot.mesh_workspace = Some(json!({
                    "last_build_summary":{"mesh_generation_id":generation,"canonical_policy_snapshot":policy},
                    "size_fields_realized":rows
                }).into());
            }
            let Json(resource) = get_mesh_interface_report(
                State(state.clone()), Path("bars|tip".into())
            ).await.unwrap();
            let report = resource.report.unwrap();
            assert_eq!(report["realization_status"], expected);
            if expected != "applied" {
                assert_eq!(report["size_fields_realized"], json!([]));
                assert!(report["realization_reason"].is_string());
            }
        }
        let Json(missing) = get_mesh_interface_report(
            State(state), Path("missing".into())
        ).await.unwrap();
        assert!(missing.report.is_none());
    }

    #[tokio::test]
    async fn mesh_realized_size_fields_reject_concurrent_airbox_overwrite() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let session_id = {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.scene_document = Some(crate::router_v2::tests::sample_scene_document());
            snapshot.mesh_revision = 7;
            snapshot.session.session_id.clone()
        };
        let entered = Arc::new(tokio::sync::Notify::new());
        let resume = Arc::new(tokio::sync::Notify::new());
        *state.before_scene_commit_hook.lock().await = Some(crate::types::BeforeSceneCommitHook {
            target_session_id: session_id,
            entered: entered.clone(),
            resume: resume.clone(),
            fail_with_message: None,
        });
        let replace = |hmax: f64| {
            replace_mesh_universe_config(
                State(state.clone()),
                Json(serde_json::from_value(json!({
                    "expected_revision": 7,
                    "config": {"mode": "manual", "size": [4.0, 5.0, 6.0], "airbox_hmax": hmax}
                })).unwrap()),
            )
        };
        let first = tokio::spawn(replace(8.0e-9));
        tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
            .await
            .expect("first edit reached the commit boundary");
        *state.before_scene_commit_hook.lock().await = None;
        let locked = state.current_live_session_transition.try_lock().is_err();
        let (second, first) = tokio::join!(
            biased;
            replace(9.0e-9),
            async {
                resume.notify_one();
                first.await.unwrap()
            }
        );
        assert!(locked, "the revision check and commit must be atomic");
        let Json(committed) = first.unwrap();
        assert!(committed.revision > 7);
        let error = second.unwrap_err();
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
        assert_eq!(error.code.as_deref(), Some("universe_mesh_policy_stale_revision"));
        let Json(saved) = get_mesh_universe_config(State(state)).await.unwrap();
        assert_eq!(saved.revision, committed.revision);
        assert_eq!(saved.config, committed.config);
    }

    #[tokio::test]
    async fn mesh_realized_size_fields_reject_stale_and_invalid_policy_without_retiring_mesh() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.scene_document = Some(crate::router_v2::tests::sample_scene_document());
            snapshot.mesh_revision = 7;
        }
        let replace = |body: Value| {
            replace_mesh_object_config(
                State(state.clone()),
                Path("body".into()),
                Json(serde_json::from_value(body).unwrap()),
            )
        };
        let Json(committed) = replace(json!({
            "expected_revision":7, "config":{"mode":"custom", "hmax":"2e-9"}
        })).await.unwrap();
        assert!(committed.revision > 7);
        let before = {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.fem_mesh = Some(mesh_for_size_field_tests().into());
            snapshot.scene_document.clone()
        };
        let stale = replace(json!({"expected_revision":7,"config":null})).await.unwrap_err();
        assert_eq!(stale.status, axum::http::StatusCode::CONFLICT);
        assert_eq!(stale.code.as_deref(), Some("object_mesh_policy_stale_revision"));
        let invalid = replace(json!({
            "expected_revision":committed.revision,
            "config":{"size_fields":[{"kind":"LocalRule","params":false}]}
        })).await.unwrap_err();
        assert_eq!(invalid.status, axum::http::StatusCode::BAD_REQUEST);
        let snapshot = current_snapshot(&state).await.unwrap();
        assert_eq!(snapshot.mesh_revision, committed.revision);
        assert_eq!(snapshot.scene_document, before);
        assert_eq!(
            snapshot.fem_mesh.as_ref().unwrap().generation_id.as_deref(),
            Some("counts-generation")
        );
    }

    #[test]
    fn shared_domain_manifest_counts_are_global_topology_counts() {
        let mesh = mesh_for_size_field_tests();
        assert_eq!(
            mesh_topology_counts(&mesh),
            MeshTopologyCountsResource {
                node_count: 5,
                element_count: 2,
                boundary_face_count: 3,
            }
        );
    }
    #[test]
    fn bdmm_periodic_fragments_use_their_own_faces_and_shared_edge_nodes() {
        // The two triangles on each x side have distinct markers, one
        // periodic ID and a shared diagonal. The second triangle must not
        // borrow the first one's certificate, even if both have one face.
        let mut mesh = FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "split-x".into(),
            mesh_id: "split-x:1".into(),
            nodes: (0..8)
                .map(|i| [(i & 1) as f64, ((i >> 1) & 1) as f64, (i >> 2) as f64])
                .collect(),
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![
                [3, 2, 1, 5],
                [1, 2, 0, 5],
                [0, 2, 4, 5],
                [4, 2, 6, 5],
                [6, 2, 7, 5],
                [7, 2, 3, 5],
            ]),
            element_markers: vec![1; 6],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
                [0, 4, 2],
                [1, 3, 5],
                [2, 4, 6],
                [3, 7, 5],
            ]),
            boundary_markers: vec![100, 101, 102, 103],
            periodic_boundary_pairs: [100, 102]
                .into_iter()
                .map(|marker| {
                    serde_json::from_value(json!({
                        "pair_id": "x_faces", "marker_a": marker, "marker_b": marker + 1,
                        "translation": [1.0, 0.0, 0.0], "axis_hint": "x"
                    }))
                    .unwrap()
                })
                .collect(),
            periodic_node_pairs: [0, 2, 4, 6]
                .into_iter()
                .map(|node_a| fullmag_ir::MeshPeriodicNodePairIR {
                    pair_id: "x_faces".into(),
                    node_a,
                    node_b: node_a + 1,
                })
                .collect(),
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            domain_mesh_mode: Some("shared_domain".into()),
            domain_frame: None,
            generation_id: None,
            per_domain_quality: Default::default(),
            build_report: None,
        };
        let mut certificate = periodic_mesh_ir(&mesh)
            .periodic_mesh_certificate_v6()
            .unwrap();
        certificate.axis_pairs.reverse();
        let pairs = periodic_marker_pairs(&mesh, Some(&certificate));
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0].node_pairs, vec![[0, 1], [2, 3], [4, 5]]);
        assert_eq!(pairs[1].node_pairs, vec![[2, 3], [4, 5], [6, 7]]);
        for (i, pair) in pairs.iter().enumerate() {
            assert_eq!(pair.status, "valid");
            assert_eq!(pair.boundary_face_pairs.len(), 1);
            let face = &pair.boundary_face_pairs[0];
            assert_eq!(
                (face.source_marker, face.destination_marker),
                (pair.marker_a, pair.marker_b)
            );
            assert_eq!((face.face_a, face.face_b), (2 * i as u32, 2 * i as u32 + 1));
        }
        mesh.periodic_node_pairs.pop();
        assert!(periodic_mesh_ir(&mesh)
            .periodic_mesh_certificate_v6()
            .is_err());
        let incomplete = periodic_marker_pairs(&mesh, None);
        assert_eq!(incomplete[1].status, "unpaired_boundary_nodes");
        assert!(incomplete[1].boundary_face_pairs.is_empty());
    }

    #[test]
    fn periodic_pairs_etag_binds_generation_certificate_and_status() {
        let resource = MeshPeriodicPairsResource {
            revision: 7,
            schema_version: "periodic_pairs.v1".to_string(),
            status: PeriodicValidationStatus::Valid,
            status_reasons: Vec::new(),
            topology_fingerprint: Some("sha256:topology".to_string()),
            certificate_fingerprint: Some("sha256:certificate-a".to_string()),
            certificate_revision: Some(7),
            mesh_generation_id: Some("generation-a".to_string()),
            source_scene_revision: Some(7),
            pairs: vec![MeshPeriodicPairResource {
                pair_id: "x_periodic".to_string(),
                source_marker: Some("x_min".to_string()),
                destination_marker: Some("x_max".to_string()),
                marker_a: 10,
                marker_b: 11,
                expected_translation_m: Some([1.0, 0.0, 0.0]),
                paired_node_count: 1,
                node_pairs: vec![[0, 1]],
                domain_node_pair_counts: Some(MeshPeriodicDomainNodePairCountsResource {
                    magnetic: 1,
                    airbox: 0,
                }),
                mixed_domain_node_pair_count: 0,
                unpaired_source_node_count: 0,
                unpaired_destination_node_count: 0,
                unpaired_source_face_count: 0,
                unpaired_destination_face_count: 0,
                boundary_face_pairs: Vec::new(),
                max_residual_m: Some(0.0),
                rms_residual_m: Some(0.0),
                status: "valid".to_string(),
            }],
        };
        let original = periodic_pairs_etag("generation-a", &resource)
            .expect("periodic-pairs ETag should serialize");

        let mut changed_certificate = resource.clone();
        changed_certificate.certificate_fingerprint = Some("sha256:certificate-b".to_string());
        assert_ne!(
            original,
            periodic_pairs_etag("generation-a", &changed_certificate)
                .expect("changed certificate should change ETag")
        );

        let mut changed_status = resource.clone();
        changed_status.status = PeriodicValidationStatus::Stale;
        changed_status
            .status_reasons
            .push("scene revision changed".to_string());
        assert_ne!(
            original,
            periodic_pairs_etag("generation-a", &changed_status)
                .expect("changed status should change ETag")
        );
        assert_ne!(
            original,
            periodic_pairs_etag("generation-b", &resource)
                .expect("changed generation should change ETag")
        );

        let mut changed_pair = resource.clone();
        changed_pair.pairs[0].pair_id = "y_periodic".to_string();
        assert_ne!(
            original,
            periodic_pairs_etag("generation-a", &changed_pair)
                .expect("changed pair id should change ETag")
        );

        let mut changed_residual = resource;
        changed_residual.pairs[0].max_residual_m = Some(1.0e-12);
        assert_ne!(
            original,
            periodic_pairs_etag("generation-a", &changed_residual)
                .expect("changed residual should change ETag")
        );
    }

    #[test]
    fn canonical_json_is_independent_of_object_insertion_order() {
        let mut first = serde_json::Map::new();
        first.insert("z".to_string(), json!(1));
        first.insert("a".to_string(), json!({"y": 2, "b": 3}));
        let mut second = serde_json::Map::new();
        second.insert("a".to_string(), json!({"b": 3, "y": 2}));
        second.insert("z".to_string(), json!(1));
        assert_eq!(
            canonical_json(&Value::Object(first)),
            canonical_json(&Value::Object(second))
        );
    }

    #[test]
    fn subset_part_mesh_uses_explicit_node_indices_for_shared_airbox_nodes() {
        let mesh = FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "shared".to_string(),
            mesh_id: "shared:1".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, -1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 1, 2, 4]]),
            element_markers: vec![1, 0],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 3], [0, 1, 4]]),
            boundary_markers: vec![10, 99],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: vec![FemMeshPartPayload {
                id: "part:__air__".to_string(),
                label: "Airbox".to_string(),
                role: "air".to_string(),
                object_id: None,
                geometry_id: None,
                material_id: None,
                element_start: 1,
                element_count: 1,
                boundary_face_start: 1,
                boundary_face_count: 1,
                boundary_face_indices: Vec::new(),
                node_start: 4,
                node_count: 4,
                node_indices: vec![0, 1, 2, 4],
                facet_global_ordinals: Vec::new(),
                bounds_min: None,
                bounds_max: None,
            }],
            domain_mesh_mode: Some("shared_domain_mesh_with_air".to_string()),
            domain_frame: None,
            generation_id: None,
            per_domain_quality: HashMap::new(),
            build_report: None,
        };

        let part_mesh = subset_part_mesh(&mesh, "part:__air__")
            .expect("valid part topology")
            .expect("part topology should remap");

        assert_eq!(part_mesh.nodes.len(), 4);
        assert_eq!(
            part_mesh.require_tet4_elements().unwrap(),
            vec![[0, 1, 2, 3]]
        );
        assert_eq!(part_mesh.element_markers, vec![0]);
        assert_eq!(
            part_mesh.require_tri3_boundary_faces().unwrap(),
            vec![[0, 1, 3]]
        );
        assert_eq!(part_mesh.mesh_parts[0].node_count, 4);

        let mut owned = mesh.clone();
        let mut first = owned.mesh_parts[0].clone();
        first.role = "magnetic_object".into();
        first.object_id = Some("waveguide".into());
        first.element_start = 0;
        first.node_indices = vec![0, 1, 2, 3];
        first.boundary_face_start = 0;
        let mut second = first.clone();
        second.element_start = 1;
        second.node_indices = vec![0, 1, 2, 4];
        second.boundary_face_start = 1;
        owned.mesh_parts = vec![first, second];
        let union = subset_object_mesh(&owned, "waveguide").unwrap().unwrap();
        assert_eq!(union.nodes.len(), 5);
        assert_eq!(union.cells.global_ordinals, vec![0, 1]);
        assert_eq!(union.element_markers, vec![1, 0]);
        assert_eq!(union.facets.len(), 2);
        assert_eq!(mesh_size_statistics(&union, None).unwrap()["element_count"], 2);
    }

    #[test]
    fn subset_part_mesh_rejects_truncated_cell_mesh_parts() {
        let mesh = FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "shared".to_string(),
            mesh_id: "shared:1".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, -1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR {
                types: vec![fullmag_ir::FemCellTypeIR::Tet4; 2],
                offsets: vec![0, 4, 8],
                nodes: vec![0, 1, 2, 3, 0, 1, 2, 4],
                global_ordinals: vec![0, 1],
                mesh_parts: vec![fullmag_ir::FemCellMeshPartIR::Magnetic],
            },
            element_markers: vec![1, 0],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 3], [0, 1, 4]]),
            boundary_markers: vec![10, 99],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: vec![FemMeshPartPayload {
                id: "part:__air__".to_string(),
                label: "Airbox".to_string(),
                role: "air".to_string(),
                object_id: None,
                geometry_id: None,
                material_id: None,
                element_start: 1,
                element_count: 1,
                boundary_face_start: 1,
                boundary_face_count: 1,
                boundary_face_indices: Vec::new(),
                node_start: 4,
                node_count: 4,
                node_indices: vec![0, 1, 2, 4],
                facet_global_ordinals: Vec::new(),
                bounds_min: None,
                bounds_max: None,
            }],
            domain_mesh_mode: Some("shared_domain_mesh_with_air".to_string()),
            domain_frame: None,
            generation_id: None,
            per_domain_quality: HashMap::new(),
            build_report: None,
        };

        let error = subset_part_mesh(&mesh, "part:__air__")
            .expect_err("truncated cell mesh parts must fail closed");

        assert!(error.contains("cell mesh parts length 1 does not match cell count 2"));
    }

    #[test]
    fn subset_part_mesh_resolves_canonical_facet_ids() {
        let mesh = FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "shared".to_string(),
            mesh_id: "shared:1".to_string(),
            nodes: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            cells: fullmag_ir::FemConnectivityIR::empty(),
            element_markers: Vec::new(),
            facets: fullmag_ir::FemFacetConnectivityIR {
                types: vec![fullmag_ir::FemFacetTypeIR::Tri3],
                roles: vec![fullmag_ir::FemFacetRoleIR::MaterialInterface],
                offsets: vec![0, 3],
                nodes: vec![0, 1, 2],
                global_ordinals: vec![0],
            },
            boundary_markers: vec![1],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: vec![FemMeshPartPayload {
                id: "part:interface:0:1".to_string(),
                label: "Air ↔ body".to_string(),
                role: "interface".to_string(),
                object_id: None,
                geometry_id: None,
                material_id: None,
                element_start: 0,
                element_count: 0,
                boundary_face_start: 0,
                boundary_face_count: 0,
                boundary_face_indices: Vec::new(),
                node_start: 0,
                node_count: 0,
                node_indices: vec![0, 1, 2],
                facet_global_ordinals: vec![0],
                bounds_min: None,
                bounds_max: None,
            }],
            domain_mesh_mode: Some("shared_domain_mesh_with_air".to_string()),
            domain_frame: None,
            generation_id: None,
            per_domain_quality: HashMap::new(),
            build_report: None,
        };

        let part_mesh = subset_part_mesh(&mesh, "part:interface:0:1")
            .expect("valid part topology")
            .expect("interface topology should remap surface faces");

        assert_eq!(part_mesh.nodes.len(), 3);
        assert_eq!(
            part_mesh.require_tri3_boundary_faces().unwrap(),
            vec![[0, 1, 2]]
        );
        assert_eq!(part_mesh.mesh_parts[0].facet_global_ordinals, vec![0]);
    }

    #[test]
    fn subset_object_mesh_fallback_remaps_segment_elements_with_shared_nodes() {
        let mesh = FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "shared".to_string(),
            mesh_id: "shared:1".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, -1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 4]]),
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 4]]),
            boundary_markers: vec![10],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: vec![FemMeshObjectSegment {
                object_id: "body".to_string(),
                geometry_id: Some("body_geom".to_string()),
                node_start: 4,
                node_count: 1,
                element_start: 0,
                element_count: 1,
                boundary_face_start: 0,
                boundary_face_count: 1,
            }],
            mesh_parts: Vec::new(),
            domain_mesh_mode: Some("shared_domain_mesh_with_air".to_string()),
            domain_frame: None,
            generation_id: None,
            per_domain_quality: HashMap::new(),
            build_report: None,
        };

        let object_mesh = subset_object_mesh(&mesh, "body")
            .expect("valid object topology")
            .expect("object topology should remap");

        assert_eq!(object_mesh.nodes.len(), 4);
        assert_eq!(
            object_mesh.require_tet4_elements().unwrap(),
            vec![[0, 1, 2, 3]]
        );
        assert_eq!(
            object_mesh.require_tri3_boundary_faces().unwrap(),
            vec![[0, 1, 3]]
        );
        assert_eq!(object_mesh.object_segments[0].node_count, 4);
    }

    #[tokio::test]
    async fn cancel_mesh_active_build_route_is_mounted_and_documented_for_current_and_explicit_sessions() {
        use axum::body::Body;
        use axum::http::{Method, Request};
        use tower::ServiceExt;

        let openapi = crate::openapi_v2::openapi_json();
        assert!(
            openapi["paths"]["/v2/sessions/current/meshing/builds/current/cancel"]["post"]
                .is_object(),
            "OpenAPI must document POST /v2/sessions/current/meshing/builds/current/cancel"
        );
        assert!(
            openapi["paths"]["/v2/sessions/{session_id}/meshing/builds/current/cancel"]["post"]
                .is_object(),
            "OpenAPI must document POST /v2/sessions/{{session_id}}/meshing/builds/current/cancel"
        );

        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let session_id = state
            .current_live_state
            .read()
            .await
            .as_ref()
            .expect("live session should exist")
            .session
            .session_id
            .clone();
        state.register_or_rekey_live_session(
            None,
            session_id.clone(),
            state.bound_session.clone(),
            true,
        );
        let app = crate::router_v2::build_v2_app(state);

        for uri in [
            "/v2/sessions/current/meshing/builds/current/cancel".to_string(),
            format!("/v2/sessions/{session_id}/meshing/builds/current/cancel"),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri(&uri)
                        .header("content-type", "application/json")
                        .body(Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::CONFLICT,
                "POST {uri} without an active mesh build should return 409 Conflict"
            );
        }
    }

    #[test]
    fn histogram_samples_and_cross_section_support_mixed_prism_hex_and_tet4() {
        let mixed_mesh = FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "mixed_hex_prism_tet4".into(),
            mesh_id: "mixed:1".into(),
            nodes: vec![
                // Unit cube 0..8 (Hex8 + Prism6)
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 1.0],
                [1.0, 1.0, 1.0],
                [0.0, 1.0, 1.0],
                // Tet4 nodes translated to x in [2, 3]
                [2.0, 0.0, 0.0],
                [3.0, 0.0, 0.0],
                [2.0, 1.0, 0.0],
                [2.0, 0.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR {
                types: vec![
                    fullmag_ir::FemCellTypeIR::Hex8,
                    fullmag_ir::FemCellTypeIR::Prism6,
                    fullmag_ir::FemCellTypeIR::Tet4,
                ],
                offsets: vec![0, 8, 14, 18],
                nodes: vec![
                    0, 1, 2, 3, 4, 5, 6, 7, // Hex8
                    0, 1, 2, 4, 5, 6, // Prism6
                    8, 9, 10, 11, // Tet4
                ],
                global_ordinals: vec![0, 1, 2],
                mesh_parts: Vec::new(),
            },
            element_markers: vec![1, 1, 2],
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            domain_mesh_mode: None,
            domain_frame: None,
            generation_id: Some("gen-mixed-linear".into()),
            per_domain_quality: HashMap::new(),
            build_report: None,
        };

        for metric in [
            MeshHistogramMetric::CharacteristicSize,
            MeshHistogramMetric::Volume,
            MeshHistogramMetric::EdgeLength,
            MeshHistogramMetric::Skewness,
            MeshHistogramMetric::AspectRatio,
        ] {
            let samples = mesh_histogram_samples(&mixed_mesh, &[0, 1, 2], metric, &[])
                .expect("histogram samples must succeed on Hex8 + Prism6 + Tet4");
            assert!(
                samples.iter().any(|s| s.element_index == 0)
                    && samples.iter().any(|s| s.element_index == 1)
                    && samples.iter().any(|s| s.element_index == 2),
                "all 3 cell families must yield finite {} samples",
                metric.as_str()
            );
        }

        let (sub_tets, sub_markers, parent_ordinals) =
            cross_section_tetrahedral_decomposition(&mixed_mesh, "cross-section")
                .expect("cross-section decomposition must support Hex8 + Prism6 + Tet4");
        assert_eq!(sub_tets.len(), 5 + 3 + 1);
        assert_eq!(sub_markers.len(), 9);
        assert_eq!(parent_ordinals, vec![0, 0, 0, 0, 0, 1, 1, 1, 2]);

        let resolved = resolve_slice_query(
            &FieldSliceQuery {
                plane: crate::field_slice::SlicePlane::Xy,
                component: None,
                cut_world: None,
                cut_norm: Some(0.5),
                x_size: None,
                y_size: None,
                max_points: None,
                include_arrows: None,
                arrow_every: None,
                max_arrows: None,
            },
            1,
        )
        .unwrap();
        let mut overlay = collect_fem_slice_overlay(
            FemSliceOverlayInput {
                nodes: &mixed_mesh.nodes,
                elements: &sub_tets,
                element_markers: &sub_markers,
            },
            &resolved,
        )
        .expect("slice overlay must succeed on decomposed mixed linear mesh");
        remap_overlay_parent_elements(&mut overlay, &parent_ordinals);
        assert!(!overlay.polygons.is_empty());
        assert!(overlay.polygons.iter().all(|p| p.parent_element_id <= 2));
    }

    #[tokio::test]
    async fn estimate_airbox_abort_cancels_helper_and_releases_pilot_semaphore() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let expected_revision = {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("live snapshot");
            let mut scene: fullmag_authoring::SceneDocument = serde_json::from_value(json!({
                "version": "scene.v2",
                "revision": 3,
                "study": {
                    "requested_backend": "fem",
                    "requested_device": "cpu",
                    "demag_enabled": true,
                    "demag_realization": "poisson_open",
                    "shared_domain_mesh": { "hmax": "12e-9", "order": 1 }
                },
                "materials": [{
                    "id": "m1",
                    "name": "Py",
                    "properties": { "Ms": 800e3, "Aex": 13e-12, "alpha": 0.5 }
                }],
                "magnetization_assets": [{
                    "id": "mag1",
                    "name": "UniformX",
                    "kind": "uniform",
                    "direction": [1.0, 0.0, 0.0]
                }],
                "objects": [{
                    "id": "box1",
                    "name": "Box1",
                    "role": "magnet",
                    "material_ref": "m1",
                    "magnetization_ref": "mag1",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": { "size": [60e-9, 40e-9, 10e-9] }
                    }
                }]
            }))
            .unwrap();
            scene.revision = 3;
            snapshot.scene_document = Some(scene);
            3u64
        };

        let task_state = Arc::clone(&state);
        let handle = tokio::spawn(async move {
            estimate_mesh_airbox(
                State(task_state),
                Json(MeshAirboxEstimateRequest {
                    expected_scene_revision: expected_revision,
                    include_mesh_proposal: true,
                }),
            )
            .await
        });

        // Wait briefly for the request to acquire AIRBOX_PILOT and spawn the helper.
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        handle.abort();
        let _ = handle.await;

        // Wait up to 3s for the cancelled blocking task to reap the subprocess and release AIRBOX_PILOT.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while AIRBOX_PILOT.available_permits() == 0 && std::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert_eq!(
            AIRBOX_PILOT.available_permits(),
            1,
            "aborting estimate_mesh_airbox must cancel the Python helper and release AIRBOX_PILOT without leaking a 429 lock"
        );
    }

    #[test]
    fn replace_mesh_object_config_preserves_boundary_layer_fields_and_selectors() {
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("live snapshot");
            let scene: fullmag_authoring::SceneDocument = serde_json::from_value(json!({
                "version": "scene.v2",
                "objects": [{
                    "id": "film-1",
                    "name": "Film",
                    "role": "magnet",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": { "size": [100e-9, 80e-9, 10e-9] }
                    },
                    "material_ref": ""
                }]
            }))
            .unwrap();
            snapshot.scene_document = Some(scene);
        }

        let payload = json!({
            "mode": "custom",
            "hmax": "8e-9",
            "boundary_layer_thickness": "2e-9",
            "boundary_layer_count": 3,
            "boundary_layer_stretching": 1.25,
            "boundary_layer_target_surface_selectors": [{"kind": "z_max"}],
            "boundary_layer_target_surface_tags": [4, 6],
            "boundary_layer_target_curve_selectors": [{"kind": "outer_rim"}],
            "boundary_layer_target_curve_tags": [12]
        });
        let req = MeshObjectConfigReplaceRequest {
            expected_revision: None,
            expected_scene_revision: None,
            config: Some(
                payload
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            ),
        };
        let Json(replaced) =
            replace_mesh_object_config(State(Arc::clone(&state)), Path("film-1".into()), Json(req))
                .await
                .expect("replace_mesh_object_config must preserve boundary_layer_* fields");
        let cfg = replaced.config.expect("config must be present");
        assert_eq!(cfg.get("boundary_layer_thickness"), Some(&json!("2e-9")));
        assert_eq!(cfg.get("boundary_layer_count"), Some(&json!(3)));
        assert_eq!(cfg.get("boundary_layer_stretching"), Some(&json!(1.25)));
        assert_eq!(
            cfg.get("boundary_layer_target_surface_selectors"),
            Some(&json!([{"kind": "z_max"}]))
        );
        assert_eq!(
            cfg.get("boundary_layer_target_surface_tags"),
            Some(&json!([4, 6]))
        );
        assert_eq!(
            cfg.get("boundary_layer_target_curve_selectors"),
            Some(&json!([{"kind": "outer_rim"}]))
        );
        assert_eq!(
            cfg.get("boundary_layer_target_curve_tags"),
            Some(&json!([12]))
        );

        let Json(fetched) = get_mesh_object_config(State(state), Path("film-1".into()))
            .await
            .expect("get_mesh_object_config must round-trip boundary_layer_* fields");
        assert_eq!(
            fetched
                .config
                .as_ref()
                .and_then(|c| c.get("boundary_layer_count")),
            Some(&json!(3))
        );
                });
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[tokio::test]
    async fn manifest_validates_for_scene_revision_when_only_execution_device_changes() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("live snapshot");
            let mut scene: fullmag_authoring::SceneDocument = serde_json::from_value(json!({
                "version": "scene.v2",
                "study": {
                    "requested_backend": "fem",
                    "requested_device": "gpu",
                    "shared_domain_mesh": { "hmax": "10e-9", "order": 1 }
                },
                "objects": [{
                    "id": "slab-1",
                    "name": "Slab",
                    "role": "magnet",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": { "size": [80e-9, 40e-9, 10e-9] }
                    },
                    "material_ref": ""
                }]
            }))
            .unwrap();
            scene.revision = 5;
            let authored_sha =
                fullmag_session::canonical_json_sha256(&crate::scene_mesh_signature(&scene));
            let mut mesh = fullmag_ir::MeshIR::default();
            mesh.mesh_name = "shared_domain".into();
            mesh.nodes = vec![
                [0.0, 0.0, 0.0],
                [1e-8, 0.0, 0.0],
                [0.0, 1e-8, 0.0],
                [0.0, 0.0, 1e-8],
            ];
            mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
            mesh.element_markers = vec![1];
            let fem_mesh = fullmag_runner::FemMeshPayload::from_geometry_only_domain_mesh(
                &mesh,
                &[],
                &[],
                None,
            );
            snapshot.fem_mesh = Some(fem_mesh.into());
            snapshot.mesh_revision = 2;
            // Simulate post-solve accepted read-model mesh_workspace carrying authored_mesh_input_sha256.
            snapshot.mesh_workspace = Some(
                json!({
                    "schema_version": crate::live_scene_preparation::LIVE_SCENE_PREPARATION_READ_MODEL_SCHEMA,
                    "status": "completed",
                    "source_scene_revision": 5,
                    "active_build": null,
                    "last_build_error": null,
                    "authored_mesh_input_sha256": authored_sha,
                    "last_build_summary": {
                        "status": "completed",
                        "source_scene_revision": 5
                    }
                })
                .into(),
            );
            // Switch execution device from GPU -> CPU (bumps scene.revision to 6, leaves geometry/mesh identical).
            scene.study.requested_device = "cpu".into();
            scene.revision = 6;
            snapshot.scene_document = Some(scene);
        }

        let response = get_mesh_shared_domain_manifest(State(state), HeaderMap::new())
            .await
            .expect("manifest should succeed");
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let manifest: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(manifest["source_scene_revision"], json!(5));
        assert_eq!(
            manifest["validated_for_scene_revision"],
            json!(6),
            "switching execution Device GPU -> CPU must keep validated_for_scene_revision aligned to current scene revision"
        );
    }

    #[tokio::test]
    async fn fresh_fem_session_publishes_swept_hex_and_prism_capabilities_before_first_solve() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("live snapshot");
            snapshot.capabilities = None;
            snapshot.session.requested_backend = "fem".into();
            snapshot.session.resolved_backend = Some("fem".into());
            snapshot.session.requested_device = "gpu".into();
            snapshot.mesh_workspace = Some(json!({"status": "idle"}).into());
        }
        let Json(caps) = get_mesh_capabilities(State(state))
            .await
            .expect("mesh capabilities must succeed on fresh FEM session");
        let matrix = caps
            .mesh_capabilities
            .expect("fresh FEM session must publish capability matrix before first solve");
        assert!(matrix.swept_prism.is_some(), "fresh FEM session must advertise mesh.swept.prism");
        assert!(matrix.mixed_p1.is_some(), "fresh FEM session must advertise mesh.topology.mixed_p1");
        assert!(matrix.exact_layer_count.is_some(), "fresh FEM session must advertise mesh.exact_layer_count");
        assert!(
            matrix.additional.contains_key("mesh.swept.hex"),
            "fresh FEM session must advertise mesh.swept.hex before first solve: {:?}",
            matrix.additional.keys().collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn swept_hex_manifest_exposes_element_counts_provenance_and_conformal_part_region_id() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("live snapshot");
            let scene: fullmag_authoring::SceneDocument = serde_json::from_value(json!({
                "version": "scene.v2",
                "study": { "requested_backend": "fem", "requested_device": "cpu" },
                "objects": [{
                    "id": "slab-1",
                    "name": "Slab",
                    "role": "magnet",
                    "geometry": { "geometry_kind": "Box", "geometry_params": { "size": [100e-9, 80e-9, 16e-9] } },
                    "material_ref": "",
                    "regions": [{
                        "region_id": "inner_core",
                        "name": "inner_core",
                        "enabled": true,
                        "shape": { "kind": "box", "center": [0.0, 0.0, 0.0], "size": [40e-9, 40e-9, 16e-9] }
                    }]
                }]
            }))
            .unwrap();
            let mut mesh = fullmag_ir::MeshIR::default();
            mesh.mesh_name = "shared_domain".into();
            mesh.nodes = vec![
                [0.0, 0.0, 0.0], [1e-8, 0.0, 0.0], [1e-8, 1e-8, 0.0], [0.0, 1e-8, 0.0],
                [0.0, 0.0, 1e-8], [1e-8, 0.0, 1e-8], [1e-8, 1e-8, 1e-8], [0.0, 1e-8, 1e-8],
                [0.5e-8, 0.5e-8, 2e-8],
            ];
            mesh.cells = fullmag_ir::FemConnectivityIR {
                types: vec![
                    fullmag_ir::FemCellTypeIR::Hex8,
                    fullmag_ir::FemCellTypeIR::Pyramid5,
                ],
                offsets: vec![0, 8, 13],
                nodes: vec![0, 1, 2, 3, 4, 5, 6, 7, 4, 5, 6, 7, 8],
                global_ordinals: vec![0, 1],
                mesh_parts: vec![],
            };
            mesh.element_markers = vec![2, 0];
            let mut build_report: fullmag_ir::FemSharedDomainBuildReportIR = serde_json::from_value(json!({
                "build_mode": "swept_hex_mixed_shared_domain",
                "degraded": false,
                "operation_statuses": [{
                    "kind": "swept_prism",
                    "scope": "slab-1",
                    "requested": true,
                    "status": "applied",
                    "requested_method": "swept_hex",
                    "actual_method": "swept_hex",
                    "details": {
                        "through_thickness_elements": 2,
                        "requested_sweep_direction": "z",
                        "resolved_sweep_direction": "z"
                    }
                }]
            }))
            .unwrap();
            build_report.degraded = false;
            let mut fem_mesh = fullmag_runner::FemMeshPayload::from_geometry_only_domain_mesh(
                &mesh,
                &[],
                &[],
                Some(build_report),
            );
            fem_mesh.mesh_parts = vec![
                FemMeshPartPayload {
                    id: "slab-1:r1".into(),
                    label: "slab-1:r1".into(),
                    role: "magnetic_object".into(),
                    object_id: Some("slab-1".into()),
                    geometry_id: Some("slab-1:inner_core".into()),
                    material_id: None,
                    element_start: 0,
                    element_count: 1,
                    boundary_face_start: 0,
                    boundary_face_count: 0,
                    boundary_face_indices: vec![],
                    facet_global_ordinals: vec![],
                    node_start: 0,
                    node_count: 8,
                    node_indices: vec![0, 1, 2, 3, 4, 5, 6, 7],
                    bounds_min: None,
                    bounds_max: None,
                },
                FemMeshPartPayload {
                    id: "airbox".into(),
                    label: "Airbox".into(),
                    role: "air".into(),
                    object_id: None,
                    geometry_id: None,
                    material_id: None,
                    element_start: 1,
                    element_count: 1,
                    boundary_face_start: 0,
                    boundary_face_count: 0,
                    boundary_face_indices: vec![],
                    facet_global_ordinals: vec![],
                    node_start: 4,
                    node_count: 5,
                    node_indices: vec![4, 5, 6, 7, 8],
                    bounds_min: None,
                    bounds_max: None,
                },
            ];
            snapshot.fem_mesh = Some(fem_mesh.into());
            snapshot.scene_document = Some(scene);
            snapshot.mesh_revision = 3;
        }
        let response = get_mesh_shared_domain_manifest(State(state), HeaderMap::new())
            .await
            .expect("manifest should succeed");
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let manifest: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(manifest["element_counts_by_type"]["hex8"], json!(1));
        assert_eq!(manifest["element_counts_by_type"]["pyramid5"], json!(1));
        assert_eq!(
            manifest["mixed_topology_provenance"]["requested_topology"],
            json!("swept_hex")
        );
        assert_eq!(
            manifest["mixed_topology_provenance"]["resolved_topology"],
            json!("mixed_hex_pyramid_tet")
        );
        assert_eq!(manifest["mesh_parts"][0]["region_id"], json!("inner_core"));
        assert_eq!(manifest["mesh_parts"][0]["element_counts_by_type"]["hex8"], json!(1));
        assert_eq!(manifest["mesh_parts"][1]["element_counts_by_type"]["pyramid5"], json!(1));
    }

    #[tokio::test]
    async fn post_solve_device_switch_with_copied_geometry_input_binding_keeps_mesh_current() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("live snapshot");
            let mut scene: fullmag_authoring::SceneDocument = serde_json::from_value(json!({
                "version": "scene.v2",
                "study": {
                    "requested_backend": "fem",
                    "requested_device": "gpu",
                    "shared_domain_mesh": { "hmax": "10e-9", "order": 1 }
                },
                "objects": [{
                    "id": "bucky-1",
                    "name": "Bucky",
                    "role": "magnet",
                    "geometry": { "geometry_kind": "Box", "geometry_params": { "size": [80e-9, 40e-9, 10e-9] } },
                    "material_ref": ""
                }]
            }))
            .unwrap();
            scene.revision = 25;
            let authored_sha =
                fullmag_session::canonical_json_sha256(&crate::scene_mesh_signature(&scene));
            let mut mesh = fullmag_ir::MeshIR::default();
            mesh.mesh_name = "shared_domain".into();
            mesh.nodes = vec![[0.0, 0.0, 0.0], [1e-8, 0.0, 0.0], [0.0, 1e-8, 0.0], [0.0, 0.0, 1e-8]];
            mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
            mesh.element_markers = vec![1];
            let fem_mesh = fullmag_runner::FemMeshPayload::from_geometry_only_domain_mesh(&mesh, &[], &[], None);
            snapshot.fem_mesh = Some(fem_mesh.into());
            snapshot.mesh_revision = 4;
            // Reproduces exact post-solve workspace state: schema_version is
            // LIVE_SCENE_PREPARATION_READ_MODEL_SCHEMA AND geometry_input_binding
            // was copied over from the prior manual Build Mesh (without source_kind).
            snapshot.mesh_workspace = Some(
                json!({
                    "schema_version": crate::live_scene_preparation::LIVE_SCENE_PREPARATION_READ_MODEL_SCHEMA,
                    "status": "completed",
                    "source_scene_revision": 25,
                    "active_build": null,
                    "last_build_error": null,
                    "authored_mesh_input_sha256": authored_sha,
                    "geometry_input_binding": {
                        "schema_version": "fullmag.geometry_mesh_input_binding.v1",
                        "input_sha256": "prior-manual-build-sha",
                        "mesh_id": "shared_domain",
                        "generation_id": "gen-old",
                        "topology_fingerprint": "fp-old"
                    },
                    "last_build_summary": { "status": "completed", "source_scene_revision": 25 }
                })
                .into(),
            );
            scene.study.requested_device = "cpu".into();
            scene.revision = 26;
            snapshot.scene_document = Some(scene.clone());
            assert!(
                shared_domain_mesh_is_current(snapshot, &scene),
                "copied geometry_input_binding on post-solve workspace must not short-circuit authored_mesh_input_sha256 currency check"
            );
        }
        let response = get_mesh_shared_domain_manifest(State(state), HeaderMap::new())
            .await
            .expect("manifest should succeed");
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let manifest: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(manifest["validated_for_scene_revision"], json!(26));
    }

    #[test]
    fn replace_mesh_object_config_accepts_numeric_boundary_layer_thickness_and_sizing_floats() {
        let handle = std::thread::Builder::new()
            .name("h9a-numeric-mesh-policy".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("runtime");
                rt.block_on(async {
                    let state = crate::router_v2::tests::test_app_state_with_live_session().await;
                    let object_id = "bucky-h9a";
                    {
                        let mut guard = state.current_live_state.write().await;
                        let snapshot = guard.as_mut().expect("live snapshot");
                        let scene: SceneDocument = serde_json::from_value(json!({
                            "version": "scene.v2",
                            "study": {
                                "requested_backend": "fem",
                                "requested_device": "cpu",
                                "shared_domain_mesh": { "hmax": "22e-9", "order": 1 }
                            },
                            "objects": [{
                                "id": object_id,
                                "name": "mini_buckyball_csg",
                                "role": "magnet",
                                "geometry": {
                                    "geometry_kind": "Box",
                                    "geometry_params": { "size": [80e-9, 80e-9, 80e-9] }
                                },
                                "material_ref": ""
                            }]
                        }))
                        .unwrap();
                        snapshot.scene_document = Some(scene);
                    }
                    // Payload mirrors ObjectMeshPolicyPanelModel.ts sending numeric JSON floats.
                    let payload: MeshObjectConfigReplaceRequest = serde_json::from_value(json!({
                        "config": {
                            "mode": "custom",
                            "hmax": 18e-9,
                            "hmin": 5e-9,
                            "curvature_factor": 0.4,
                            "growth_rate": 1.3,
                            "transition_distance": 15e-9,
                            "boundary_layer_count": 3,
                            "boundary_layer_thickness": 4e-9,
                            "boundary_layer_stretching": 1.25,
                            "boundary_layer_target_surface_selectors": [
                                {"kind": "nearest_surface_to_point", "point": [4e-8, 0.0, 0.0]}
                            ]
                        }
                    }))
                    .expect("numeric boundary_layer_thickness and sizing floats must deserialize cleanly");
                    let Json(res) = replace_mesh_object_config(
                        State(Arc::clone(&state)),
                        Path(object_id.to_string()),
                        Json(payload),
                    )
                    .await
                    .expect("PUT /meshing/policies/objects must accept numeric boundary_layer_thickness");
                    let cfg = res.config.as_ref().expect("persisted object mesh config");
                    assert_eq!(cfg.get("boundary_layer_count"), Some(&json!(3)));
                    let thickness_str = cfg
                        .get("boundary_layer_thickness")
                        .and_then(Value::as_str)
                        .expect("boundary_layer_thickness must round-trip as canonical string");
                    let thickness_val: f64 = thickness_str
                        .parse()
                        .expect("boundary_layer_thickness string must parse as f64");
                    assert!((thickness_val - 4e-9).abs() < 1e-18);
                    assert_eq!(
                        cfg.get("boundary_layer_target_surface_selectors")
                            .and_then(|v| v.get(0))
                            .and_then(|v| v.get("kind")),
                        Some(&json!("nearest_surface_to_point"))
                    );
                });
            })
            .expect("spawn test thread");
        handle.join().expect("h9a test thread panicked");
    }

    #[tokio::test]
    async fn mo6_derive_mesh_quality_gates_emits_pending_when_no_mesh_exists() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let guard = state.current_live_state.read().await;
        let mut snapshot = guard.as_ref().expect("live snapshot").clone();
        snapshot.fem_mesh = None;
        let gates = derive_mesh_quality_gates(&snapshot, &json!({}));
        assert_eq!(gates["status"], json!("pending"));
        let checks = gates["checks"].as_array().expect("checks array");
        assert!(!checks.is_empty());
        for check in checks {
            assert_eq!(
                check["status"],
                json!("pending"),
                "missing mesh quality check must report 'pending', never 'unknown': {check}"
            );
        }
    }

    #[tokio::test]
    async fn mo1_mo2_multi_object_mixed_manifest_populates_provenance_and_counts() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("live snapshot");
            let mut mesh = fullmag_ir::MeshIR::default();
            mesh.mesh_name = "shared_domain".into();
            mesh.nodes = vec![
                [0.0, 0.0, 0.0],
                [1e-8, 0.0, 0.0],
                [1e-8, 1e-8, 0.0],
                [0.0, 1e-8, 0.0],
                [0.0, 0.0, 1e-8],
                [1e-8, 0.0, 1e-8],
                [1e-8, 1e-8, 1e-8],
                [0.0, 1e-8, 1e-8],
                [0.5e-8, 0.5e-8, 2e-8],
            ];
            mesh.cells = fullmag_ir::FemConnectivityIR {
                types: vec![
                    fullmag_ir::FemCellTypeIR::Hex8,
                    fullmag_ir::FemCellTypeIR::Pyramid5,
                    fullmag_ir::FemCellTypeIR::Tet4,
                ],
                offsets: vec![0, 8, 13, 17],
                nodes: vec![
                    0, 1, 2, 3, 4, 5, 6, 7,
                    4, 5, 6, 7, 8,
                    0, 1, 2, 8,
                ],
                global_ordinals: vec![0, 1, 2],
                mesh_parts: vec![
                    fullmag_ir::FemCellMeshPartIR::Magnetic,
                    fullmag_ir::FemCellMeshPartIR::FarAir,
                    fullmag_ir::FemCellMeshPartIR::Magnetic,
                ],
            };
            mesh.element_markers = vec![1, 0, 2];
            let build_report: fullmag_ir::FemSharedDomainBuildReportIR = serde_json::from_value(
                json!({
                    "build_mode": "conformal_occ_multi_object_mixed",
                    "degraded": false,
                    "fallbacks_triggered": []
                }),
            )
            .unwrap();
            let mut fem_mesh = fullmag_runner::FemMeshPayload::from_geometry_only_domain_mesh(
                &mesh,
                &[],
                &[],
                Some(build_report),
            );
            fem_mesh.mesh_parts = vec![
                FemMeshPartPayload {
                    id: "bot-hex".into(),
                    label: "bot_hex".into(),
                    role: "magnetic_object".into(),
                    object_id: Some("bot-hex".into()),
                    geometry_id: Some("bot-hex".into()),
                    material_id: None,
                    element_start: 0,
                    element_count: 1,
                    boundary_face_start: 0,
                    boundary_face_count: 0,
                    boundary_face_indices: vec![],
                    facet_global_ordinals: vec![],
                    node_start: 0,
                    node_count: 8,
                    node_indices: vec![0, 1, 2, 3, 4, 5, 6, 7],
                    bounds_min: None,
                    bounds_max: None,
                },
                FemMeshPartPayload {
                    id: "top-tet".into(),
                    label: "top_tet".into(),
                    role: "magnetic_object".into(),
                    object_id: Some("top-tet".into()),
                    geometry_id: Some("top-tet".into()),
                    material_id: None,
                    element_start: 2,
                    element_count: 1,
                    boundary_face_start: 0,
                    boundary_face_count: 0,
                    boundary_face_indices: vec![],
                    facet_global_ordinals: vec![],
                    node_start: 0,
                    node_count: 4,
                    node_indices: vec![0, 1, 2, 8],
                    bounds_min: None,
                    bounds_max: None,
                },
            ];
            snapshot.fem_mesh = Some(fem_mesh.into());
            snapshot.mesh_revision = 5;
        }
        let response = get_mesh_shared_domain_manifest(State(state), HeaderMap::new())
            .await
            .expect("manifest should succeed");
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let manifest: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(manifest["element_counts_by_type"]["hex8"], json!(1));
        assert_eq!(manifest["element_counts_by_type"]["pyramid5"], json!(1));
        assert_eq!(manifest["element_counts_by_type"]["tet4"], json!(1));
        assert_eq!(
            manifest["mixed_topology_provenance"]["requested_topology"],
            json!("multi_object_mixed")
        );
        assert_eq!(
            manifest["mixed_topology_provenance"]["resolved_topology"],
            json!("mixed_hex_pyramid_tet")
        );
        assert_eq!(manifest["mesh_parts"][0]["element_counts_by_type"]["hex8"], json!(1));
        assert_eq!(manifest["mesh_parts"][1]["element_counts_by_type"]["tet4"], json!(1));
    }
}
