//! Revision-scoped OCC catalogue for pre-mesh selection. No solver mesh is consulted.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::Response;
use fullmag_authoring::SceneDocument;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::ApiError;
use crate::live_geometry_mesh_build::helper_error_message;
use crate::types::{AppState, CurrentLiveRequestContext};

#[derive(Deserialize)]
pub struct CadCatalogQuery {
    revision: u64,
}

#[derive(Serialize, Deserialize)]
struct Entity {
    id: String,
    object_ids: Vec<String>,
    level: String,
    angle_deg: Option<f64>,
    intersection: bool,
    material: bool,
    seam: bool,
    ambiguous: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    unavailable_reason: Option<String>,
    #[serde(skip_serializing)]
    points: Vec<[f64; 3]>,
    #[serde(skip_deserializing)]
    offset: usize,
    #[serde(skip_deserializing)]
    count: usize,
}

#[derive(Serialize, Deserialize)]
struct Catalog {
    version: u32,
    #[serde(skip_deserializing)]
    revision: u64,
    entities: Vec<Entity>,
    #[serde(default, skip_serializing)]
    omitted_reference_owners: Vec<String>,
}

fn invalid_catalog(message: impl Into<String>) -> ApiError {
    ApiError::unprocessable_with_code("cad_entities_unavailable", message)
}

/// FMCE v1 has an unpadded UTF-8 header; ranges count xyz points, not bytes.
fn encode(
    mut catalog: Catalog,
    revision: u64,
    reference_by_owner: &BTreeMap<&str, bool>,
) -> Result<Vec<u8>, ApiError> {
    catalog.revision = revision;
    let mut omitted = BTreeSet::new();
    for owner in &catalog.omitted_reference_owners {
        if reference_by_owner.get(owner.as_str()) != Some(&true) || !omitted.insert(owner.as_str()) {
            return Err(invalid_catalog(format!("Invalid omitted CAD reference '{owner}'")));
        }
    }
    let mut ids = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut offset = 0;
    for entity in &mut catalog.entities {
        let n = entity.points.len();
        let valid_count = match entity.level.as_str() {
            "vertex" => n == 1,
            "edge" => n >= 2,
            "boundary" | "domain" => n >= 3 && n % 3 == 0,
            _ => false,
        };
        if !valid_count || entity.id.trim().is_empty() || !ids.insert(&entity.id)
            || entity.object_ids.is_empty()
            || entity.angle_deg.is_some_and(|angle| !(0.0..=180.0).contains(&angle))
            || entity.points.iter().flatten().any(|coordinate| !coordinate.is_finite())
        {
            return Err(invalid_catalog(format!("Invalid or duplicate CAD entity '{}'", entity.id)));
        }
        for owner in &entity.object_ids {
            let reference = reference_by_owner.get(owner.as_str())
                .ok_or_else(|| invalid_catalog(format!("Unknown CAD owner '{owner}'")))?;
            if omitted.contains(owner.as_str())
                || *reference != entity.unavailable_reason.is_some()
                || *reference != entity.id.starts_with("reference:")
                || entity.unavailable_reason.as_ref().is_some_and(|reason| reason.trim().is_empty())
            {
                return Err(invalid_catalog(format!("Invalid reference status for CAD owner '{owner}'")));
            }
            if entity.level == "domain" {
                seen.insert(owner);
            }
        }
        entity.count = n;
        entity.offset = offset;
        offset += n;
    }
    if seen.is_empty() || reference_by_owner.len() != seen.len() + omitted.len() {
        return Err(invalid_catalog("Not all CAD bodies have identifiable domains"));
    }
    let mut bytes = b"FMCE\0\0\0\0".to_vec();
    serde_json::to_writer(&mut bytes, &catalog)
        .map_err(|error| ApiError::internal(format!("encode CAD header: {error}")))?;
    let header_len = u32::try_from(bytes.len() - 8)
        .map_err(|_| invalid_catalog("CAD entity header exceeds FMCE v1 capacity"))?;
    bytes[4..8].copy_from_slice(&header_len.to_le_bytes());
    bytes.reserve(offset * 24);
    for entity in catalog.entities {
        for coordinate in entity.points.into_iter().flatten() {
            bytes.extend_from_slice(&coordinate.to_le_bytes());
        }
    }
    Ok(bytes)
}

pub(super) fn check_revision(expected: u64, actual: u64) -> Result<(), ApiError> {
    if actual != expected {
        return Err(ApiError::conflict_with_code(
            "cad_entities_stale_revision",
            format!("CAD scene changed from revision {expected} to {actual}. Refresh the selection."),
        ));
    }
    Ok(())
}

pub(super) async fn check_live_revision(state: &AppState, expected: u64) -> Result<(), ApiError> {
    let current = state.current_live_state.read().await;
    let scene = current.as_ref().and_then(|snapshot| snapshot.scene_document.as_ref())
        .ok_or_else(crate::missing_current_live_workspace_error)?;
    check_revision(expected, scene.revision)
}

/// Never hold the live-session transition lock while inspecting OCC. The caller
/// also rechecks the scene revision under that lock before an authoring commit.
pub(super) async fn inspect(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    scene: &SceneDocument,
    rules: Option<Vec<Value>>,
) -> Result<Vec<u8>, ApiError> {
    static CAD_JOBS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let permit = CAD_JOBS.acquire().await
        .map_err(|_| ApiError::internal("CAD inspection queue closed"))?;
    crate::validate_current_live_request_context(state, context).await?;
    let revision = scene.revision;
    check_live_revision(state, revision).await?;
    let repo = state.repo_root.clone();
    let mut scene = scene.clone();
    let result = tokio::task::spawn_blocking(move || {
        // Keep the permit until the subprocess exits, even on client disconnect.
        let _permit = permit;
        // An imported reference has no OCC topology and can be a surface with
        // no solver volume. Previewing CAD entities needs no STL snapshot.
        scene.objects.retain(|object| {
            object.role == "magnet" || object.geometry.geometry_kind != "ImportedGeometry"
        });
        let validate_only = rules.is_some();
        let mut payload = crate::live_geometry_mesh_build::cad_catalog_payload(&scene, !validate_only)
            .map_err(|error| invalid_catalog(error.message))?;
        if let Some(selected) = rules {
            payload["validate_rules"] = Value::Array(selected);
        }
        let output = crate::script::inspect_cad_entities(&repo, &payload, validate_only)?;
        if !output.status.success() {
            return Err(invalid_catalog(helper_error_message(&output.stderr)));
        }
        let catalog: Catalog = serde_json::from_slice(&output.stdout)
            .map_err(|error| invalid_catalog(format!("Invalid CAD catalogue: {error}")))?;
        if catalog.version != 1 {
            return Err(invalid_catalog("Unsupported CAD catalogue version"));
        }
        if validate_only {
            return Ok(Vec::new());
        }
        let references = scene.objects.iter()
            .map(|object| (object.id.as_str(), object.role != "magnet"))
            .collect::<BTreeMap<_, _>>();
        encode(catalog, revision, &references)
    }).await.map_err(|error| ApiError::internal(format!("CAD inspection task: {error}")))?;
    crate::validate_current_live_request_context(state, context).await?;
    check_live_revision(state, revision).await?;
    result
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/meshing/cad-entities.bin",
    params(
        ("revision" = u64, Query, description = "Required committed model/scene revision"),
        ("If-None-Match" = Option<String>, Header, description = "Prior FMCE ETag"),
        ("Range" = Option<String>, Header, description = "Single byte range")
    ),
    responses(
        (status = 200, description = "FMCE v1 CAD entities and sampled xyz coordinates in metres", content_type = "application/vnd.fullmag.cad-entities.v1"),
        (status = 206, description = "Partial FMCE v1 binary", content_type = "application/vnd.fullmag.cad-entities.v1"),
        (status = 304, description = "Unchanged CAD catalogue"),
        (status = 400, description = "Missing or malformed revision"),
        (status = 404, description = "No active scene"),
        (status = 409, description = "Stale scene revision or session"),
        (status = 416, description = "Invalid byte range"),
        (status = 422, description = "Unavailable or incomplete CAD geometry")
    ),
    tag = "meshing"
)]
pub async fn get_cad_entities_binary(
    State(state): State<Arc<AppState>>,
    Query(query): Query<CadCatalogQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let context = crate::capture_current_live_request_context(&state).await?;
    let scene = crate::get_or_load_current_live_scene_document_for_context(&state, &context).await?;
    check_revision(query.revision, scene.revision)?;
    let bytes = inspect(&state, &context, &scene, None).await?;
    let etag = format!("\"fmce-{:x}\"", Sha256::digest(&bytes));
    crate::validate_current_live_request_context(&state, &context).await?;
    check_live_revision(&state, scene.revision).await?;
    Ok(crate::router_v2::handlers::shared::conditional_binary_response_with_content_type(
        &headers, &etag, bytes, HeaderValue::from_static("application/vnd.fullmag.cad-entities.v1"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::http::StatusCode;
    use serde_json::json;

    fn box_scene() -> SceneDocument {
        serde_json::from_value(json!({
            "version": "scene.v2", "revision": 8, "study": {"requested_backend":"fem"},
            "objects": [{
                "id":"a", "name":"Plate", "role":"magnet", "material_ref":"",
                "geometry":{"geometry_kind":"Box","geometry_params":{"size":[8e-8,6e-8,4e-8]}}
            }]
        })).unwrap()
    }

    #[test]
    fn cad_entities_binary_rejects_malformed_or_partial_owner_geometry() {
        let domain = json!({
            "id":"D", "object_ids":["a"], "level":"domain", "angle_deg":null,
            "intersection":false, "material":false, "seam":false, "ambiguous":false,
            "points":[[0,0,0],[1,0,0],[0,1,0]]
        });
        let encode_rows = |rows: Value| {
            let catalog = serde_json::from_value(json!({"version":1,"entities":rows})).unwrap();
            encode(catalog, 12, &BTreeMap::from([("a", false)]))
        };
        assert!(encode_rows(json!([domain])).is_ok());
        assert!(encode_rows(json!([])).is_err());
        assert!(encode_rows(json!([domain,domain])).is_err());
        let owners = BTreeMap::from([("a", false), ("reference-stl", true)]);
        let encode_missing = |omitted: Value| {
            let catalog = serde_json::from_value(json!({
                "version":1,"entities":[domain],"omitted_reference_owners":omitted,
            })).unwrap();
            encode(catalog, 12, &owners)
        };
        assert!(encode_missing(json!(["reference-stl"])).is_ok());
        assert!(encode_missing(json!([])).is_err());
        assert!(encode_missing(json!(["reference-stl", "reference-stl"])).is_err());
        assert!(encode_missing(json!(["a"])).is_err());
        assert!(encode_missing(json!(["unknown"])).is_err());
        for (key, value) in [
            ("object_ids", json!(["missing"])), ("level", json!("element")),
            ("id", json!("")), ("points", json!([[0,0,0]])),
        ] {
            let mut bad = domain.clone();
            bad[key] = value;
            assert!(encode_rows(json!([bad])).is_err());
        }
    }

    #[tokio::test]
    async fn cad_entities_reference_solids_are_visible_but_cannot_split_a_solver_domain() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mut scene = box_scene();
        let original = crate::live_geometry_mesh_build::geometry_only_mesh_payload(&scene).unwrap();
        let mut support = scene.objects[0].clone();
        support.id = "support".into();
        support.name = "Reference".into();
        support.role = "solid".into();
        // Deliberately cut through the magnet. Neither geometry should be fragmented.
        support.transform.translation = [2e-8, 0.0, 0.0];
        let mut stl = support.clone();
        stl.id = "reference-stl".into();
        stl.name = "Reference STL".into();
        stl.geometry.geometry_kind = "ImportedGeometry".into();
        // Cataloging CAD edges must not try to snapshot even a pinned STL.
        let missing = state.current_workspace_root.join("not-downloaded-reference.stl");
        assert!(!missing.exists());
        stl.geometry.geometry_params = json!({
            "source": missing, "scale": 1.0, "volume": "surface",
        });
        stl.geometry.source_asset = Some(fullmag_authoring::SceneImportedGeometryAssetRef {
            asset_id: "reference-stl".into(),
            content_sha256: "a".repeat(64),
            archive_path: "project/assets/reference.stl".into(),
        });
        scene.objects.extend([support, stl]);
        assert_eq!(crate::live_geometry_mesh_build::geometry_only_mesh_payload(&scene).unwrap(), original);
        for only_references in [false, true] {
            if only_references {
                scene.objects.remove(0);
                scene.revision += 1;
            }
            state.current_live_state.write().await.as_mut().unwrap().scene_document = Some(scene.clone());
            let response = get_cad_entities_binary(
                State(state.clone()), Query(CadCatalogQuery { revision: scene.revision }), HeaderMap::new(),
            ).await.unwrap();
            let bytes = to_bytes(response.into_body(), 8 * 1024 * 1024).await.unwrap();
            let end = 8 + u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
            let header: Value = serde_json::from_slice(&bytes[8..end]).unwrap();
            assert!(header.get("omitted_reference_owners").is_none());
            let rows = header["entities"].as_array().unwrap();
            let mut active_edges = 0;
            let mut reference_edges = 0;
            for row in rows {
                if row["object_ids"] == json!(["support"]) {
                    assert!(row["unavailable_reason"].as_str().is_some_and(|s| !s.is_empty()));
                    assert!(row["id"].as_str().unwrap().starts_with("reference:"));
                    if row["level"] == "edge" {
                        reference_edges += 1;
                    }
                } else {
                    assert_eq!(row["object_ids"], json!(["a"]));
                    assert!(row.get("unavailable_reason").is_none());
                    if row["level"] == "edge" {
                        active_edges += 1;
                    }
                }
            }
            assert_eq!(reference_edges, 12);
            assert_eq!(active_edges, if only_references { 0 } else { 12 });
        }
    }

    #[tokio::test]
    async fn cad_entities_binary_is_revision_bound_before_any_fem_build() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.scene_document = Some(box_scene());
            snapshot.fem_mesh = None;
        }
        let get = |revision| get_cad_entities_binary(
            State(state.clone()), Query(CadCatalogQuery { revision }), HeaderMap::new(),
        );
        assert_eq!(get(7).await.unwrap_err().status, StatusCode::CONFLICT);
        let response = get(8).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = to_bytes(response.into_body(), 8 * 1024 * 1024).await.unwrap();
        assert_eq!(&bytes[..4], b"FMCE");
        let end = 8 + u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        let header: Value = serde_json::from_slice(&bytes[8..end]).unwrap();
        assert_eq!(header["revision"], 8);
        assert_eq!(header["version"], 1);
        let entities = header["entities"].as_array().unwrap();
        for (level, n) in [("edge", 12), ("domain", 1), ("boundary", 6), ("vertex", 8)] {
            assert_eq!(entities.iter().filter(|row| row["level"] == level).count(), n);
        }
        let mut offset = 0;
        for entity in entities {
            assert_eq!(entity["object_ids"], json!(["a"]));
            assert_eq!(entity["offset"], offset);
            offset += entity["count"].as_u64().unwrap();
        }
        assert_eq!(bytes.len(), end + 24 * offset as usize);
        for coord in bytes[end..].chunks_exact(8) {
            assert!(f64::from_le_bytes(coord.try_into().unwrap()).abs() < 1e-7);
        }
        let edge = entities.iter().find(|row| row["level"] == "edge").unwrap();
        let policy_revision = state.current_live_state.read().await.as_ref().unwrap().mesh_revision;
        let apply = |revision: u64, policy: Option<u64>, id: Value| {
            super::super::mesh::replace_mesh_object_config(
                State(state.clone()), axum::extract::Path("a".into()),
                axum::Json(serde_json::from_value(json!({
                    "expected_scene_revision": revision,
                    "expected_revision": policy,
                    "config":{"mode":"inherit","size_fields":[{"kind":"LocalRule","params":{
                        "id":"edge-a","name":"Edge A","enabled":true,"frame":"object",
                        "hmax":2e-9,"transition":3e-9,"target":{
                            "kind":"cad","level":"edge","mode":"manual","include":[id],
                            "exclude":[],"angle_deg":30.0,"hmin":1e-9,"thickness":5e-9,
                            "growth":1.2,"scope":"material"
                        }
                    }}]}
                })).unwrap()),
            )
        };
        let absent = apply(8, None, edge["id"].clone()).await.unwrap_err();
        assert_eq!(absent.status, StatusCode::BAD_REQUEST);
        let old_policy = apply(8, Some(policy_revision + 1), edge["id"].clone()).await.unwrap_err();
        assert_eq!(old_policy.status, StatusCode::CONFLICT);
        let stale = apply(7, Some(policy_revision), edge["id"].clone()).await.unwrap_err();
        assert_eq!(stale.status, StatusCode::CONFLICT);
        let missing = apply(8, Some(policy_revision), json!("missing")).await.unwrap_err();
        assert_eq!(missing.status, StatusCode::UNPROCESSABLE_ENTITY);
        let guard = state.current_live_state.read().await;
        let snapshot = guard.as_ref().unwrap();
        assert!(snapshot.fem_mesh.is_none());
        assert_eq!(snapshot.scene_document.as_ref().unwrap(), &box_scene());
        drop(guard);
        let committed = apply(8, Some(policy_revision), edge["id"].clone()).await.unwrap().0;
        let config = committed.config.unwrap();
        assert_eq!(config["size_fields"][0]["params"]["target"]["include"][0], edge["id"]);
        check_live_revision(&state, 8).await.unwrap_err();
    }
}
