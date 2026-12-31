//! `GET/PUT /v2/sessions/current/thumbnail` — 3D structure preview for Home.
//!
//! `GET` returns either the latest client-captured WebGL frame for the current
//! geometry revision or an automatically rendered 320×200 PNG of the session's
//! 3D structure (FEM mesh, authored scene objects, or FDM grid). `PUT` accepts
//! a client WebGL capture (base64 PNG) and replaces the preview for the session.

use std::sync::Arc;

use axum::{
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use fullmag_workspace_inspect::validate_preview;

use crate::error::ApiError;
use crate::router_v2::handlers::sessions::thumbnail_render::{
    render_session_3d_thumbnail, session_geometry_revision,
};
use crate::schemas::sessions::{SessionThumbnailUploadRequest, SessionThumbnailUploadResponse};
use crate::types::{AppState, LiveSessionContext, SessionStateResponse};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionThumbnailOrigin {
    ClientViewport,
    ServerGeometry,
}

#[derive(Debug, Clone)]
pub(crate) struct StoredSessionThumbnail {
    pub sha256: String,
    pub png: Vec<u8>,
    pub colouring: String,
    pub origin: SessionThumbnailOrigin,
    pub geometry_revision: Option<String>,
}

impl StoredSessionThumbnail {
    pub(crate) fn revision_tag(&self) -> String {
        let short = &self.sha256[..self.sha256.len().min(12)];
        match self.origin {
            SessionThumbnailOrigin::ClientViewport => format!("v-{short}"),
            SessionThumbnailOrigin::ServerGeometry => format!("g-{short}"),
        }
    }
}

/// Fast non-rendering summary for `GET /v2/sessions`.
pub(crate) async fn summarize_session_thumbnail(
    ctx: &LiveSessionContext,
    snapshot: &SessionStateResponse,
) -> (bool, Option<String>) {
    let geom_rev = session_geometry_revision(snapshot);
    let stored = ctx.session_thumbnail.read().await;
    if let Some(entry) = stored.as_ref() {
        let matches_geom = match (entry.origin, geom_rev.as_deref()) {
            (SessionThumbnailOrigin::ClientViewport, None) => true,
            (SessionThumbnailOrigin::ClientViewport, Some(rev)) => {
                entry.geometry_revision.as_deref() == Some(rev)
            }
            (SessionThumbnailOrigin::ServerGeometry, Some(rev)) => {
                entry.geometry_revision.as_deref() == Some(rev)
            }
            (SessionThumbnailOrigin::ServerGeometry, None) => false,
        };
        if matches_geom {
            return (true, Some(entry.revision_tag()));
        }
    }
    drop(stored);
    match geom_rev {
        Some(rev) => (true, Some(format!("g-{rev}"))),
        None => (false, None),
    }
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/thumbnail",
    responses(
        (status = 200, description = "3D structure PNG preview of the session", content_type = "image/png"),
        (status = 304, description = "The preview did not change (ETag matched)"),
        (status = 404, description = "No active session or no renderable 3D geometry"),
    ),
    tag = "sessions"
)]
pub async fn get_thumbnail(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let if_none_match = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let thumbnail = current_thumbnail(&state).await?;
    Ok(build_png_response(thumbnail, if_none_match.as_deref()))
}

/// The client capture for the current geometry, or a server render of it.
pub(crate) async fn current_thumbnail(
    state: &AppState,
) -> Result<StoredSessionThumbnail, ApiError> {
    let (geom_rev, snapshot_for_render) = {
        let guard = state.current_live_state.read().await;
        let snapshot = guard
            .as_ref()
            .ok_or_else(crate::missing_current_live_workspace_error)?;
        let geom_rev = session_geometry_revision(snapshot);

        // Serve a cached client capture or server render if it matches this geometry revision.
        {
            let stored = state.session_thumbnail.read().await;
            if let Some(entry) = stored.as_ref() {
                let current_match = match (entry.origin, geom_rev.as_deref()) {
                    (SessionThumbnailOrigin::ClientViewport, None) => true,
                    (SessionThumbnailOrigin::ClientViewport, Some(rev)) => {
                        entry.geometry_revision.as_deref() == Some(rev)
                    }
                    (SessionThumbnailOrigin::ServerGeometry, Some(rev)) => {
                        entry.geometry_revision.as_deref() == Some(rev)
                    }
                    (SessionThumbnailOrigin::ServerGeometry, None) => false,
                };
                if current_match {
                    return Ok(entry.clone());
                }
            }
        }

        if geom_rev.is_none() {
            return Err(ApiError::not_found_with_code(
                "session_thumbnail_unavailable",
                "This session has no 3D geometry or captured preview yet.",
            ));
        }

        (geom_rev, snapshot.clone())
    };

    let png = tokio::task::spawn_blocking(move || render_session_3d_thumbnail(&snapshot_for_render))
        .await
        .map_err(|err| ApiError::internal(format!("thumbnail render task failed: {err}")))?
        .ok_or_else(|| {
            ApiError::not_found_with_code(
                "session_thumbnail_unavailable",
                "This session has no renderable 3D geometry yet.",
            )
        })?;

    let sha256 = fullmag_session::hex_sha256(&png);
    let rendered = StoredSessionThumbnail {
        sha256,
        png,
        colouring: "none".to_string(),
        origin: SessionThumbnailOrigin::ServerGeometry,
        geometry_revision: geom_rev.clone(),
    };

    let chosen = {
        let mut stored = state.session_thumbnail.write().await;
        let keep_existing_client = stored.as_ref().is_some_and(|existing| {
            existing.origin == SessionThumbnailOrigin::ClientViewport
                && existing.geometry_revision == geom_rev
        });
        if keep_existing_client {
            stored.as_ref().expect("checked above").clone()
        } else {
            *stored = Some(rendered.clone());
            rendered
        }
    };

    Ok(chosen)
}

#[utoipa::path(
    put,
    path = "/v2/sessions/current/thumbnail",
    request_body = SessionThumbnailUploadRequest,
    responses(
        (status = 200, description = "Stored client WebGL 3D thumbnail for the session", body = SessionThumbnailUploadResponse),
        (status = 400, description = "Invalid base64 PNG or colouring"),
        (status = 404, description = "No active session"),
    ),
    tag = "sessions"
)]
pub async fn put_thumbnail(
    State(state): State<Arc<AppState>>,
    Json(request): Json<SessionThumbnailUploadRequest>,
) -> Result<Json<SessionThumbnailUploadResponse>, ApiError> {
    let geom_rev = {
        let guard = state.current_live_state.read().await;
        let snapshot = guard
            .as_ref()
            .ok_or_else(crate::missing_current_live_workspace_error)?;
        session_geometry_revision(snapshot)
    };

    let colouring = request
        .colouring
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("none")
        .to_string();

    let png = STANDARD
        .decode(request.png_base64.trim().as_bytes())
        .map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_thumbnail",
                format!("invalid thumbnail base64 encoding: {error}"),
            )
        })?;

    validate_preview(&png, &colouring).map_err(|error| {
        ApiError::with_status_and_code(StatusCode::BAD_REQUEST, "invalid_thumbnail", error)
    })?;

    let sha256 = fullmag_session::hex_sha256(&png);
    let bytes = png.len() as u64;
    let stored_entry = StoredSessionThumbnail {
        sha256: sha256.clone(),
        png,
        colouring: colouring.clone(),
        origin: SessionThumbnailOrigin::ClientViewport,
        geometry_revision: geom_rev,
    };
    let thumbnail_revision = stored_entry.revision_tag();
    crate::run_result_preview::update_from_viewport(&state, &stored_entry).await;
    *state.session_thumbnail.write().await = Some(stored_entry);

    Ok(Json(SessionThumbnailUploadResponse {
        sha256,
        thumbnail_revision,
        colouring,
        bytes,
    }))
}

fn build_png_response(thumbnail: StoredSessionThumbnail, if_none_match: Option<&str>) -> Response {
    let etag = format!("\"{}\"", thumbnail.sha256);
    let not_modified = if_none_match.is_some_and(|candidates| {
        candidates
            .split(',')
            .map(|candidate| candidate.trim().trim_start_matches("W/"))
            .any(|candidate| candidate == etag || candidate == "*")
    });
    let mut response = if not_modified {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        (StatusCode::OK, thumbnail.png).into_response()
    };
    let headers = response.headers_mut();
    if !not_modified {
        headers.insert(header::CONTENT_TYPE, "image/png".parse().expect("static"));
    }
    headers.insert(
        header::ETAG,
        etag.parse().expect("hex digest is a valid header value"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        "private, max-age=0, must-revalidate".parse().expect("static"),
    );
    response
}

#[cfg(test)]
mod tests {
    mod fem;

    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    use crate::router_v2::middleware::session_target::wrap_with_session_target;
    use crate::router_v2::tests::test_app_state;

    fn test_snapshot(session_id: &str) -> SessionStateResponse {
        let req: crate::types::CurrentLiveSnapshotRequest =
            serde_json::from_value(serde_json::json!({ "session_id": session_id })).expect("req");
        let mut snap = crate::default_current_live_state(&req);
        snap.scene_document = None;
        snap.fem_mesh = None;
        snap.live_state = None;
        snap.metadata = None;
        snap
    }

    fn tiny_png() -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("header");
            writer.write_image_data(&[12, 180, 240]).expect("pixels");
        }
        bytes
    }

    #[tokio::test]
    async fn empty_session_returns_404_for_thumbnail_get() {
        let state = test_app_state();
        let snap = test_snapshot("s-empty");
        *state.current_live_state.write().await = Some(snap);

        let app = wrap_with_session_target(crate::router_v2::build_v2_router(), state);
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/v2/sessions/current/thumbnail")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn geometry_session_serves_auto_png_etag_and_accepts_client_override() {
        let state = test_app_state();
        let mut snap = test_snapshot("s-auto");
        snap.scene_document = Some(fullmag_authoring::SceneDocument {
            version: "scene.v2".to_string(),
            revision: 1,
            scene: fullmag_authoring::SceneMetadata {
                id: "s-auto".to_string(),
                name: "Auto thumb".to_string(),
                ..fullmag_authoring::SceneMetadata::default()
            },
            objects: vec![fullmag_authoring::SceneObject {
                id: "box-1".to_string(),
                name: "box-1".to_string(),
                role: "magnetic".to_string(),
                geometry: fullmag_authoring::SceneGeometry {
                    geometry_name: None,
                    source_asset: None,
                    geometry_kind: "Box".to_string(),
                    geometry_params: serde_json::json!({ "size": [100e-9, 50e-9, 10e-9] }),
                    bounds_min: None,
                    bounds_max: None,
                },
                transform: fullmag_authoring::Transform3D::default(),
                material_ref: "mat".to_string(),
                region_name: None,
                magnetization_ref: None,
                region_overrides: Default::default(),
                physics_stack: Vec::new(),
                object_mesh: None,
                mesh_override: None,
                regions: Vec::new(),
                allocated_region_ids: Vec::new(),
                material_parameter_fields: Vec::new(),
                voronoi_fields: Vec::new(),
                absorbing_boundary: None,
                notes: None,
                visible: true,
                locked: false,
                tags: Vec::new(),
                visualization_hint: Default::default(),
            }],
            study: fullmag_authoring::SceneStudyState::default(),
            ..fullmag_authoring::SceneDocument::default()
        });
        let session_id = snap.session.session_id.clone();
        let ctx = state.bound_session.clone();
        *ctx.current_live_state.write().await = Some(snap);
        state.insert_live_session(session_id.clone(), ctx, true);

        let app = wrap_with_session_target(crate::router_v2::build_v2_router(), state.clone());

        // 1. GET auto-rendered PNG via explicit session id
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/v2/sessions/{session_id}/thumbnail"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/png"
        );
        let etag = res
            .headers()
            .get(header::ETAG)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(body.starts_with(&fullmag_workspace::PNG_SIGNATURE));

        // 2. Conditional GET returns 304 Not Modified
        let res_304 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/v2/sessions/{session_id}/thumbnail"))
                    .header(header::IF_NONE_MATCH, &etag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_304.status(), StatusCode::NOT_MODIFIED);

        // 3. Invalid PUT is rejected with 400
        let bad_put = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/v2/sessions/current/thumbnail")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "png_base64": STANDARD.encode(b"not-a-png"),
                            "colouring": "none"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_put.status(), StatusCode::BAD_REQUEST);

        // 4. Valid PUT overrides auto-render with client WebGL PNG and updates revision
        let client_png = tiny_png();
        let put_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/v2/sessions/current/thumbnail")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "png_base64": STANDARD.encode(&client_png),
                            "colouring": "hsl-sphere"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_res.status(), StatusCode::OK);
        let put_json: SessionThumbnailUploadResponse = serde_json::from_slice(
            &axum::body::to_bytes(put_res.into_body(), usize::MAX)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(put_json.thumbnail_revision.starts_with("v-"));

        // 5. GET now returns the client PNG
        let res_after = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/v2/sessions/{session_id}/thumbnail"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_after.status(), StatusCode::OK);
        let bytes_after = axum::body::to_bytes(res_after.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(bytes_after.as_ref(), client_png.as_slice());

        // 6. list_sessions reports has_thumbnail=true and the client revision tag
        let axum::Json(list) =
            crate::router_v2::list_sessions(axum::extract::State(state)).await;
        let entry = list
            .sessions
            .iter()
            .find(|s| s.session_id == session_id)
            .expect("session listed");
        assert!(entry.has_thumbnail);
        assert_eq!(
            entry.thumbnail_revision.as_deref(),
            Some(put_json.thumbnail_revision.as_str())
        );
    }
}
