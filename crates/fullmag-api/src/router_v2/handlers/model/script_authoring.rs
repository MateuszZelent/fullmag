//! Bidirectional Python script authoring endpoints and DSL schema catalog (ADR 0090).

use std::sync::OnceLock;

use axum::http::HeaderMap;
use axum::response::Response;
use fullmag_script_cst::DslSchema;

use crate::error::ApiError;
use crate::router_v2::handlers::shared::{
    conditional_preencoded_json_response, stable_strong_etag,
};
use crate::schemas::status::ScriptAuthoringCapabilityMap;
use crate::types::SCENE_HISTORY_CAPACITY;

/// Embedded single-source DSL schema artifact generated from `packages/fullmag-py`
/// and `public_docs/site/python-api/**/*.source-map.json`, enriched at runtime with
/// the canonical `fullmag_quantities::quantity_catalog()`.
const EMBEDDED_DSL_SCHEMA_V1_JSON: &str = include_str!(
    "../../../../../../packages/fullmag-py/src/fullmag/runtime/dsl_schema.v1.json"
);

/// Process-lifetime cache of the quantity-enriched `dsl_schema.v1` catalog,
/// its finalized JSON payload bytes, and the strong HTTP `ETag` derived from
/// those final enriched bytes.
pub(crate) struct CachedDslSchema {
    pub schema: DslSchema,
    pub json_bytes: Vec<u8>,
    pub etag: String,
}

static CACHED_DSL_SCHEMA: OnceLock<Result<CachedDslSchema, String>> = OnceLock::new();

pub(crate) fn cached_enriched_dsl_schema() -> Result<&'static CachedDslSchema, ApiError> {
    let cached = CACHED_DSL_SCHEMA.get_or_init(|| build_cached_dsl_schema(EMBEDDED_DSL_SCHEMA_V1_JSON));
    cached
        .as_ref()
        .map_err(|message| ApiError::internal(message.clone()))
}

fn build_cached_dsl_schema(raw_json: &str) -> Result<CachedDslSchema, String> {
    let mut schema = DslSchema::from_json_str_enriched(raw_json)
        .map_err(|error| format!("failed to parse embedded dsl_schema.v1.json: {error}"))?;

    // Compute `schema_sha256` from the POST-enrichment payload (with canonical
    // `fullmag_quantities::quantity_catalog()` merged), never reusing Python's
    // pre-enrichment hash where `quantities` is empty.
    schema.schema_sha256.clear();
    let content_bytes = serde_json::to_vec(&schema)
        .map_err(|error| format!("failed to serialize enriched dsl_schema.v1 for hashing: {error}"))?;
    schema.schema_sha256 = crate::script::sha256_hex(&content_bytes);

    // Serialize the final HTTP JSON payload bytes and derive the HTTP `ETag`
    // directly from those exact bytes so any change to either Python DSL metadata
    // or Rust `quantity_catalog()` invalidates browser caches immediately.
    let json_bytes = serde_json::to_vec(&schema)
        .map_err(|error| format!("failed to serialize final enriched dsl_schema.v1: {error}"))?;
    let payload_sha256 = crate::script::sha256_hex(&json_bytes);
    let etag = stable_strong_etag(&payload_sha256);

    Ok(CachedDslSchema {
        schema,
        json_bytes,
        etag,
    })
}

pub(crate) fn script_authoring_capabilities() -> ScriptAuthoringCapabilityMap {
    ScriptAuthoringCapabilityMap {
        contract_version: "script-authoring-capabilities.v1".to_string(),
        dsl_schema_version: "dsl_schema.v1".to_string(),
        dsl_schema_endpoint: "/v2/platform/dsl-schema".to_string(),
        surgical_sync: true,
        cst_analysis: true,
        paired_restore: true,
        authoritative_s2_compute: true,
        scene_history_capacity: SCENE_HISTORY_CAPACITY,
    }
}

#[utoipa::path(
    get,
    path = "/v2/platform/dsl-schema",
    responses(
        (status = 200, description = "Single-source dsl_schema.v1 catalog enriched with canonical QuantitySpec entries", body = DslSchema),
        (status = 304, description = "DSL schema catalog not modified for the supplied ETag"),
    ),
    tag = "platform"
)]
pub async fn get_dsl_schema(headers: HeaderMap) -> Result<Response, ApiError> {
    let cached = cached_enriched_dsl_schema()?;
    Ok(conditional_preencoded_json_response(
        &headers,
        &cached.etag,
        cached.json_bytes.as_slice(),
    ))
}

#[cfg(test)]
mod script_authoring_state {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{header, Method, Request, StatusCode};
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    use crate::router_v2::build_v2_router;
    use crate::router_v2::middleware::development_admission::mutation_admission_middleware;
    use crate::schemas::realtime::{
        LiveRealtimeServerEvent, RealtimeResourceName, RealtimeResourceRevisionMap,
    };
    use crate::types::SCENE_HISTORY_CAPACITY;

    async fn response_bytes(response: axum::response::Response) -> Vec<u8> {
        crate::router_v2::tests::body_bytes(response).await
    }

    #[tokio::test]
    async fn dsl_schema_returns_enriched_catalog_with_post_enrichment_etag_and_304_without_session()
    {
        let state = crate::router_v2::tests::test_app_state();
        let app = build_v2_router().with_state(state);

        // Works with zero active session.
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/platform/dsl-schema")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let etag = response
            .headers()
            .get(header::ETAG)
            .expect("ETag header must be present")
            .to_str()
            .expect("valid UTF-8 ETag")
            .to_string();
        assert!(etag.starts_with('"') && etag.ends_with('"'));

        let body = response_bytes(response).await;
        let expected_etag = stable_strong_etag(&crate::script::sha256_hex(&body));
        assert_eq!(
            etag, expected_etag,
            "ETag must be derived from the FINAL enriched HTTP JSON payload bytes"
        );

        let payload: serde_json::Value =
            serde_json::from_slice(&body).expect("response must be valid JSON");
        assert_eq!(payload["schema_version"], "dsl_schema.v1");

        // Post-enrichment `schema_sha256` must differ from Python's raw pre-enrichment hash.
        let raw_python: serde_json::Value =
            serde_json::from_str(EMBEDDED_DSL_SCHEMA_V1_JSON).expect("embedded JSON valid");
        assert_ne!(
            payload["schema_sha256"], raw_python["schema_sha256"],
            "enriched schema_sha256 must not reuse raw Python pre-enrichment hash"
        );

        // Dynamic enrichment matches canonical `fullmag_quantities::quantity_catalog()`.
        let expected_qty_len = fullmag_quantities::quantity_catalog().len();
        let quantities = payload["quantities"]
            .as_array()
            .expect("quantities array must be populated");
        assert_eq!(quantities.len(), expected_qty_len);
        assert!(expected_qty_len > 0);

        // Verify key DSL command metadata (`study.b_ext` with `deg` angle units).
        let b_ext_params = payload["commands"]["study.b_ext"]["params"]
            .as_array()
            .expect("study.b_ext params must exist");
        assert!(
            b_ext_params
                .iter()
                .any(|p| p["unit"].as_str() == Some("deg")),
            "study.b_ext should expose deg unit metadata"
        );

        // Conditional request with matching ETag returns 304 Not Modified with empty body.
        let not_modified = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/platform/dsl-schema")
                    .header(header::IF_NONE_MATCH, etag.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(
            not_modified
                .headers()
                .get(header::ETAG)
                .and_then(|v| v.to_str().ok()),
            Some(etag.as_str())
        );
        assert!(response_bytes(not_modified).await.is_empty());
    }

    #[tokio::test]
    async fn dsl_schema_permitted_under_frozen_development_admission_and_cold_diagnostic_mode() {
        let state = crate::router_v2::tests::test_app_state();
        let freeze = state
            .development_admission
            .begin_freeze()
            .await
            .expect("freeze should succeed");

        let app = build_v2_router()
            .with_state(state.clone())
            .layer(axum::middleware::from_fn_with_state(
                state,
                mutation_admission_middleware,
            ));

        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/platform/dsl-schema")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "GET /v2/platform/dsl-schema must remain readable during workspace freeze"
        );
        drop(freeze);

        let cold_app = Router::new()
            .route("/v2/platform/dsl-schema", get(get_dsl_schema))
            .layer(axum::middleware::from_fn(
                crate::cold_runtime_diagnostic_only_middleware,
            ));
        let cold_response = cold_app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/platform/dsl-schema")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            cold_response.status(),
            StatusCode::OK,
            "GET /v2/platform/dsl-schema must remain readable in cold diagnostic mode"
        );
    }

    #[tokio::test]
    async fn put_model_script_returns_405_method_not_allowed() {
        let (app, _script_path) =
            crate::router_v2::tests::test_router_with_scene_document_and_script_file().await;

        let put_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri("/v2/sessions/current/model/script")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            put_response.status(),
            StatusCode::METHOD_NOT_ALLOWED,
            "undocumented PUT /v2/sessions/current/model/script must return 405 Method Not Allowed"
        );

        let get_response = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/sessions/current/model/script")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn scratch_session_lazily_generates_starter_script_emits_thin_ws_and_exposes_status() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let ws_dir = std::env::temp_dir().join(format!(
            "fullmag-api-scratch-script-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&ws_dir).expect("workspace dir");
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned state");
            state_mut.current_workspace_root = ws_dir.clone();
        }
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.session.script_path.clear();
            snapshot.session.problem_name = "scratch_demo".to_string();
            snapshot.session.requested_backend = "fdm".to_string();
            snapshot.session.requested_device = "cpu".to_string();
            snapshot.session.requested_precision = "double".to_string();
            snapshot.scene_document = None;
            snapshot.applied_script = None;
            snapshot.script_revision = 0;
        }

        let mut ws_rx = state.current_live_realtime_events.subscribe();
        let app = build_v2_router().with_state(state.clone());

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/sessions/current/model/script")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "scratch session (origin: none) must lazily generate a starter script instead of 400"
        );
        let body: serde_json::Value =
            serde_json::from_slice(&response_bytes(response).await).unwrap();

        let source = body["source"].as_str().expect("source string");
        assert!(source.contains("import fullmag as fm"));
        assert!(source.contains("study = fm.study(\"scratch_demo\")"));
        assert_eq!(body["origin"], "generated");
        assert_eq!(body["canonical"], true);
        assert_eq!(body["script_revision"], 1);
        assert_eq!(body["disk_write_policy"], "direct");
        assert_eq!(body["unsaved_to_disk"], false);
        assert_eq!(body["disk_drift"], false);
        assert_eq!(body["unpatched_scene_drift"], false);
        let binding_id = body["script_binding_id"]
            .as_str()
            .expect("script_binding_id must be present");
        assert!(binding_id.starts_with("bind-"));
        assert!(body["binding_revision"].as_u64().unwrap_or(0) >= 1);
        let expected_sha = crate::script::sha256_hex(source.as_bytes());
        assert_eq!(body["source_sha256"], expected_sha);
        assert_eq!(body["disk_sha256"], expected_sha);
        assert!(body["bindings"].is_array());

        // Verify thin WS `RealtimeResourceName::Script` invalidation emitted WITHOUT script body.
        let ws_record = ws_rx
            .try_recv()
            .expect("script revision bump must emit a thin WS invalidation event");
        assert!(
            !ws_record.json.contains("import fullmag as fm"),
            "WS invalidation frame must never carry script body content"
        );
        let ws_event: LiveRealtimeServerEvent =
            serde_json::from_str(&ws_record.json).expect("valid realtime WS event");
        match ws_event {
            LiveRealtimeServerEvent::ResourceBatchChanged { payload, .. } => {
                assert_eq!(payload.changes.len(), 1);
                assert!(matches!(
                    payload.changes[0].resource,
                    RealtimeResourceName::Script
                ));
                assert_eq!(payload.changes[0].revision, 1);
                assert_eq!(
                    payload.changes[0].recommended_fetch.as_deref(),
                    Some("/v2/sessions/current/model/script")
                );
            }
            other => panic!("expected ResourceBatchChanged for Script, got {other:?}"),
        }

        // Verify `/v2/sessions/current/status` exposes `resources.script_revision` & `capabilities.script_authoring`.
        let status_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/sessions/current/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(status_resp.status(), StatusCode::OK);
        let status_json: serde_json::Value =
            serde_json::from_slice(&response_bytes(status_resp).await).unwrap();
        assert_eq!(status_json["resources"]["script_revision"], 1);
        assert_eq!(
            status_json["capabilities"]["script_authoring"]["dsl_schema_version"],
            "dsl_schema.v1"
        );
        assert_eq!(
            status_json["capabilities"]["script_authoring"]["dsl_schema_endpoint"],
            "/v2/platform/dsl-schema"
        );
        assert_eq!(
            status_json["capabilities"]["script_authoring"]["scene_history_capacity"],
            SCENE_HISTORY_CAPACITY
        );
        assert_eq!(
            status_json["capabilities"]["script_authoring"]["surgical_sync"],
            true
        );

        // Verify SCENE_AHEAD drift is preserved: advancing live `scene_document.revision`
        // after `applied_script` was recorded must still report `applied.scene_revision`
        // on `GET /v2/sessions/current/model/script` (never masking drift with live revision).
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            let mut scene = crate::router_v2::tests::sample_scene_document();
            scene.revision = 9;
            snapshot.scene_document = Some(scene);
            if let Some(applied) = snapshot.applied_script.as_mut() {
                applied.scene_revision = 5;
            }
        }
        let drift_app = build_v2_router().with_state(state.clone());
        let drift_resp = drift_app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/sessions/current/model/script")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(drift_resp.status(), StatusCode::OK);
        let drift_json: serde_json::Value =
            serde_json::from_slice(&response_bytes(drift_resp).await).unwrap();
        assert_eq!(
            drift_json["scene_revision"], 5,
            "GET /model/script must report applied.scene_revision (5), not live scene_document.revision (9)"
        );

        let _ = std::fs::remove_dir_all(&ws_dir);
    }

    #[tokio::test]
    async fn scene_history_ring_buffer_retains_latest_32_revisions_and_tracks_binding_identity() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let initial_scene = crate::router_v2::tests::sample_scene_document();
        let initial_rev = initial_scene.revision;
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.scene_document = Some(initial_scene);
        }

        // Commit 35 consecutive scene revisions through the real commit path.
        let mut latest_rev = initial_rev;
        for step in 0..35u64 {
            let ctx = crate::capture_current_live_request_context(&state)
                .await
                .expect("capture context");
            let mut next = state
                .current_live_state
                .read()
                .await
                .as_ref()
                .and_then(|s| s.scene_document.clone())
                .expect("scene present");
            next.scene.name = format!("rev_step_{step}");
            let committed =
                crate::commit_current_live_scene_document_for_context(&state, &ctx, next)
                    .await
                    .expect("commit should succeed");
            latest_rev = committed.revision;
        }

        let mut guard = state.current_live_state.write().await;
        let snapshot = guard.as_mut().expect("active session");
        assert_eq!(
            snapshot.scene_history.len(),
            SCENE_HISTORY_CAPACITY,
            "ring buffer must cap strictly at 32 revisions"
        );
        assert_eq!(
            snapshot.scene_history.back().map(|s| s.revision),
            Some(latest_rev)
        );
        assert_eq!(
            snapshot.scene_history.front().map(|s| s.revision),
            Some(latest_rev - (SCENE_HISTORY_CAPACITY as u64 - 1))
        );
        assert!(
            snapshot.scene_revision_in_history(initial_rev).is_none(),
            "evicted revision beyond 32-rev window must not remain in ring buffer"
        );
        assert!(
            snapshot
                .scene_revision_in_history(latest_rev - 10)
                .is_some(),
            "recent revision within 32-rev window must be retrievable"
        );

        // Two distinct files with identical content must yield distinct `script_binding_id`s,
        // and rebinding a session to a different file must advance `binding_revision`.
        let ws = std::env::temp_dir().join(format!("fullmag-bind-test-{}", uuid::Uuid::new_v4()));
        let file_a = ws.join("a.py");
        let file_b = ws.join("b.py");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(&file_a, "import fullmag as fm\n").unwrap();
        std::fs::write(&file_b, "import fullmag as fm\n").unwrap();

        snapshot.session.script_path = file_a.display().to_string();
        let (bind_a, rev_a) = snapshot.ensure_script_binding_identity(&ws);
        let (bind_a_again, rev_a_again) = snapshot.ensure_script_binding_identity(&ws);
        assert_eq!(bind_a, bind_a_again);
        assert_eq!(rev_a, rev_a_again);

        snapshot.session.script_path = file_b.display().to_string();
        let (bind_b, rev_b) = snapshot.ensure_script_binding_identity(&ws);
        assert_ne!(
            bind_a, bind_b,
            "distinct files with identical bytes must have distinct script_binding_id"
        );
        assert_eq!(
            rev_b,
            rev_a + 1,
            "rebinding session to another file must bump binding_revision"
        );

        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn realtime_revision_map_serializes_script_revision_as_integer_and_diffs_changes() {
        let mut prev = RealtimeResourceRevisionMap {
            topology_revision: 1,
            field_catalog_revision: 1,
            field_revision: 1,
            field_quantity_revisions: BTreeMap::new(),
            slice_revision: 1,
            artifact_revision: 1,
            command_completion_revision: 1,
            fields_revision: 1,
            scalars_revision: 1,
            domain_generation_id: "1".to_string(),
            artifacts_revision: 1,
            engine_log_revision: 1,
            solver_profile_revision: 1,
            display_revision: 1,
            workspace_revision: 1,
            mesh_revision: 1,
            region_membership_revision: 1,
            mesh_build_revision: 1,
            commands_revision: 1,
            stages_revision: 1,
            simulation_preparation_revision: 1,
            scene_revision: Some(1),
            script_revision: 0,
            visualization_state_revision: 1,
        };
        let encoded = serde_json::to_value(&prev).expect("serialize revision map");
        assert!(
            encoded["script_revision"].is_u64(),
            "script_revision must serialize as non-null integer matching AsyncAPI"
        );
        assert_eq!(encoded["script_revision"], 0);

        let mut next = prev.clone();
        next.script_revision = 2;
        let state = crate::CurrentLiveRealtimeState {
            session_id: "s-1".to_string(),
            run_id: None,
            revisions: next.clone(),
            mesh_resource_fetches: Vec::new(),
            runtime_active: false,
            diagnostics_revision: 0,
        };
        let diff = crate::current_live_realtime_changes_since(&state, Some(&prev));
        assert_eq!(diff.len(), 1);
        assert!(matches!(diff[0].resource, RealtimeResourceName::Script));
        assert_eq!(diff[0].revision, 2);
        assert_eq!(
            diff[0].recommended_fetch.as_deref(),
            Some("/v2/sessions/current/model/script")
        );

        // No duplicate change when script_revision did not change.
        prev.script_revision = 2;
        let empty_diff = crate::current_live_realtime_changes_since(&state, Some(&prev));
        assert!(empty_diff.is_empty());
    }
}
