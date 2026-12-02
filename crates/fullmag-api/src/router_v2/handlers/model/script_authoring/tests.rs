//! Tests for Plan C Tasks 5 & 6 (`script_authoring_state` and `script_authoring_routes`).

use super::*;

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

mod script_authoring_routes {
    use super::*;
    use std::io::Read;
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{header, Method, Request, StatusCode};
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use fullmag_script_cst::{DetectedStyle, DomainFragmentProvider, ScriptSurface};
    use serde_json::{json, Value};
    use tower::ServiceExt;

    use crate::router_v2::build_v2_router;
    use crate::router_v2::middleware::session_scope;
    use crate::schemas::realtime::{LiveRealtimeServerEvent, RealtimeResourceName};

    async fn json_body(response: axum::response::Response) -> Value {
        let bytes = crate::router_v2::tests::body_bytes(response).await;
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "invalid JSON body ({e}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    }

    async fn session_scope_header_for(state: &Arc<AppState>) -> String {
        let guard = state.current_live_state.read().await;
        let snapshot = guard.as_ref().expect("active session");
        crate::current_live_publisher_scope_header(state, snapshot)
    }

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[tokio::test]
    async fn analyze_and_patch_never_execute_python_and_work_while_run_locked() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let ws_dir = unique_temp_dir("fullmag-analyze-patch-runlock");
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            // Point repo_root to a nonexistent path so any accidental Python spawn fails loudly.
            state_mut.repo_root = ws_dir.join("nonexistent-repo-root");
            state_mut.current_workspace_root = ws_dir.clone();
        }

        let script = r#"import fullmag as fm
raise RuntimeError("MUST NEVER EXECUTE DURING ANALYZE OR PATCH")

# %% Parameters
MS_PY = 800e3

# %% Geometry
study = fm.study("run_locked_demo")
body = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.01
"#;

        let mut base_scene = crate::router_v2::tests::sample_scene_document();
        base_scene.revision = 4;
        let mut target_scene = base_scene.clone();
        target_scene.revision = 5;
        target_scene.materials[0].properties.ms = Some(920e3);

        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            // Simulate active RUN_LOCKED solver state.
            snapshot.runtime_status.is_busy = true;
            snapshot.runtime_status.code = "running".to_string();
            snapshot.record_scene_history(base_scene.clone());
            snapshot.record_scene_history(target_scene.clone());
            snapshot.scene_document = Some(target_scene.clone());
            snapshot.script_revision = 2;
            let cached = cached_enriched_dsl_schema().unwrap();
            let init_analysis = analyze_script_with_path(script, None, None, &cached.schema, None);
            snapshot.applied_script = Some(AppliedScriptSnapshot {
                source: script.to_string(),
                source_sha256: crate::script::sha256_hex(script.as_bytes()),
                disk_sha256_at_apply: None,
                scene_revision: 4,
                bindings: init_analysis.bindings,
                runtime_trace: Vec::new(),
                unpatched_scene_drift: false,
                dependency_fingerprints: BTreeMap::new(),
            });
        }

        let app = build_v2_router().with_state(state.clone());

        // 1. POST /model/script/analyze succeeds under RUN_LOCKED without executing Python.
        let cursor_pos = script.find("body.Ms = 800e3").unwrap() + 6;
        let analyze_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/analyze")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": script,
                            "cursor_byte": cursor_pos,
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(analyze_resp.status(), StatusCode::OK);
        let analyze_json = json_body(analyze_resp).await;
        assert_eq!(analyze_json["matches_applied"], true);
        assert_eq!(analyze_json["script_revision"], 2);
        assert_eq!(analyze_json["analysis"]["cells"].as_array().unwrap().len(), 2);
        assert_eq!(
            analyze_json["analysis"]["cursor_context"]["kind"],
            "command"
        );
        assert_eq!(
            analyze_json["analysis"]["cursor_context"]["entity_id"],
            "body"
        );

        // 2. POST /model/script/patch via 32-rev ring buffer (`target_scene_revision: 5`)
        //    computes exact surgical TextEdit for `800e3 -> 920e3` under RUN_LOCKED!
        let patch_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "mode": "preview",
                            "target_scene_revision": 5
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(patch_resp.status(), StatusCode::OK);
        let patch_json = json_body(patch_resp).await;
        assert_eq!(patch_json["base_scene_revision"], 4);
        assert_eq!(patch_json["target_scene_revision"], 5);
        assert_eq!(patch_json["result"]["applied_ops"], 1);
        let patched = patch_json["result"]["patched_source"]
            .as_str()
            .expect("patched source");
        assert!(patched.contains("body.Ms = 920e3"));
        assert!(patched.contains("raise RuntimeError"));

        // 3. POST /model/script/patch `mode: "rebase_check"` with disjoint vs overlapping edited range.
        let aex_start = script.find("body.Aex = 13e-12").unwrap();
        let aex_end = aex_start + "body.Aex = 13e-12".len();
        let ms_start = script.find("800e3\nbody.Aex").unwrap();
        let ms_end = ms_start + "800e3".len();

        let disjoint_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": script,
                            "mode": "rebase_check",
                            "proposed_target_paths": [{
                                "scope": "base",
                                "entity_id": "body",
                                "field_path": "Ms",
                                "value": 950e3
                            }],
                            "edited_ranges": [{ "start": aex_start, "end": aex_end }]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(disjoint_resp.status(), StatusCode::OK);
        let disjoint_json = json_body(disjoint_resp).await;
        assert_eq!(disjoint_json["result"]["rebase_safe"], true);

        let overlap_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": script,
                            "mode": "rebase_check",
                            "proposed_target_paths": [{
                                "scope": "base",
                                "entity_id": "body",
                                "field_path": "Ms",
                                "value": 950e3
                            }],
                            "edited_ranges": [{ "start": ms_start, "end": ms_end }]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(overlap_resp.status(), StatusCode::OK);
        let overlap_json = json_body(overlap_resp).await;
        assert_eq!(overlap_json["result"]["rebase_safe"], false);
        assert!(
            !overlap_json["result"]["rebase_conflicts"]
                .as_array()
                .unwrap()
                .is_empty()
        );

        // 4. Delete entity preview runs 10-surface scan purely in Rust.
        let del_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": script,
                            "mode": "preview",
                            "delete_entity_preview": {
                                "entity_id": "body",
                                "handle_var": "body",
                                "region_ids": []
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_resp.status(), StatusCode::OK);
        let del_json = json_body(del_resp).await;
        assert_eq!(del_json["result"]["delete_preview"]["entity_id"], "body");

        let _ = fs::remove_dir_all(&ws_dir);
    }

    #[tokio::test]
    async fn apply_enforces_scope_pin_r3_consent_binding_run_lock_and_executes_with_provenance() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let root = unique_temp_dir("fullmag-apply-route");
        let user_dir = root.join("user");
        let ws_dir = root.join("workspace");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&ws_dir).unwrap();

        // Create a relative helper module beside the script to verify `source_path.parent()`
        // preservation AND Integration Risk #1 `dependency_fingerprints` capture!
        let helper_mod = user_dir.join("local_params.py");
        let helper_bytes = b"MS_HELPER = 810e3\n";
        fs::write(&helper_mod, helper_bytes).unwrap();

        let file_a = user_dir.join("study_a.py");
        let file_b = user_dir.join("study_b.py");
        let initial_disk = r#"import fullmag as fm
study = fm.study("disk_original")
study.engine("fdm")
study.device("cpu", precision="double")
study.cell(10e-9, 10e-9, 5e-9)
body = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1, 0, 0)
study.stages.add_relax(max_steps=10, dt=1e-13)
"#;
        // Write identical bytes to both file_a and file_b!
        fs::write(&file_a, initial_disk).unwrap();
        fs::write(&file_b, initial_disk).unwrap();

        let pin_token = "0123456789abcdef0123456789abcdef";
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.current_workspace_root = ws_dir.clone();
            state_mut.local_compute_operator_token = Some(Arc::<str>::from(pin_token));
        }

        let (binding_a, rev_a) = {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.session.script_path = file_a.display().to_string();
            let mut scene = crate::router_v2::tests::sample_scene_document();
            scene.revision = 3;
            snapshot.scene_document = Some(scene);
            snapshot.script_revision = 1;
            snapshot.ensure_script_binding_identity(&ws_dir)
        };

        let edited_source = r#"import fullmag as fm
from local_params import MS_HELPER

study = fm.study("applied_with_helper")
study.engine("fdm")
study.device("cpu", precision="double")
study.cell(10e-9, 10e-9, 5e-9)
body = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="body")
body.Ms = MS_HELPER
body.Aex = 13e-12
body.alpha = 0.02
body.m = fm.texture.uniform(1, 0, 0)
study.stages.add_relax(max_steps=10, dt=1e-13)
"#;
        let edited_sha = crate::script::sha256_hex(edited_source.as_bytes());
        let scope_hdr = session_scope_header_for(&state).await;
        let app = build_v2_router().with_state(state.clone());

        // 1. Missing x-fullmag-session-scope -> 400.
        let r1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/apply")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(AUTHORING_PIN_HEADER, pin_token)
                    .body(Body::from(
                        json!({
                            "source": edited_source,
                            "base_scene_revision": 3,
                            "consent": {
                                "executed_by_user": true,
                                "script_sha256": edited_sha,
                                "script_binding_id": binding_a,
                                "binding_revision": rev_a
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::BAD_REQUEST);
        assert_eq!(json_body(r1).await["code"], "missing_session_scope");

        // 2. Missing desktop/Tauri authoring pin -> 403.
        let r2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/apply")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .body(Body::from(
                        json!({
                            "source": edited_source,
                            "base_scene_revision": 3,
                            "consent": {
                                "executed_by_user": true,
                                "script_sha256": edited_sha,
                                "script_binding_id": binding_a,
                                "binding_revision": rev_a
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::FORBIDDEN);
        assert_eq!(json_body(r2).await["code"], "script_authoring_pin_required");

        // 3. Consent `executed_by_user: false` -> 400.
        let r3 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/apply")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .header(AUTHORING_PIN_HEADER, pin_token)
                    .body(Body::from(
                        json!({
                            "source": edited_source,
                            "base_scene_revision": 3,
                            "consent": {
                                "executed_by_user": false,
                                "script_sha256": edited_sha,
                                "script_binding_id": binding_a,
                                "binding_revision": rev_a
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::BAD_REQUEST);
        assert_eq!(json_body(r3).await["code"], "script_consent_required");

        // 4. Consent `script_sha256` mismatch -> 400.
        let r4 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/apply")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .header(AUTHORING_PIN_HEADER, pin_token)
                    .body(Body::from(
                        json!({
                            "source": edited_source,
                            "base_scene_revision": 3,
                            "consent": {
                                "executed_by_user": true,
                                "script_sha256": "0000000000000000000000000000000000000000000000000000000000000000",
                                "script_binding_id": binding_a,
                                "binding_revision": rev_a
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r4.status(), StatusCode::BAD_REQUEST);
        assert_eq!(json_body(r4).await["code"], "script_consent_sha256_mismatch");

        // 5. Rebinding session to `file_b` (even with IDENTICAL bytes!) rejects stale
        //    `consent(binding_a, rev_a)` with 409 `script_binding_changed`!
        let (binding_b, rev_b) = {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.session.script_path = file_b.display().to_string();
            snapshot.ensure_script_binding_identity(&ws_dir)
        };
        assert_ne!(binding_a, binding_b);
        assert_eq!(rev_b, rev_a + 1);

        let r5 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/apply")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .header(AUTHORING_PIN_HEADER, pin_token)
                    .body(Body::from(
                        json!({
                            "source": edited_source,
                            "base_scene_revision": 3,
                            "consent": {
                                "executed_by_user": true,
                                "script_sha256": edited_sha,
                                "script_binding_id": binding_a,
                                "binding_revision": rev_a
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r5.status(), StatusCode::CONFLICT);
        assert_eq!(json_body(r5).await["code"], "script_binding_changed");

        // 6. Stale `base_scene_revision` -> 409 `scene_stale_revision`.
        let r6 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/apply")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .header(AUTHORING_PIN_HEADER, pin_token)
                    .body(Body::from(
                        json!({
                            "source": edited_source,
                            "base_scene_revision": 999,
                            "consent": {
                                "executed_by_user": true,
                                "script_sha256": edited_sha,
                                "script_binding_id": binding_b,
                                "binding_revision": rev_b
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r6.status(), StatusCode::CONFLICT);
        assert_eq!(json_body(r6).await["code"], "scene_stale_revision");

        // 7. Active run lock -> 409 `accepted_execution_input_locked` on physical change.
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.runtime_status.is_busy = true;
            snapshot.runtime_status.code = "running".to_string();
        }
        let r7 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/apply")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .header(AUTHORING_PIN_HEADER, pin_token)
                    .body(Body::from(
                        json!({
                            "source": edited_source,
                            "base_scene_revision": 3,
                            "consent": {
                                "executed_by_user": true,
                                "script_sha256": edited_sha,
                                "script_binding_id": binding_b,
                                "binding_revision": rev_b
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r7.status(), StatusCode::CONFLICT);
        assert_eq!(
            json_body(r7).await["code"],
            "accepted_execution_input_locked"
        );

        // 8. Unlock run and execute valid Apply -> commits S3 + S2_applied + provenance + deps!
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.runtime_status.is_busy = false;
            snapshot.runtime_status.code = "awaiting_command".to_string();
        }
        let mut ws_rx = state.current_live_realtime_events.subscribe();
        let r8 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/apply")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .header(AUTHORING_PIN_HEADER, pin_token)
                    .body(Body::from(
                        json!({
                            "source": edited_source,
                            "base_scene_revision": 3,
                            "consent": {
                                "executed_by_user": true,
                                "script_sha256": edited_sha,
                                "script_binding_id": binding_b,
                                "binding_revision": rev_b
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = r8.status();
        let body = json_body(r8).await;
        assert_eq!(status, StatusCode::OK, "valid apply failed: {body:?}");
        assert_eq!(body["scene_revision"], 4);
        assert_eq!(body["script_revision"], 2);
        assert_eq!(body["script_binding_id"], binding_b);
        assert_eq!(body["binding_revision"], rev_b);
        assert_eq!(body["source_sha256"], edited_sha);
        assert_eq!(body["unsaved_to_disk"], true);
        assert_eq!(body["unpatched_scene_drift"], false);
        assert!(
            !body["bindings"].as_array().unwrap().is_empty(),
            "apply must return dual-provenance CST bindings"
        );
        // Verify original user file on disk stayed byte-identical (R4).
        assert_eq!(fs::read_to_string(&file_b).unwrap(), initial_disk);
        // Verify local imported dependency `local_params.py` was fingerprinted for Task 7 (Integration Risk #1).
        {
            let guard = state.current_live_state.read().await;
            let applied = guard
                .as_ref()
                .unwrap()
                .applied_script
                .as_ref()
                .expect("S2_applied stored");
            assert!(
                applied.dependency_fingerprints.contains_key("local_params.py"),
                "local imported module must be fingerprinted: {:?}",
                applied.dependency_fingerprints
            );
        }

        // Verify thin WS invalidation contains SceneDocument + Script, NEVER script body.
        let ws_record = ws_rx.try_recv().expect("WS batch emitted on apply");
        assert!(!ws_record.json.contains("MS_HELPER"));
        let ws_event: LiveRealtimeServerEvent = serde_json::from_str(&ws_record.json).unwrap();
        match ws_event {
            LiveRealtimeServerEvent::ResourceBatchChanged { payload, .. } => {
                assert!(payload
                    .changes
                    .iter()
                    .any(|c| matches!(c.resource, RealtimeResourceName::SceneDocument)));
                assert!(payload
                    .changes
                    .iter()
                    .any(|c| matches!(c.resource, RealtimeResourceName::Script) && c.revision == 2));
            }
            other => panic!("expected ResourceBatchChanged, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn restore_atomically_restores_scene_and_s2_applied_without_executing_python() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let ws_dir = unique_temp_dir("fullmag-restore-route");
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            // Nonexistent repo_root proves zero Python subprocess is invoked!
            state_mut.repo_root = ws_dir.join("nonexistent-repo-root");
            state_mut.current_workspace_root = ws_dir.clone();
        }

        let mut scene_rev_4 = crate::router_v2::tests::sample_scene_document();
        scene_rev_4.revision = 4;
        scene_rev_4.scene.name = "historical_rev_4".to_string();

        let mut scene_rev_5 = scene_rev_4.clone();
        scene_rev_5.revision = 5;
        scene_rev_5.scene.name = "current_rev_5".to_string();
        scene_rev_5.materials[0].properties.ms = Some(950e3);

        let historical_source =
            "import fullmag as fm\nraise RuntimeError('MUST NEVER EXEC ON RESTORE')\nstudy = fm.study('historical_rev_4')\n";
        let historical_sha = crate::script::sha256_hex(historical_source.as_bytes());
        let current_source = "import fullmag as fm\nstudy = fm.study('current_rev_5')\n";

        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.record_scene_history(scene_rev_4.clone());
            snapshot.record_scene_history(scene_rev_5.clone());
            snapshot.scene_document = Some(scene_rev_5.clone());
            snapshot.script_revision = 3;
            snapshot.applied_script = Some(AppliedScriptSnapshot {
                source: current_source.to_string(),
                source_sha256: crate::script::sha256_hex(current_source.as_bytes()),
                disk_sha256_at_apply: None,
                scene_revision: 5,
                bindings: Vec::new(),
                runtime_trace: Vec::new(),
                unpatched_scene_drift: false,
                dependency_fingerprints: BTreeMap::new(),
            });
        }

        let scope_hdr = session_scope_header_for(&state).await;
        let app = build_v2_router().with_state(state.clone());

        // 1. Bad sha256 -> 400.
        let bad_sha = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/restore")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .body(Body::from(
                        json!({
                            "expected_scene_revision": 5,
                            "expected_script_revision": 3,
                            "target_scene_revision": 4,
                            "applied_source": historical_source,
                            "applied_source_sha256": "deadbeef"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_sha.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            json_body(bad_sha).await["code"],
            "script_restore_sha256_mismatch"
        );

        // 2. Stale expected_scene_revision or expected_script_revision -> 409.
        let bad_rev = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/restore")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .body(Body::from(
                        json!({
                            "expected_scene_revision": 5,
                            "expected_script_revision": 99,
                            "target_scene_revision": 4,
                            "applied_source": historical_source,
                            "applied_source_sha256": historical_sha
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_rev.status(), StatusCode::CONFLICT);
        assert_eq!(json_body(bad_rev).await["code"], "script_revision_mismatch");

        // 3. Blocked under RUN_LOCKED -> 409 accepted_execution_input_locked.
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.runtime_status.is_busy = true;
            snapshot.runtime_status.code = "running".to_string();
        }
        let locked_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/restore")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .body(Body::from(
                        json!({
                            "expected_scene_revision": 5,
                            "expected_script_revision": 3,
                            "target_scene_revision": 4,
                            "applied_source": historical_source,
                            "applied_source_sha256": historical_sha
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(locked_resp.status(), StatusCode::CONFLICT);
        assert_eq!(
            json_body(locked_resp).await["code"],
            "accepted_execution_input_locked"
        );

        // 4. Valid atomic restore -> restores BOTH SceneDocument (rev 6) and S2_applied (rev 4),
        //    emits thin WS invalidation for BOTH SceneDocument and Script!
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.runtime_status.is_busy = false;
            snapshot.runtime_status.code = "awaiting_command".to_string();
        }
        let mut ws_rx = state.current_live_realtime_events.subscribe();
        let ok_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/restore")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .body(Body::from(
                        json!({
                            "expected_scene_revision": 5,
                            "expected_script_revision": 3,
                            "target_scene_revision": 4,
                            "applied_source": historical_source,
                            "applied_source_sha256": historical_sha
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        let ok_json = json_body(ok_resp).await;
        assert_eq!(ok_json["scene_revision"], 6);
        assert_eq!(ok_json["script_revision"], 4);
        assert_eq!(ok_json["source_sha256"], historical_sha);

        {
            let guard = state.current_live_state.read().await;
            let snapshot = guard.as_ref().unwrap();
            assert_eq!(
                snapshot.scene_document.as_ref().unwrap().scene.name,
                "historical_rev_4"
            );
            assert_eq!(
                snapshot.applied_script.as_ref().unwrap().source,
                historical_source
            );
        }

        let ws_record = ws_rx.try_recv().expect("WS invalidation on restore");
        assert!(!ws_record.json.contains("MUST NEVER EXEC ON RESTORE"));
        let ws_event: LiveRealtimeServerEvent = serde_json::from_str(&ws_record.json).unwrap();
        match ws_event {
            LiveRealtimeServerEvent::ResourceBatchChanged { payload, .. } => {
                assert!(payload
                    .changes
                    .iter()
                    .any(|c| matches!(c.resource, RealtimeResourceName::SceneDocument) && c.revision == 6));
                assert!(payload
                    .changes
                    .iter()
                    .any(|c| matches!(c.resource, RealtimeResourceName::Script) && c.revision == 4));
            }
            other => panic!("expected ResourceBatchChanged, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&ws_dir);
    }

    #[tokio::test]
    async fn save_preserves_crlf_strips_bom_creates_backup_detects_conflict_and_enforces_r2_and_containment()
    {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let root = unique_temp_dir("fullmag-save-route");
        let user_dir = root.join("user");
        let ws_dir = root.join("workspace");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&ws_dir).unwrap();

        let script_path = user_dir.join("crlf_study.py");
        let initial_crlf = b"import fullmag as fm\r\nMS_PY = 800e3\r\n";
        fs::write(&script_path, initial_crlf).unwrap();
        let initial_sha = crate::script::sha256_hex(initial_crlf);

        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            state_mut.current_workspace_root = ws_dir.clone();
        }
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.session.script_path = script_path.display().to_string();
            // Even while RUN_LOCKED, saving script to disk stays allowed!
            snapshot.runtime_status.is_busy = true;
            snapshot.runtime_status.code = "running".to_string();
        }

        let app = build_v2_router().with_state(state.clone());

        // 1. R2 guard: supplying a renderer path field must be rejected (`deny_unknown_fields`).
        let r2_reject = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/save")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": "import fullmag as fm\n",
                            "path": "/tmp/attacker.py"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2_reject.status(), StatusCode::UNPROCESSABLE_ENTITY);

        // 2. Review Focus #3: UTF-8 BOM stripped, CRLF preserved, timestamped backup in script-backups/.
        let updated_with_bom_and_lf = "\u{feff}import fullmag as fm\nMS_PY = 900e3\n";
        let save_ok = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/save")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": updated_with_bom_and_lf,
                            "target": "session_script",
                            "expected_disk_sha256": initial_sha
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(save_ok.status(), StatusCode::OK);
        let save_json = json_body(save_ok).await;
        assert_eq!(save_json["preserved_line_ending"], "crlf");
        let backup_path = PathBuf::from(
            save_json["backup_path"]
                .as_str()
                .expect("timestamped backup path must be returned"),
        );
        assert!(backup_path.is_file());
        assert_eq!(
            fs::read(&backup_path).unwrap(),
            initial_crlf,
            "backup must contain exact original bytes before overwrite"
        );
        let written_bytes = fs::read(&script_path).unwrap();
        assert!(
            !written_bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
            "saved file must be UTF-8 without BOM"
        );
        assert_eq!(written_bytes, b"import fullmag as fm\r\nMS_PY = 900e3\r\n");

        // 3. External VS Code edit triggers `409 script_disk_conflict` with actual hash & disk_source.
        let external_edit = b"import fullmag as fm\r\nMS_PY = 777e3  # edited in VS Code\r\n";
        fs::write(&script_path, external_edit).unwrap();
        let external_sha = crate::script::sha256_hex(external_edit);

        let conflict_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/save")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": "import fullmag as fm\nMS_PY = 950e3\n",
                            "target": "session_script",
                            "expected_disk_sha256": save_json["disk_sha256"]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(conflict_resp.status(), StatusCode::CONFLICT);
        let conflict_json = json_body(conflict_resp).await;
        assert_eq!(conflict_json["code"], "script_disk_conflict");
        assert_eq!(conflict_json["actual_disk_sha256"], external_sha);
        assert!(conflict_json["disk_source"]
            .as_str()
            .unwrap()
            .contains("edited in VS Code"));
        // Disk file stayed untouched on conflict.
        assert_eq!(fs::read(&script_path).unwrap(), external_edit);

        // 3b. `target: "managed_copy"` writes safely into workspace managed script copy without
        //     touching user file, succeeds across consecutive saves without `expected_disk_sha256`
        //     even when `applied_script.disk_sha256_at_apply` is set, and reports true `disk_drift`
        //     when the bound `session_script` has external changes on disk.
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.applied_script = Some(AppliedScriptSnapshot {
                source: "import fullmag as fm\r\nMS_PY = 900e3\r\n".to_string(),
                source_sha256: save_json["disk_sha256"].as_str().unwrap().to_string(),
                disk_sha256_at_apply: Some(save_json["disk_sha256"].as_str().unwrap().to_string()),
                scene_revision: 1,
                bindings: Vec::new(),
                runtime_trace: Vec::new(),
                unpatched_scene_drift: false,
                dependency_fingerprints: BTreeMap::new(),
            });
        }
        let managed_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/save")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": "import fullmag as fm\nMS_PY = 925e3\n",
                            "target": "managed_copy"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(managed_resp.status(), StatusCode::OK);
        let managed_json = json_body(managed_resp).await;
        let managed_saved_path = PathBuf::from(managed_json["saved_path"].as_str().unwrap());
        assert!(managed_saved_path.starts_with(&ws_dir));
        assert!(managed_saved_path.is_file());
        assert_eq!(
            managed_json["disk_drift"], true,
            "managed_copy save must surface genuine external drift on session_script"
        );
        // Second consecutive `managed_copy` save without `expected_disk_sha256` must NOT falsely
        // conflict against `session_script`'s `disk_sha256_at_apply` (Review #198 Important #3).
        let managed_resp_2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/save")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": "import fullmag as fm\nMS_PY = 940e3\n",
                            "target": "managed_copy"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            managed_resp_2.status(),
            StatusCode::OK,
            "second managed_copy save must not falsely 409 against session_script hash"
        );
        let managed_json_2 = json_body(managed_resp_2).await;
        assert_eq!(managed_json_2["disk_drift"], true);
        assert_eq!(
            fs::read(&script_path).unwrap(),
            external_edit,
            "managed_copy save must never touch user session script on disk"
        );

        // 4. Review Focus #4: Docker container containment & traversal checks (`403 script_path_read_only_in_container`).
        let container_root = root.join("container");
        let ro_source_root = container_root.join("opt-source");
        let allowed_source_sub = ro_source_root.join("my_studies");
        let rw_output_alias = container_root.join("opt-script-output");
        fs::create_dir_all(&allowed_source_sub).unwrap();
        fs::create_dir_all(&rw_output_alias).unwrap();
        let allowed_script = allowed_source_sub.join("ok.py");
        let outside_ro_script = ro_source_root.join("examples_ro.py");
        fs::write(&allowed_script, b"pass\n").unwrap();
        fs::write(&outside_ro_script, b"pass\n").unwrap();

        // 4a. Inside configured FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR -> maps to FULLMAG_SCRIPT_OUTPUT_ROOT/<rel>.
        let mapped = crate::session_persistence::resolve_script_save_target_for_mapping(
            &allowed_script,
            Some((&rw_output_alias, &allowed_source_sub)),
            Some(&ro_source_root),
        )
        .expect("script inside configured source dir must map to output alias");
        assert_eq!(mapped, fs::canonicalize(&rw_output_alias).unwrap().join("ok.py"));

        // 4b. Outside FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR (RO checkout) -> 403 script_path_read_only_in_container.
        let outside_err = crate::session_persistence::resolve_script_save_target_for_mapping(
            &outside_ro_script,
            Some((&rw_output_alias, &allowed_source_sub)),
            Some(&ro_source_root),
        )
        .expect_err("script outside source mapping must be rejected");
        assert_eq!(outside_err.status, StatusCode::FORBIDDEN);
        assert_eq!(
            outside_err.code.as_deref(),
            Some("script_path_read_only_in_container")
        );

        // 4c. `../` traversal attempt -> 403 script_path_read_only_in_container.
        let traversal = allowed_source_sub.join("..").join("examples_ro.py");
        let traversal_err = crate::session_persistence::resolve_script_save_target_for_mapping(
            &traversal,
            Some((&rw_output_alias, &allowed_source_sub)),
            Some(&ro_source_root),
        )
        .expect_err("parent traversal must be rejected");
        assert_eq!(traversal_err.status, StatusCode::FORBIDDEN);
        assert_eq!(
            traversal_err.code.as_deref(),
            Some("script_path_read_only_in_container")
        );

        // 4d. RO container source checkout with NO output alias -> 403 script_path_read_only_in_container.
        let ro_no_alias = crate::session_persistence::resolve_script_save_target_for_mapping(
            &outside_ro_script,
            None,
            Some(&ro_source_root),
        )
        .expect_err("RO container checkout without alias must be rejected");
        assert_eq!(ro_no_alias.status, StatusCode::FORBIDDEN);
        assert_eq!(
            ro_no_alias.code.as_deref(),
            Some("script_path_read_only_in_container")
        );

        // 4e. Symlink inside allowed dir escaping outside root -> 403 script_path_read_only_in_container.
        #[cfg(unix)]
        {
            let escape_link = allowed_source_sub.join("escape.py");
            std::os::unix::fs::symlink(&outside_ro_script, &escape_link).unwrap();
            let sym_err = crate::session_persistence::resolve_script_save_target_for_mapping(
                &escape_link,
                Some((&rw_output_alias, &allowed_source_sub)),
                Some(&ro_source_root),
            )
            .expect_err("symlink escape must be rejected");
            assert_eq!(sym_err.status, StatusCode::FORBIDDEN);
            assert_eq!(
                sym_err.code.as_deref(),
                Some("script_path_read_only_in_container")
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn stat_poll_watcher_emits_thin_ws_disk_changed_on_external_edit() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let dir = unique_temp_dir("fullmag-stat-poll");
        let file = dir.join("watched.py");
        fs::write(&file, b"MS = 800e3\n").unwrap();
        let initial_sha = crate::script::sha256_hex(b"MS = 800e3\n");

        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.session.script_path = file.display().to_string();
            snapshot.applied_script = Some(AppliedScriptSnapshot {
                source: "MS = 800e3\n".to_string(),
                source_sha256: initial_sha.clone(),
                disk_sha256_at_apply: Some(initial_sha.clone()),
                scene_revision: 1,
                bindings: Vec::new(),
                runtime_trace: Vec::new(),
                unpatched_scene_drift: false,
                dependency_fingerprints: BTreeMap::new(),
            });
        }

        let mut ws_rx = state.current_live_realtime_events.subscribe();
        let mut tracker = disk::ActiveScriptDiskTracker::default();

        // First poll sets baseline -> no event.
        assert!(!disk::poll_active_script_disk_change_once(&state, &mut tracker).await);
        // Unchanged second poll -> no event.
        assert!(!disk::poll_active_script_disk_change_once(&state, &mut tracker).await);
        assert!(ws_rx.try_recv().is_err());

        // Self-save via `/model/script/save` BEFORE first `/apply` (`applied_script == None`)
        // must NOT self-trigger a false `disk_changed` WS event on the next stat-poll tick.
        {
            let mut guard = state.current_live_state.write().await;
            guard.as_mut().unwrap().applied_script = None;
        }
        let app = build_v2_router().with_state(state.clone());
        let self_save_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/save")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": "MS = 850e3  # saved from editor before apply\n",
                            "target": "session_script",
                            "expected_disk_sha256": initial_sha
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(self_save_resp.status(), StatusCode::OK);
        // Drain the expected normal save Script revision WS event.
        let _ = ws_rx.try_recv();
        assert!(
            !disk::poll_active_script_disk_change_once(&state, &mut tracker).await,
            "self-save before first /apply must not emit a false disk_changed WS event"
        );
        assert!(ws_rx.try_recv().is_err());

        // External edit changes length & bytes -> triggers thin WS `Script` (`disk_changed`).
        fs::write(&file, b"MS = 950e3  # external editor\n").unwrap();
        assert!(disk::poll_active_script_disk_change_once(&state, &mut tracker).await);

        let record = ws_rx.try_recv().expect("disk_changed WS event emitted");
        assert!(!record.json.contains("external editor"));
        let event: LiveRealtimeServerEvent = serde_json::from_str(&record.json).unwrap();
        match event {
            LiveRealtimeServerEvent::ResourceBatchChanged { payload, .. } => {
                assert_eq!(payload.changes.len(), 1);
                assert!(matches!(
                    payload.changes[0].resource,
                    RealtimeResourceName::Script
                ));
                assert_eq!(
                    payload.changes[0].resource_id.as_deref(),
                    Some("disk_changed")
                );
            }
            other => panic!("expected ResourceBatchChanged, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn fms_authoring_update_persists_s2_applied_and_keeps_archived_script_immutable() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let scene = crate::router_v2::tests::sample_scene_document();
        let scene_value = serde_json::to_value(&scene).unwrap();
        let scene_map: BTreeMap<String, Value> = scene_value
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        // Build a writable `.fms` archive carrying immutable archival `project/source/script.py`
        // and an initial editable `project/source.py`.
        let immutable_archive_script = b"# immutable original script provenance\nstudy = fm.study('orig')\n";
        let working_v1 = b"# working editable source v1\nstudy = fm.study('v1')\n";
        let working_v2 = "# working editable source v2 from S2_applied\nstudy = fm.study('v2')\n";

        let project_id = fullmag_application::ProjectId::new();
        let mut envelope =
            fullmag_application::ProjectEnvelope::blank(project_id.clone(), "script_archive_test")
                .unwrap();
        envelope.source = Some(
            fullmag_application::OpaqueDocument::new(
                "project/source.py".to_string(),
                working_v1.to_vec(),
            )
            .unwrap(),
        );
        envelope.opaque_documents.push(
            fullmag_application::OpaqueDocument::new(
                "project/source/script.py".to_string(),
                immutable_archive_script.to_vec(),
            )
            .unwrap(),
        );
        let initial_zip = fullmag_application::FileProjectRepository::new()
            .encode_archive(&envelope)
            .expect("encode initial fms");

        let app = build_v2_router().with_state(state.clone());
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/persistence/projects/authoring")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "display_name": "script_archive_test.fms",
                            "archive_base64": STANDARD.encode(&initial_zip),
                            "expected_project_id": project_id.as_str(),
                            "expected_revision": 0,
                            "scene_document": scene_map,
                            "applied_source": working_v2,
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let body = json_body(resp).await;
        assert_eq!(status, StatusCode::OK, "authoring update failed: {body:?}");

        let updated_zip = STANDARD
            .decode(body["archive_base64"].as_str().unwrap())
            .expect("decode updated archive");
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(updated_zip)).unwrap();
        let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for idx in 0..archive.len() {
            let mut file = archive.by_index(idx).unwrap();
            let mut buf = Vec::new();
            file.read_to_end(&mut buf).unwrap();
            entries.insert(file.name().to_string(), buf);
        }

        // 1. Original archival `project/source/script.py` stays 100% immutable byte-for-byte!
        assert_eq!(
            entries
                .get("project/source/script.py")
                .map(Vec::as_slice),
            Some(immutable_archive_script.as_slice()),
            "project/source/script.py must remain strictly immutable archival provenance"
        );
        // 2. Editable working `project/source.py` updated to `S2_applied`!
        assert_eq!(
            entries.get("project/source.py").map(Vec::as_slice),
            Some(working_v2.as_bytes()),
            "project/source.py must carry updated S2_applied bytes"
        );
        // 3. Previous working source archived under `project/source-history/{sha256}.py`!
        let history_key = format!(
            "project/source-history/{}.py",
            crate::script::sha256_hex(working_v1)
        );
        assert_eq!(
            entries.get(&history_key).map(Vec::as_slice),
            Some(working_v1.as_slice()),
            "previous working source must be archived at {history_key}"
        );

        // 4. Review #198 Important #2: runtime-free `authoring_update` WITHOUT `applied_source`
        //    must NEVER sniff `state.current_live_state` even when live session has matching/empty `scene.id`.
        let leaked_marker = "# LEAKED_UNRELATED_LIVE_SESSION_SCRIPT\n";
        let mut empty_id_scene = scene.clone();
        empty_id_scene.scene.id = String::new();
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.scene_document = Some(empty_id_scene.clone());
            snapshot.applied_script = Some(AppliedScriptSnapshot {
                source: leaked_marker.to_string(),
                source_sha256: crate::script::sha256_hex(leaked_marker.as_bytes()),
                disk_sha256_at_apply: None,
                scene_revision: empty_id_scene.revision,
                bindings: Vec::new(),
                runtime_trace: Vec::new(),
                unpatched_scene_drift: false,
                dependency_fingerprints: BTreeMap::new(),
            });
        }
        let empty_id_scene_map: BTreeMap<String, Value> = serde_json::to_value(&empty_id_scene)
            .unwrap()
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let resp_no_applied = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/persistence/projects/authoring")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "display_name": "script_archive_test.fms",
                            "archive_base64": body["archive_base64"].as_str().unwrap(),
                            "expected_project_id": project_id.as_str(),
                            "expected_revision": 1,
                            "scene_document": empty_id_scene_map,
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status_2 = resp_no_applied.status();
        let body_2 = json_body(resp_no_applied).await;
        assert_eq!(
            status_2,
            StatusCode::OK,
            "runtime-free authoring update without applied_source failed: {body_2:?}"
        );
        let updated_zip_2 = STANDARD
            .decode(body_2["archive_base64"].as_str().unwrap())
            .expect("decode second archive");
        let mut archive_2 = zip::ZipArchive::new(std::io::Cursor::new(updated_zip_2)).unwrap();
        let mut source_py_2 = Vec::new();
        archive_2
            .by_name("project/source.py")
            .expect("project/source.py present")
            .read_to_end(&mut source_py_2)
            .unwrap();
        assert!(
            !String::from_utf8_lossy(&source_py_2).contains("LEAKED_UNRELATED_LIVE_SESSION_SCRIPT"),
            "runtime-free authoring_update must never leak active live session applied_script"
        );
    }

    #[tokio::test]
    async fn patch_fails_closed_on_unmapped_scene_diffs_and_cleared_material_properties() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let ws_dir = unique_temp_dir("fullmag-patch-failclosed");
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            state_mut.repo_root = ws_dir.join("nonexistent-repo-root");
            state_mut.current_workspace_root = ws_dir.clone();
        }

        let script = r#"import fullmag as fm
study = fm.study("fail_closed_demo")
body = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.01
"#;
        let mut base_scene = crate::router_v2::tests::sample_scene_document();
        base_scene.revision = 10;

        // Build target scene with three distinct unmapped physical mutations:
        // 1. Cleared material property (`aex = None`),
        // 2. Object rotation change (`transform.rotation_quat`),
        // 3. Top-level physical section change (`study.demag_enabled = false`).
        let mut target_scene = base_scene.clone();
        target_scene.revision = 11;
        target_scene.materials[0].properties.aex = None;
        target_scene.objects[0].transform.rotation_quat = [0.0, 0.0, 0.25, 0.9682458365518543];
        target_scene.study.demag_enabled = false;

        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.record_scene_history(base_scene.clone());
            snapshot.record_scene_history(target_scene.clone());
            snapshot.scene_document = Some(target_scene.clone());
            snapshot.script_revision = 1;
            let cached = cached_enriched_dsl_schema().unwrap();
            let init_analysis = analyze_script_with_path(script, None, None, &cached.schema, None);
            snapshot.applied_script = Some(AppliedScriptSnapshot {
                source: script.to_string(),
                source_sha256: crate::script::sha256_hex(script.as_bytes()),
                disk_sha256_at_apply: None,
                scene_revision: 10,
                bindings: init_analysis.bindings,
                runtime_trace: Vec::new(),
                unpatched_scene_drift: false,
                dependency_fingerprints: BTreeMap::new(),
            });
        }

        let app = build_v2_router().with_state(state);
        for mode in ["preview", "rebase_check"] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/v2/sessions/current/model/script/patch")
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(
                            json!({
                                "mode": mode,
                                "target_scene_revision": 11
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let body = json_body(resp).await;
            assert_eq!(
                body["result"]["rebase_safe"], false,
                "mode={mode} must fail closed on unmapped physical mutations: {body:?}"
            );
            assert!(
                body["result"]["patched_source"].is_null(),
                "mode={mode} with zero edits and unmapped diffs must not claim patched_source"
            );
            let unpatchable = body["result"]["unpatchable"].as_array().unwrap();
            let paths: Vec<&str> = unpatchable
                .iter()
                .filter_map(|item| item["field_path"].as_str())
                .collect();
            assert!(
                paths.iter().any(|p| p.contains("Aex")),
                "cleared material property Aex must be flagged in unpatchable: {paths:?}"
            );
            assert!(
                paths.iter().any(|p| *p == "transform.rotation_quat"),
                "object rotation change must be flagged in unpatchable: {paths:?}"
            );
            assert!(
                paths.iter().any(|p| *p == "study.demag_enabled"),
                "study.demag_enabled change must be flagged in unpatchable: {paths:?}"
            );
            assert!(
                unpatchable
                    .iter()
                    .all(|item| item["editability"]["kind"] == "unmapped"),
                "unmapped scene diffs must classify as unmapped: {unpatchable:?}"
            );
        }

        let _ = fs::remove_dir_all(&ws_dir);
    }

    #[tokio::test]
    async fn integration_risk_3_subprocess_domain_fragment_provider_all_9_domains_and_patch_insert()
    {
        let repo_root = crate::script::repo_root();
        let ws_dir = unique_temp_dir("fullmag-9domain-fragments");
        let provider = diff::SubprocessDomainFragmentProvider::new(repo_root.clone(), ws_dir.clone());
        let style = DetectedStyle::default();

        // Exercise ALL 9 canonical domains end-to-end through real `helper.py render-domain-fragment`!
        let cases: [(&str, Value, &str); 9] = [
            (
                "runtime_solver",
                json!({
                    "name": "rust_bridge_9_domains",
                    "backend": "fdm",
                    "requested_device": "cpu",
                    "requested_precision": "double",
                    "external_field": [0.0, 0.0, 0.05],
                    "solver": { "integrator": "rk45", "max_err": 1e-6 }
                }),
                "study = fm.study(\"rust_bridge_9_domains\")",
            ),
            (
                "geometry_materials",
                json!({
                    "objects": [{
                        "id": "mag_1",
                        "name": "permalloy",
                        "role": "magnet",
                        "geometry": {
                            "geometry_kind": "Box",
                            "geometry_params": { "size": [100e-9, 50e-9, 10e-9] }
                        },
                        "material": { "Ms": 800e3, "Aex": 13e-12, "alpha": 0.01 }
                    }]
                }),
                "study.geometry(",
            ),
            (
                "couplings_boundaries",
                json!({
                    "magnet_vars": { "permalloy": "permalloy" },
                    "object_ids": { "permalloy": "mag_1" },
                    "region_vars": { "mag_1::core": "permalloy_core", "mag_1::shell": "permalloy_shell" },
                    "couplings": [{
                        "kind": "exchange",
                        "coupling_id": "core_shell",
                        "source": { "kind": "region", "object": "permalloy", "region_id": "core" },
                        "target": { "kind": "region", "object": "permalloy", "region_id": "shell" },
                        "A_inter_j_per_m": 1e-11
                    }]
                }),
                "study.couplings.exchange(permalloy_core, permalloy_shell,",
            ),
            (
                "mechanics",
                json!({
                    "vars_by_object_id": { "mag_1": "permalloy" },
                    "elasticity_modules": [{
                        "object_id": "mag_1",
                        "density_kg_m3": 7870.0,
                        "stiffness": {
                            "symmetry": "cubic",
                            "c11_pa": 2.3e11,
                            "c12_pa": 1.3e11,
                            "c44_pa": 1.1e11
                        }
                    }],
                    "mechanical_bcs": [{ "kind": "clamped", "surface": "mag_1:bottom" }]
                }),
                "permalloy.elasticity = fm.Elasticity(",
            ),
            (
                "transport_spin",
                json!({
                    "oersted_fields": [{
                        "kind": "oersted_cylinder",
                        "id": "oe_1",
                        "current": 0.02,
                        "radius": 20e-9,
                        "center": [0.0, 0.0, 30e-9],
                        "axis": [1.0, 0.0, 0.0]
                    }]
                }),
                "study.oersted(fm.OerstedCylinder(",
            ),
            (
                "antennas_fields",
                json!({
                    "field_drives": [{
                        "id": "fdrive_1",
                        "name": "Local RF",
                        "target": { "kind": "object", "object_id": "mag_1" },
                        "amplitude_B_T": 1e-3,
                        "direction": [0.0, 1.0, 0.0],
                        "spatial_profile": { "kind": "uniform" },
                        "waveform": { "kind": "sinc_pulse", "cutoff_hz": 20e9, "t0": 0.5e-9 },
                        "time_origin": "stage_local",
                        "activation": { "kind": "all_time_evolution" }
                    }]
                }),
                "study.field_drives.add(",
            ),
            (
                "mesh_workflow",
                json!({
                    "backend": "fem",
                    "global_mesh": { "maximum_element_size": 5e-9, "order": 1, "build_requested": true }
                }),
                "study.objects.mesh.defaults(",
            ),
            (
                "outputs_monitors",
                json!({
                    "region_vars": { "mag_1::edge": "permalloy_edge" },
                    "save_outputs": [{ "kind": "field", "name": "m", "every_seconds": 1e-11 }],
                    "magnetization_constraints": [{
                        "kind": "frozen_spins",
                        "id": "freeze_edge",
                        "name": "Pinned Edge",
                        "selector": { "kind": "in_region", "object_id": "mag_1", "region_id": "edge" },
                        "stage_ids": ["dyn"]
                    }]
                }),
                "permalloy_edge.freeze_spins(",
            ),
            (
                "stages",
                json!({
                    "stages": [
                        { "kind": "relax", "stage_id": "eq", "algorithm": "llg_overdamped", "max_steps": 500 },
                        { "kind": "run", "stage_id": "dyn", "until_seconds": 1e-10 }
                    ]
                }),
                "study.stages.add_relax(",
            ),
        ];

        for (domain, payload, expected_token) in cases {
            let code = provider
                .render_fragment(domain, &payload, ScriptSurface::StudyBuilder, &style)
                .unwrap_or_else(|e| panic!("domain `{domain}` failed via helper.py: {e}"));
            assert!(
                code.contains(expected_token),
                "domain `{domain}` output missing `{expected_token}`: {code}"
            );
        }

        // Verify rejection of invalid domain / FDM fem_domain_mesh returns structured Err (exit 3).
        let rejected = provider.render_fragment(
            "mesh_workflow",
            &json!({
                "backend": "fdm",
                "fem_domain_mesh": { "maximum_element_size": 5e-9 }
            }),
            ScriptSurface::StudyBuilder,
            &style,
        );
        assert!(
            rejected.is_err(),
            "FDM fem_domain_mesh rejection must propagate as Err"
        );

        // Verify end-to-end HTTP `POST /model/script/patch` inserting a real `transport_spin`
        // fragment into a `StudyBuilder` script AND rejecting insertion into raw `def build(): return fm.Problem(...)`!
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            state_mut.repo_root = repo_root;
            state_mut.current_workspace_root = ws_dir.clone();
        }
        let app = build_v2_router().with_state(state);

        let study_script = "import fullmag as fm\n\nstudy = fm.study(\"s\")\nbody = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name=\"body\")\nstudy.stages.add_relax()\n";
        let insert_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": study_script,
                            "mode": "preview",
                            "ops": [{
                                "op": "insert_entity",
                                "domain": "transport_spin",
                                "payload": {
                                    "oersted_fields": [{
                                        "kind": "oersted_cylinder",
                                        "id": "oe_1",
                                        "current": 0.02,
                                        "radius": 20e-9,
                                        "center": [0.0, 0.0, 30e-9],
                                        "axis": [1.0, 0.0, 0.0]
                                    }]
                                }
                            }]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(insert_resp.status(), StatusCode::OK);
        let insert_json = json_body(insert_resp).await;
        assert_eq!(insert_json["result"]["applied_ops"], 1);
        let patched = insert_json["result"]["patched_source"].as_str().unwrap();
        assert!(patched.contains("study.oersted(fm.OerstedCylinder("));

        // Raw `def build(): return fm.Problem(...)` without a StudyBuilder handle rejects structural insertion cleanly.
        let raw_build_script = "import fullmag as fm\n\ndef build():\n    return fm.Problem(name=\"raw\")\n";
        let raw_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": raw_build_script,
                            "mode": "preview",
                            "ops": [{
                                "op": "insert_entity",
                                "domain": "transport_spin",
                                "payload": {
                                    "oersted_fields": [{
                                        "kind": "oersted_cylinder",
                                        "id": "oe_1",
                                        "current": 0.02,
                                        "radius": 20e-9,
                                        "center": [0.0, 0.0, 30e-9],
                                        "axis": [1.0, 0.0, 0.0]
                                    }]
                                }
                            }]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(raw_resp.status(), StatusCode::OK);
        let raw_json = json_body(raw_resp).await;
        assert_eq!(raw_json["result"]["applied_ops"], 0);
        assert!(
            !raw_json["result"]["unpatchable"]
                .as_array()
                .unwrap()
                .is_empty(),
            "raw def build() without StudyBuilder handle must cleanly surface UnpatchableItem"
        );

        let _ = fs::remove_dir_all(&ws_dir);
    }
}
