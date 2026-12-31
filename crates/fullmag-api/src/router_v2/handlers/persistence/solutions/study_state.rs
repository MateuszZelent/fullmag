//! Project-owned playback of accepted final magnetization with its exact domain.

use std::sync::Arc;

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use fullmag_application::{DecodedStudyArtifact, ProjectId, RunId};
use fullmag_ir::BackendPlanIR;
use fullmag_session::SessionStore;

use crate::{
    error::ApiError,
    field_store::{
        serialize_fem_mesh_topology_binary_v2, serialize_field_vector_binary_v3,
        FieldVectorBinaryMetadata, FieldVectorIndexing,
    },
    live_accepted_continuation::find_published_final_state,
    router_v2::handlers::data::{
        bernstein_trace, fields::mesh_topology_hash_bytes,
        resolved_spatial_field::multilayer_native_carrier_fingerprint,
    },
    router_v2::handlers::shared::{conditional_binary_response, stable_strong_etag},
    schemas::scalars::HistoricalScalarWindow,
    schemas::stage_results::{
        StudyResultGeometry, StudyResultLayerGeometry, StudyResultStateResource,
        StudyStageResultsQuery, StudyStageResultsResource,
    },
    schemas::magnetic_textures::{TextureStudyResultIdentityV2, TextureSupportRequestV2},
    types::AppState,
};

const MAX_RESULT_BYTES: u64 = fullmag_runtime_control::MAX_ACCEPTED_MODEL_DOCUMENT_BYTES;

/// Called only after validating the complete coefficient layout against the
/// pinned plan. Project the playback copy, leaving the full CAS state intact.
fn p2_playback_trace(
    layout: &serde_json::Value,
    values: &mut Vec<[f64; 3]>,
    node_count: usize,
) -> Result<Vec<bool>, ApiError> {
    let (vertices, _) = crate::live_accepted_projection::display_trace(layout, values.len())?;
    if vertices != node_count {
        return Err(ApiError::conflict("Saved P2 trace differs from its topology"));
    }
    let support = layout
        .pointer("/p2_magnetization/active_node_mask")
        .and_then(serde_json::Value::as_array)
        .filter(|mask| mask.len() == values.len())
        .and_then(|mask| {
            mask[..vertices]
                .iter()
                .map(serde_json::Value::as_bool)
                .collect::<Option<Vec<_>>>()
        })
        .ok_or_else(|| ApiError::conflict("Invalid saved P2 magnetic support"))?;
    values.truncate(vertices);
    Ok(support)
}

#[test]
fn p2_display_trace_limits_saved_fmvp_and_fmsp_to_geometry_vertices() {
    let mut layout = serde_json::json!({
        "backend": "fem", "geometry_node_count": 5, "n_nodes": 14, "fe_order": 2,
        "p2_magnetization": {"vertex_count": 5, "edge_count": 9,
            "ordering": "vertices_then_mfem_edges", "basis": "bernstein",
            "active_node_mask": [true, true, true, true, false,
                true, true, true, true, true, true, false, false, false]}
    });
    let mut values = vec![[1., 0., 0.]; 14];
    values[4] = [0.; 3];
    values[5] = [0., 1., 0.];
    values[11..].fill([0.; 3]);
    let source = values.clone();
    assert!(p2_playback_trace(&layout, &mut values, 14).is_err());
    let support = p2_playback_trace(&layout, &mut values, 5).unwrap();
    assert_eq!(values.as_slice(), &source[..5]);
    assert_eq!(support, [true, true, true, true, false]);
    let body = super::saved_geometry::encode_saved_support(&support).unwrap();
    assert_eq!(&body[8..16], &5u64.to_le_bytes());
    assert_eq!(&body[24..], &[0b1111]);
    layout["p2_magnetization"]["active_node_mask"] = serde_json::json!(vec![true; 5]);
    let mut values = source.clone();
    assert!(p2_playback_trace(&layout, &mut values, 5).is_err());
    assert_eq!(values, source);
}

struct ResultState {
    resource: StudyResultStateResource,
    magnetization: Vec<[f64; 3]>,
    binary_grid: [u32; 3],
    mesh: Option<fullmag_runner::FemMeshPayload>,
    support: Option<Vec<bool>>,
    display: Option<bernstein_trace::Trace>,
    texture_input: Option<serde_json::Value>,
}

fn validate_texture_study_identity(
    expected: &TextureStudyResultIdentityV2, project_id: &str, run_id: &str,
    actual: &crate::schemas::scalars::ScalarSeriesIdentity, artifact_id: &str, sha256: &str,
) -> Result<(), ApiError> {
    if expected.project_id != project_id || expected.run_id != run_id
        || actual.run_id != run_id || expected.task_id != actual.task_id
        || expected.step_id != actual.step_id || expected.case_id != actual.case_id
        || expected.attempt_id != actual.attempt_id || expected.ownership_epoch != actual.ownership_epoch
        || expected.artifact_id != artifact_id || expected.artifact_sha256 != sha256
    {
        return Err(ApiError::conflict_with_code("texture_study_identity_mismatch",
            "The selected Study result does not match the published run, step, case, attempt and artifact"));
    }
    Ok(())
}

fn load_result_state(
    store: &SessionStore,
    project_id: &str,
    run_id: &str,
    artifact_id: &str,
    prefer_midpoints: bool,
    texture: Option<(&TextureStudyResultIdentityV2, &str, &TextureSupportRequestV2)>,
) -> Result<ResultState, ApiError> {
    let result = find_published_final_state(store, run_id, artifact_id)
        .map_err(|error| ApiError::conflict_with_code("study_result_binding_invalid", error))?
        .ok_or_else(|| ApiError::not_found("published Study final state was not found"))?;
    if let Some((expected, _, _)) = texture {
        validate_texture_study_identity(expected, project_id, run_id, &result.identity,
            &result.output.artifact_id, &result.output.content_sha256)?;
    }
    let bytes = store
        .cas()
        .get_bounded(&result.output.object_ref, MAX_RESULT_BYTES)
        .map_err(|error| ApiError::conflict(format!("read published Study state: {error}")))?
        .ok_or_else(|| ApiError::not_found("published Study state object is missing"))?;
    let decoded = fullmag_application::decode_study_artifact_bytes(
        &result.output.data_kind,
        &result.output.codec_id,
        &result.output.codec_version,
        &bytes,
    )
    .map_err(|error| ApiError::unprocessable(format!("unsupported Study state: {error}")))?;
    let DecodedStudyArtifact::MagnetizationState(mut magnetization) = decoded else {
        return Err(ApiError::unprocessable(
            "Study result is not a magnetization state",
        ));
    };

    let typed_run = RunId::parse(run_id.to_owned())
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    let project = ProjectId::parse(project_id.to_owned())
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    let accepted =
        fullmag_runtime_control::load_accepted_study_snapshot(store, &typed_run, &project)
            .map_err(|error| {
                ApiError::conflict(format!("validate accepted Study domain: {error:#}"))
            })?;
    let execution_plan = accepted
        .lowered
        .steps
        .iter()
        .find(|step| step.step_id == result.identity.step_id)
        .and_then(|step| step.execution_plan.as_ref())
        .ok_or_else(|| ApiError::conflict("accepted Study result has no pinned execution plan"))?;
    let receipt = accepted
        .read_task_preparation_receipt(store, &result.identity.task_id)
        .map_err(|error| {
            ApiError::conflict(format!("validate accepted Study preparation: {error:#}"))
        })?;
    crate::live_accepted_projection::validate_accepted_state_domain(
        &magnetization,
        execution_plan,
        &receipt.plan_fingerprint,
        run_id,
        &result.identity.step_id,
        result.accepted_state_ref.as_ref(),
    )?;
    // The P2 branch of validate_accepted_state_domain calls
    // validate_exact_study_layout. Avoid rebuilding the MFEM map solely to
    // repeat that validation when reading a large saved airbox.
    if !matches!(&execution_plan.backend_plan, BackendPlanIR::Fem(plan) if plan.is_p2_magnetization()) {
        let expected_layout = fullmag_runner::study_magnetization_layout_for_plan(execution_plan)
            .map_err(|error| ApiError::unprocessable(error.message))?;
        if magnetization.layout != expected_layout {
            return Err(ApiError::conflict(
                "saved magnetization layout differs from its pinned plan",
            ));
        }
    }

    // validate_accepted_state_domain already compared the full P2 layout
    // with the exact pinned plan. Evaluate before projecting the legacy copy.
    let display = match &execution_plan.backend_plan {
        BackendPlanIR::Fem(plan) if prefer_midpoints && plan.is_p2_magnetization()
            && !plan.is_lagrange_consistent() && plan.mesh.quadratic_geometry.is_some() => {
            if magnetization.values.len() as u64 > MAX_RESULT_BYTES / 28 {
                return Err(ApiError::unprocessable("Study P2 display exceeds the response budget"));
            }
            Some(bernstein_trace::state_trace(
                &plan.mesh, &magnetization.layout, &magnetization.values,
            )?)
        }
        _ => None,
    };
    let p2_support = match &execution_plan.backend_plan {
        BackendPlanIR::Fem(plan) if plan.is_p2_magnetization() => Some(p2_playback_trace(
            &magnetization.layout,
            &mut magnetization.values,
            plan.mesh.nodes.len(),
        )?),
        _ => None,
    };
    let sample_count = magnetization.values.len() as u64;
    let packed_grid = || {
        u32::try_from(sample_count)
            .map(|count| [count, 1, 1])
            .map_err(|_| ApiError::unprocessable("Study result exceeds binary index capacity"))
    };
    let mut mesh = None;
    let (geometry, binary_grid, topology_fingerprint, support) = match &execution_plan.backend_plan
    {
        BackendPlanIR::Fdm(plan) => {
            let fingerprint = plan
                .grid_certificate
                .as_ref()
                .map(|certificate| certificate.grid_fingerprint.clone())
                .unwrap_or_else(|| magnetization.space_fingerprint.clone());
            (
                StudyResultGeometry::Fdm {
                    grid_cells: plan.grid.cells,
                    origin_m: plan.origin_m,
                    cell_size_m: plan.cell_size,
                },
                plan.grid.cells,
                fingerprint,
                plan.active_mask.as_ref().map(|mask| mask.to_vec()),
            )
        }
        BackendPlanIR::FdmMultilayer(plan) => {
            let (fingerprint, layout_count) =
                multilayer_native_carrier_fingerprint(&magnetization.layout).ok_or_else(|| {
                    ApiError::conflict("accepted multilayer Study has no exact native layout")
                })?;
            if layout_count != sample_count {
                return Err(ApiError::conflict(
                    "accepted multilayer sample count differs from its native layout",
                ));
            }
            let mut value_offset = 0;
            let mut layers = Vec::with_capacity(plan.layers.len());
            let mut active = plan
                .layers
                .iter()
                .any(|layer| layer.native_active_mask.is_some())
                .then(|| Vec::with_capacity(magnetization.values.len()));
            for layer in &plan.layers {
                let count = layer.initial_magnetization.len();
                if let Some(mask) = active.as_mut() {
                    if let Some(native) = layer.native_active_mask.as_ref() {
                        if native.len() != count {
                            return Err(ApiError::conflict(
                                "native layer support differs from its sample count",
                            ));
                        }
                        mask.extend_from_slice(native);
                    } else {
                        mask.extend(std::iter::repeat_n(true, count));
                    }
                }
                layers.push(StudyResultLayerGeometry {
                    layer_id: layer.layer_id.clone(),
                    object_id: layer.object_id.clone(),
                    grid_cells: layer.native_grid,
                    origin_m: layer.native_origin,
                    cell_size_m: layer.native_cell_size,
                    value_offset,
                    value_count: count as u64,
                });
                value_offset += count as u64;
            }
            if value_offset != sample_count {
                return Err(ApiError::conflict(
                    "native layer offsets differ from the accepted vector",
                ));
            }
            (
                StudyResultGeometry::FdmMultilayer { layers },
                packed_grid()?,
                fingerprint,
                active,
            )
        }
        BackendPlanIR::Fem(plan) => {
            let geometry = StudyResultGeometry::Fem {
                node_count: plan.mesh.nodes.len() as u64,
                element_count: plan.mesh.cell_count() as u64,
            };
            mesh = Some(fullmag_runner::FemMeshPayload::from(plan));
            let support = match p2_support {
                Some(mask) => Some(mask),
                None => fullmag_application::decode_magnetization_field_semantics(&magnetization)
                    .map_err(|error| {
                        ApiError::conflict(format!("invalid historical FEM support: {error}"))
                    })?
                    .map(|semantics| semantics.active_node_mask),
            };
            (
                geometry,
                packed_grid()?,
                plan.mesh.topology_fingerprint_v6(),
                support,
            )
        }
        _ => {
            return Err(ApiError::unprocessable(
                "Study result geometry is not supported",
            ))
        }
    };
    let binary_count = binary_grid
        .into_iter()
        .try_fold(1u64, |count, extent| count.checked_mul(u64::from(extent)));
    if binary_count != Some(sample_count)
        || support
            .as_ref()
            .is_some_and(|mask| mask.len() != magnetization.values.len())
    {
        return Err(ApiError::conflict(
            "Study result geometry or support differs from its sample count",
        ));
    }
    let topology_fingerprint = topology_fingerprint
        .strip_prefix("sha256:")
        .map_or(topology_fingerprint.as_str(), |digest| digest);
    if !topology_fingerprint
        .bytes()
        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        || topology_fingerprint.len() != 64
    {
        return Err(ApiError::conflict(
            "Study result topology fingerprint is invalid",
        ));
    }
    let texture_input = if let Some((identity, object_id, support_request)) = texture {
        if object_id.trim().is_empty() {
            return Err(ApiError::bad_request("Study texture analysis requires an object_id"));
        }
        let fdm_plan = match &execution_plan.backend_plan {
            BackendPlanIR::Fdm(plan) => Some(serde_json::json!({
                "grid_certificate": plan.grid_certificate, "region_mask": plan.region_mask,
                "active_mask": plan.active_mask, "periodicity": plan.periodicity,
            })),
            BackendPlanIR::Fem(plan) if !plan.is_p2_magnetization() => None,
            BackendPlanIR::Fem(_) => return Err(ApiError::unprocessable(
                "Texture analysis requires native P1 FEM values; a projected P2 display trace is insufficient")),
            BackendPlanIR::FdmMultilayer(_) => return Err(ApiError::unprocessable(
                "Select a native layer for multilayer FDM texture analysis; this adapter cannot establish its local periodicity")),
            _ => return Err(ApiError::unprocessable("Unsupported Study texture geometry")),
        };
        let mut input = crate::analysis::live_texture_input::resolve_texture_input_from_parts(
            magnetization.values.as_flattened(), binary_grid, fdm_plan.as_ref(), mesh.as_ref(),
            object_id, support_request, magnetization.step, magnetization.time_s,
            None, true,
        )?;
        let map = input.as_object_mut().ok_or_else(|| ApiError::internal("Invalid texture input"))?;
        map.insert("stage_id".into(), serde_json::json!(identity.step_id));
        map.insert("study_result_identity".into(), serde_json::to_value(identity)
            .map_err(|error| ApiError::internal(error.to_string()))?);
        Some(input)
    } else { None };
    Ok(ResultState {
        texture_input,
        display,
        resource: StudyResultStateResource {
            project_id: project_id.to_owned(),
            source: result.identity,
            artifact_id: result.output.artifact_id,
            artifact_sha256: result.output.content_sha256,
            step: magnetization.step,
            time_s: magnetization.time_s,
            sample_count,
            domain_generation_id: magnetization.space_fingerprint,
            topology_fingerprint: format!("sha256:{topology_fingerprint}"),
            geometry,
            support_available: support.is_some(),
        },
        magnetization: magnetization.values,
        binary_grid,
        mesh,
        support,
    })
}

async fn with_result<T: Send + 'static>(
    state: Arc<AppState>,
    project_id: String,
    run_id: String,
    artifact_id: String,
    prefer_midpoints: bool,
    render: impl FnOnce(ResultState) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    super::validate_lookup_id(&artifact_id, "Study result artifact")?;
    super::with_verified_run_value(
        state,
        project_id.clone(),
        run_id.clone(),
        move |store, _| {
            render(load_result_state(
                store,
                &project_id,
                &run_id,
                &artifact_id,
                prefer_midpoints,
                None,
            )?)
        },
    )
    .await
}

#[utoipa::path(get,
    path = "/v2/persistence/projects/{project_id}/runs/{run_id}/study-results",
    params(("project_id" = String, Path), ("run_id" = String, Path), StudyStageResultsQuery),
    responses((status = 200, description = "Published final states for the selected durable run", body = StudyStageResultsResource),
        (status = 400, description = "Invalid filter or page"), (status = 404, description = "Unknown run"),
        (status = 409, description = "Run or result ownership differs")),
    tag = "persistence")]
pub async fn list_project_study_results(
    State(state): State<Arc<AppState>>,
    Path((project_id, run_id)): Path<(String, String)>,
    Query(query): Query<StudyStageResultsQuery>,
) -> Result<Json<StudyStageResultsResource>, ApiError> {
    super::with_verified_run(
        state,
        project_id.clone(),
        run_id.clone(),
        move |store, _| {
            crate::router_v2::handlers::data::stage_results::load_project_study_results(
                store,
                &project_id,
                &run_id,
                query,
            )
        },
    )
    .await
}

/// Resolve an exact published Study result for texture analysis. A Study final
/// state is one physical sample, not the history of the entire run.
pub(crate) async fn resolve_study_texture_input(
    state: Arc<AppState>, identity: TextureStudyResultIdentityV2,
    object_id: String, support: TextureSupportRequestV2,
) -> Result<serde_json::Value, ApiError> {
    super::validate_lookup_id(&identity.artifact_id, "Study result artifact")?;
    let project_id = identity.project_id.clone();
    let run_id = identity.run_id.clone();
    super::with_verified_run_value(state, project_id.clone(), run_id.clone(), move |store, _| {
        load_result_state(store, &project_id, &run_id, &identity.artifact_id, false,
            Some((&identity, &object_id, &support)))?.texture_input
            .ok_or_else(|| ApiError::internal("Missing Study texture input"))
    }).await
}

#[utoipa::path(get,
    path = "/v2/persistence/projects/{project_id}/runs/{run_id}/study-results/{artifact_id}",
    params(("project_id" = String, Path), ("run_id" = String, Path), ("artifact_id" = String, Path)),
    responses((status = 200, description = "Immutable Study state with its exact spatial carrier", body = StudyResultStateResource),
        (status = 404, description = "Unknown result"), (status = 409, description = "Inconsistent project, run or carrier binding")),
    tag = "persistence")]
pub async fn get_study_result_state(
    State(state): State<Arc<AppState>>,
    Path((project_id, run_id, artifact_id)): Path<(String, String, String)>,
) -> Result<Json<StudyResultStateResource>, ApiError> {
    with_result(state, project_id, run_id, artifact_id, false, |result| {
        Ok(Json(result.resource))
    })
    .await
}

#[utoipa::path(get,
    path = "/v2/persistence/projects/{project_id}/runs/{run_id}/study-results/{artifact_id}/magnetization",
    params(("project_id" = String, Path), ("run_id" = String, Path), ("artifact_id" = String, Path),
        ("If-None-Match" = Option<String>, Header, description = "Strong ETag from a previous response for this saved result")),
    responses((status = 200, description = "FMVP v3 magnetization bound to the saved result and its exact domain", content_type = "application/octet-stream", headers(
            ("ETag" = String, description = "Strong ETag for this saved result payload"),
            ("x-fullmag-source-id" = String, description = "Saved Study result artifact ID"),
            ("x-fullmag-field-generation-id" = String, description = "Saved result artifact SHA-256"),
            ("x-fullmag-domain-generation-id" = String, description = "Exact saved sample layout fingerprint"),
            ("x-fullmag-mesh-topology-hash" = String, description = "Exact saved topology fingerprint"),
            ("x-fullmag-encoding" = String, description = "FMVP;version=3")
        )),
        (status = 304, description = "Unchanged immutable magnetization"), (status = 404, description = "Unknown result")),
    tag = "persistence")]
pub async fn get_study_result_magnetization(
    State(state): State<Arc<AppState>>,
    Path((project_id, run_id, artifact_id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let prefer = bernstein_trace::requested(&headers);
    let (resource, bytes, sampled) = with_result(state, project_id, run_id, artifact_id, prefer, |result| {
        let resource = result.resource;
        if resource.sample_count > MAX_RESULT_BYTES / 24 {
            return Err(ApiError::unprocessable(
                "Study result exceeds the binary response budget",
            ));
        }
        let hash = mesh_topology_hash_bytes(&resource.topology_fingerprint)?;
        let sampled = result.display.is_some();
        let (values, indices, digest, grid) = if let Some(trace) = result.display {
            let count = u32::try_from(trace.indices.len())
                .map_err(|_| ApiError::unprocessable("Study P2 display exceeds FMVP capacity"))?;
            (trace.values, trace.indices, trace.map_sha256, [count, 1, 1])
        } else {
            (result.magnetization.into_iter().flatten().collect(), Vec::new(), String::new(), result.binary_grid)
        };
        let metadata = FieldVectorBinaryMetadata {
            domain_generation_id: &resource.domain_generation_id,
            mesh_topology_revision: 1,
            mesh_topology_hash: hash,
            scope_kind: if sampled { bernstein_trace::SCOPE } else { "full" },
            scope_id: &digest,
            indexing: if sampled {
                FieldVectorIndexing::ExplicitNodeIndices
            } else {
                FieldVectorIndexing::FullDomain
            },
            node_indices: &indices,
        };
        let body = serialize_field_vector_binary_v3("m", 3, grid, &values, &metadata)
            .map_err(ApiError::internal)?;
        if sampled && body.len() as u64 > MAX_RESULT_BYTES {
            return Err(ApiError::unprocessable("Study P2 binary exceeds the response budget"));
        }
        Ok((resource, body, sampled))
    })
    .await?;
    let kind = if sampled { "magnetization-fmvp-v3-p2-midpoints-v1" } else { "magnetization-fmvp-v3" };
    let mut response = binary_response(&headers, &resource, kind, bytes)?;
    bernstein_trace::vary(response.headers_mut(), sampled);
    response.headers_mut().insert(
        "x-fullmag-encoding",
        HeaderValue::from_static("FMVP;version=3"),
    );
    Ok(response)
}

#[utoipa::path(get,
    path = "/v2/persistence/projects/{project_id}/runs/{run_id}/study-results/{artifact_id}/topology",
    params(("project_id" = String, Path), ("run_id" = String, Path), ("artifact_id" = String, Path),
        ("If-None-Match" = Option<String>, Header, description = "Strong ETag from a previous response for this saved result")),
    responses((status = 200, description = "FMMT v2 topology of the saved FEM state", content_type = "application/octet-stream", headers(
            ("ETag" = String, description = "Strong ETag for this saved result payload"),
            ("x-fullmag-source-id" = String, description = "Saved Study result artifact ID"),
            ("x-fullmag-field-generation-id" = String, description = "Saved result artifact SHA-256"),
            ("x-fullmag-domain-generation-id" = String, description = "Exact saved sample layout fingerprint"),
            ("x-fullmag-mesh-topology-hash" = String, description = "Exact saved topology fingerprint")
        )),
        (status = 304, description = "Unchanged immutable topology"), (status = 404, description = "FEM topology is unavailable")),
    tag = "persistence")]
pub async fn get_study_result_topology(
    State(state): State<Arc<AppState>>,
    Path((project_id, run_id, artifact_id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let (resource, bytes) = with_result(state, project_id, run_id, artifact_id, false, |result| {
        let mesh = result
            .mesh
            .ok_or_else(|| ApiError::not_found("Study result has no FEM topology"))?;
        let estimated = super::saved_geometry::estimated_fmmt_v2_len(&mesh)?;
        if estimated as u64 > MAX_RESULT_BYTES {
            return Err(ApiError::unprocessable(
                "Study topology exceeds the binary response budget",
            ));
        }
        let body = serialize_fem_mesh_topology_binary_v2(&mesh).map_err(ApiError::internal)?;
        Ok((result.resource, body))
    })
    .await?;
    let format = if bytes.get(4) == Some(&3) {
        "topology-fmmt-v3"
    } else {
        "topology-fmmt-v2"
    };
    binary_response(&headers, &resource, format, bytes)
}

#[utoipa::path(get,
    path = "/v2/persistence/projects/{project_id}/runs/{run_id}/study-results/{artifact_id}/support",
    params(("project_id" = String, Path), ("run_id" = String, Path), ("artifact_id" = String, Path),
        ("If-None-Match" = Option<String>, Header, description = "Strong ETag from a previous response for this saved result")),
    responses((status = 200, description = "FMSP support mask in exact saved sample order", content_type = "application/octet-stream", headers(
            ("ETag" = String, description = "Strong ETag for this saved result payload"),
            ("x-fullmag-source-id" = String, description = "Saved Study result artifact ID"),
            ("x-fullmag-field-generation-id" = String, description = "Saved result artifact SHA-256"),
            ("x-fullmag-domain-generation-id" = String, description = "Exact saved sample layout fingerprint"),
            ("x-fullmag-mesh-topology-hash" = String, description = "Exact saved topology fingerprint")
        )),
        (status = 204, description = "No explicit support mask"), (status = 304, description = "Unchanged immutable mask")),
    tag = "persistence")]
pub async fn get_study_result_support(
    State(state): State<Arc<AppState>>,
    Path((project_id, run_id, artifact_id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let (resource, bytes) = with_result(state, project_id, run_id, artifact_id, false, |result| {
        let bytes = result
            .support
            .as_deref()
            .map(super::saved_geometry::encode_saved_support)
            .transpose()?;
        Ok((result.resource, bytes))
    })
    .await?;
    match bytes {
        Some(bytes) => binary_response(&headers, &resource, "support-fmsp", bytes),
        None => Ok(StatusCode::NO_CONTENT.into_response()),
    }
}

#[derive(serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct StudyResultScalarsQuery {
    pub columns: Option<String>,
    pub start: Option<u64>,
    pub limit: Option<u64>,
}

#[utoipa::path(get,
    path = "/v2/persistence/projects/{project_id}/runs/{run_id}/study-results/{artifact_id}/scalars",
    params(("project_id" = String, Path), ("run_id" = String, Path), ("artifact_id" = String, Path), StudyResultScalarsQuery),
    responses((status = 200, description = "Immutable scalar series owned by this saved Study state", body = HistoricalScalarWindow),
        (status = 400, description = "Invalid row limit"), (status = 404, description = "Qualified archived scalars unavailable")),
    tag = "persistence")]
pub async fn get_study_result_scalars(
    State(state): State<Arc<AppState>>,
    Path((project_id, run_id, artifact_id)): Path<(String, String, String)>,
    Query(query): Query<StudyResultScalarsQuery>,
) -> Result<Json<HistoricalScalarWindow>, ApiError> {
    super::validate_lookup_id(&artifact_id, "Study result artifact")?;
    super::with_verified_run(state, project_id, run_id.clone(), move |store, _| {
        let binding = find_published_final_state(store, &run_id, &artifact_id)
            .map_err(|error| ApiError::conflict_with_code("study_result_binding_invalid", error))?
            .ok_or_else(|| ApiError::not_found("published Study final state was not found"))?;
        crate::router_v2::handlers::data::scalars::read_bound_historical_scalars(
            store,
            binding,
            query.start,
            query.limit,
            query.columns.as_deref(),
        )
    })
    .await
}

fn binary_response(
    headers: &HeaderMap,
    resource: &StudyResultStateResource,
    kind: &str,
    body: Vec<u8>,
) -> Result<Response, ApiError> {
    let etag = stable_strong_etag(&format!(
        "{}:{}:{}:{}:{}:{kind}",
        resource.project_id,
        resource.source.run_id,
        resource.artifact_sha256,
        resource.topology_fingerprint,
        resource.sample_count,
    ));
    let mut response = conditional_binary_response(headers, &etag, body);
    for (name, value) in [
        ("x-fullmag-source-id", resource.artifact_id.as_str()),
        (
            "x-fullmag-field-generation-id",
            resource.artifact_sha256.as_str(),
        ),
        (
            "x-fullmag-domain-generation-id",
            resource.domain_generation_id.as_str(),
        ),
        (
            "x-fullmag-mesh-topology-hash",
            resource.topology_fingerprint.as_str(),
        ),
    ] {
        response.headers_mut().insert(
            name,
            HeaderValue::from_str(value)
                .map_err(|_| ApiError::internal("invalid saved Study source header"))?,
        );
    }
    Ok(response)
}


#[cfg(test)]
mod texture_identity_tests {
    use super::*;

    #[test]
    fn rejects_other_run_case_attempt_and_artifact() {
        let actual = crate::schemas::scalars::ScalarSeriesIdentity {
            run_id: "run-a".into(), task_id: "task-a".into(), step_id: "drive".into(),
            case_id: "case-a".into(), attempt_id: "attempt-a".into(), ownership_epoch: 7,
        };
        let expected = TextureStudyResultIdentityV2 {
            project_id: "project-a".into(), run_id: "run-a".into(), task_id: "task-a".into(),
            step_id: "drive".into(), case_id: "case-a".into(), attempt_id: "attempt-a".into(),
            ownership_epoch: 7, artifact_id: "artifact-a".into(), artifact_sha256: "digest-a".into(),
        };
        assert!(validate_texture_study_identity(&expected, "project-a", "run-a", &actual,
            "artifact-a", "digest-a").is_ok());
        assert!(validate_texture_study_identity(&expected, "project-b", "run-a", &actual,
            "artifact-a", "digest-a").is_err());
        assert!(validate_texture_study_identity(&expected, "project-a", "run-b", &actual,
            "artifact-a", "digest-a").is_err());
        assert!(validate_texture_study_identity(&expected, "project-a", "run-a", &actual,
            "artifact-b", "digest-a").is_err());
        assert!(validate_texture_study_identity(&expected, "project-a", "run-a", &actual,
            "artifact-a", "digest-b").is_err());
        for changed in [
            crate::schemas::scalars::ScalarSeriesIdentity { step_id: "relax".into(), ..actual.clone() },
            crate::schemas::scalars::ScalarSeriesIdentity { case_id: "case-b".into(), ..actual.clone() },
            crate::schemas::scalars::ScalarSeriesIdentity { attempt_id: "attempt-b".into(), ..actual.clone() },
            crate::schemas::scalars::ScalarSeriesIdentity { ownership_epoch: 8, ..actual.clone() },
        ] {
            assert!(validate_texture_study_identity(&expected, "project-a", "run-a", &changed,
                "artifact-a", "digest-a").is_err());
        }
    }
}
