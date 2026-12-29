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
            session_files_revision: 0,
            visualization_state_revision: 1,
            live_textures_revision: 1,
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
                generated_canonical: false,
                generated_scene_sha256: None,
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

        // 7. Active run lock -> 409 `accepted_execution_input_locked` BEFORE spawning Python!
        let side_effect_marker = root.join("must_not_execute_while_run_locked.txt");
        let marker_script = format!(
            "from pathlib import Path\nPath({:?}).write_text('ran')\nraise RuntimeError('must not exec')\n",
            side_effect_marker.display().to_string()
        );
        let marker_sha = crate::script::sha256_hex(marker_script.as_bytes());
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
                            "source": marker_script,
                            "base_scene_revision": 3,
                            "consent": {
                                "executed_by_user": true,
                                "script_sha256": marker_sha,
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
        assert!(
            !side_effect_marker.exists(),
            "RUN_LOCKED must reject /apply before spawning any Python subprocess"
        );

        // 8. Unlock run and execute valid Apply -> commits S3 + S2_applied + provenance + deps
        //    via shared scene-mutation transaction (bumping mesh_revision on domain change)!
        let mesh_rev_before = {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.runtime_status.is_busy = false;
            snapshot.runtime_status.code = "awaiting_command".to_string();
            snapshot.mesh_revision
        };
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
        // Verify local imported dependency `local_params.py` was fingerprinted AND shared scene
        // transaction invalidated mesh_revision + rebuilt preview!
        {
            let guard = state.current_live_state.read().await;
            let snapshot = guard.as_ref().unwrap();
            assert!(
                snapshot.mesh_revision > mesh_rev_before,
                "geometry/domain change on /apply must bump mesh_revision via shared scene transaction"
            );
            let applied = snapshot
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
        scene_rev_5.objects[0].transform.translation = [25e-9, 0.0, 0.0];

        let historical_source =
            "import fullmag as fm\nraise RuntimeError('MUST NEVER EXEC ON RESTORE')\nstudy = fm.study('historical_rev_4')\n";
        let historical_sha = crate::script::sha256_hex(historical_source.as_bytes());
        let current_source = "import fullmag as fm\nstudy = fm.study('current_rev_5')\n";

        let historical_trace = vec![fullmag_script_cst::RuntimeCallSite {
            scope: "base".to_string(),
            entity_id: Some("study".to_string()),
            field_path: "name".to_string(),
            file: "historical.py".to_string(),
            f_lineno: 3,
            callee_name: "fm.study".to_string(),
            line_ordinal: 0,
            stack_class: fullmag_script_cst::RuntimeStackClass::DirectModule,
            user_stack: Vec::new(),
            evaluated_value: Some(json!("historical_rev_4")),
        }];
        let mut historical_deps = BTreeMap::new();
        historical_deps.insert("local_params.py".to_string(), "11".repeat(32));
        let mut current_deps = BTreeMap::new();
        current_deps.insert("newer_params.py".to_string(), "22".repeat(32));

        let mesh_rev_before = {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            let (binding_id, binding_rev) = snapshot.ensure_script_binding_identity(&ws_dir);
            snapshot.record_scene_history(scene_rev_4.clone());
            snapshot.record_scene_history(scene_rev_5.clone());
            snapshot.record_script_restore_snapshot(crate::types::PairedScriptRestoreSnapshot {
                scene_revision: 4,
                script_revision: 2,
                scene_document: scene_rev_4.clone(),
                applied_script: AppliedScriptSnapshot {
                    source: historical_source.to_string(),
                    source_sha256: historical_sha.clone(),
                    disk_sha256_at_apply: None,
                    scene_revision: 4,
                    bindings: Vec::new(),
                    runtime_trace: historical_trace.clone(),
                    unpatched_scene_drift: false,
                    dependency_fingerprints: historical_deps.clone(),
                    generated_canonical: false,
                    generated_scene_sha256: None,
                },
                script_binding_id: binding_id,
                binding_revision: binding_rev,
            });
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
                dependency_fingerprints: current_deps,
                generated_canonical: false,
                generated_scene_sha256: None,
            });
            snapshot.mesh_revision
        };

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

        // 3b. Forged / unverified (scene, script) pair NOT in server-owned restore history -> 409!
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.runtime_status.is_busy = false;
            snapshot.runtime_status.code = "awaiting_command".to_string();
        }
        let forged_source = "import fullmag as fm\n# forged source never executed\n";
        let forged_sha = crate::script::sha256_hex(forged_source.as_bytes());
        let forged_resp = app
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
                            "applied_source": forged_source,
                            "applied_source_sha256": forged_sha
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(forged_resp.status(), StatusCode::CONFLICT);
        assert_eq!(
            json_body(forged_resp).await["code"],
            "script_restore_history_expired"
        );

        // 4. Valid atomic restore -> restores verified server-owned (scene, S2_applied, trace, deps)
        //    through shared scene transaction (bumping mesh_revision) and emits thin WS invalidation!
        let mut ws_rx = state.current_live_realtime_events.subscribe();
        let ok_resp = app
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
            assert!(
                snapshot.mesh_revision > mesh_rev_before,
                "geometry change during /restore must bump mesh_revision via shared scene transaction"
            );
            let restored = snapshot.applied_script.as_ref().unwrap();
            assert_eq!(restored.source, historical_source);
            assert_eq!(
                restored.runtime_trace, historical_trace,
                "/restore must preserve verified historical runtime_trace"
            );
            assert_eq!(
                restored.dependency_fingerprints, historical_deps,
                "/restore must restore verified historical dependency_fingerprints (not superseded rev 5 deps)"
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

        // 5. After rebinding (binding_revision bumped), pre-rebind restore snapshot is rejected (409)!
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.binding_revision += 1;
        }
        let rebound_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/restore")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .body(Body::from(
                        json!({
                            "expected_scene_revision": 6,
                            "expected_script_revision": 4,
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
        assert_eq!(rebound_resp.status(), StatusCode::CONFLICT);
        assert_eq!(
            json_body(rebound_resp).await["code"],
            "script_restore_history_expired"
        );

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
                generated_canonical: false,
                generated_scene_sha256: None,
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
                generated_canonical: false,
                generated_scene_sha256: None,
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

        // 2. Re-attach applied_script baseline matching saved disk bytes, then test external drift
        //    followed by external revert back to `applied_disk_sha` (clears conflict banner!).
        let saved_text = "MS = 850e3  # saved from editor before apply\n";
        let saved_sha = crate::script::sha256_hex(saved_text.as_bytes());
        {
            let mut guard = state.current_live_state.write().await;
            guard.as_mut().unwrap().applied_script = Some(AppliedScriptSnapshot {
                source: saved_text.to_string(),
                source_sha256: saved_sha.clone(),
                disk_sha256_at_apply: Some(saved_sha.clone()),
                scene_revision: 1,
                bindings: Vec::new(),
                runtime_trace: Vec::new(),
                unpatched_scene_drift: false,
                dependency_fingerprints: BTreeMap::new(),
                generated_canonical: false,
                generated_scene_sha256: None,
            });
        }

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

        // Reverting external file back to `applied_disk_sha` MUST also emit thin WS `Script`
        // so the UI clears its external-drift conflict banner!
        fs::write(&file, saved_text.as_bytes()).unwrap();
        assert!(
            disk::poll_active_script_disk_change_once(&state, &mut tracker).await,
            "reverting drifted file back to applied_disk_sha must emit WS Script invalidation"
        );
        let revert_record = ws_rx
            .try_recv()
            .expect("drift-cleared WS event emitted on external revert");
        let revert_event: LiveRealtimeServerEvent =
            serde_json::from_str(&revert_record.json).unwrap();
        match revert_event {
            LiveRealtimeServerEvent::ResourceBatchChanged { payload, .. } => {
                assert!(payload.changes.iter().any(|c| {
                    matches!(c.resource, RealtimeResourceName::Script)
                        && c.resource_id.as_deref() == Some("disk_changed")
                }));
            }
            other => panic!("expected ResourceBatchChanged on revert, got {other:?}"),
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

        // 4. Legacy archive whose primary `source` lives at `project/source/script.py` (no
        //    separate `project/source.py` or opaque copy yet): updating `applied_source` MUST
        //    preserve `project/source/script.py` verbatim in `opaque_documents` while writing
        //    the editable `S2_applied` buffer to `project/source.py`!
        let legacy_project_id = fullmag_application::ProjectId::new();
        let mut legacy_envelope = fullmag_application::ProjectEnvelope::blank(
            legacy_project_id.clone(),
            "legacy_script_archive_test",
        )
        .unwrap();
        legacy_envelope.source = Some(
            fullmag_application::OpaqueDocument::new(
                "project/source/script.py".to_string(),
                immutable_archive_script.to_vec(),
            )
            .unwrap(),
        );
        let legacy_zip = fullmag_application::FileProjectRepository::new()
            .encode_archive(&legacy_envelope)
            .expect("encode legacy fms");
        let legacy_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/persistence/projects/authoring")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "display_name": "legacy_script_archive_test.fms",
                            "archive_base64": STANDARD.encode(&legacy_zip),
                            "expected_project_id": legacy_project_id.as_str(),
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
        assert_eq!(legacy_resp.status(), StatusCode::OK);
        let legacy_body = json_body(legacy_resp).await;
        let legacy_updated_zip = STANDARD
            .decode(legacy_body["archive_base64"].as_str().unwrap())
            .expect("decode updated legacy archive");
        let mut legacy_archive =
            zip::ZipArchive::new(std::io::Cursor::new(legacy_updated_zip)).unwrap();
        let mut legacy_entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for idx in 0..legacy_archive.len() {
            let mut file = legacy_archive.by_index(idx).unwrap();
            let mut buf = Vec::new();
            file.read_to_end(&mut buf).unwrap();
            legacy_entries.insert(file.name().to_string(), buf);
        }
        assert_eq!(
            legacy_entries
                .get("project/source/script.py")
                .map(Vec::as_slice),
            Some(immutable_archive_script.as_slice()),
            "legacy project/source/script.py must be preserved verbatim when moving editable S2_applied to project/source.py"
        );
        assert_eq!(
            legacy_entries.get("project/source.py").map(Vec::as_slice),
            Some(working_v2.as_bytes()),
            "editable S2_applied must be persisted at project/source.py"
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
                generated_canonical: false,
                generated_scene_sha256: None,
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
                generated_canonical: false,
                generated_scene_sha256: None,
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

    #[tokio::test]
    async fn patch_commit_persists_s2_applied_r1_without_bumping_scene_revision_tracks_unpatched_drift_and_unblocks_compute() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let root = unique_temp_dir("fullmag-patch-commit");
        let user_dir = root.join("user");
        let ws_dir = root.join("workspace");
        let store_root = root.join("submit_store");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&ws_dir).unwrap();

        let script_file = user_dir.join("patch_commit_study.py");
        let source_v1 = r#"import fullmag as fm

# keep-comment-across-r1-commit
study = fm.study("patch_commit_study")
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
        fs::write(&script_file, source_v1).unwrap();

        let store = fullmag_session::SessionStore::open(&store_root).expect("open store");
        let profile = fullmag_application::legacy_live_execution_profile();
        let cat = store.read_execution_profile_catalog().unwrap();
        let _ = store.publish_execution_profile(cat.revision, "test-patch-commit", profile.clone());

        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.current_workspace_root = ws_dir.clone();
            state_mut.submit_store_root = Some(store_root.clone());
        }

        // Lower v1 and install S2_applied + scene rev 1 + scene rev 2 (Ms=925e3) in session state.
        let exported_v1 = crate::script::export_scene_document_from_source_snapshot(
            &state.repo_root,
            &ws_dir,
            &script_file,
            source_v1.as_bytes(),
        )
        .expect("export v1 scene");
        let mut scene_v1 = exported_v1.scene_document;
        let trace_v1 = exported_v1.runtime_trace;
        scene_v1.revision = 1;
        scene_v1.study.execution_profile = Some(profile.clone());
        scene_v1.study.execution_layers = vec![fullmag_ir::ExecutionRequestLayerIR {
            origin: fullmag_ir::ExecutionFieldOriginIR {
                kind: fullmag_ir::ExecutionOriginKindIR::Study,
                location: "test.patch_commit".to_string(),
            },
            request: fullmag_ir::ExecutionRequestPatchIR {
                backend: fullmag_ir::FieldPatch::Value(fullmag_ir::BackendTarget::Fdm),
                device: fullmag_ir::FieldPatch::Value(fullmag_ir::ExecutionDevice::Cpu),
                precision: fullmag_ir::FieldPatch::Value(fullmag_ir::ExecutionPrecision::Double),
                mode: fullmag_ir::FieldPatch::Value(fullmag_ir::ExecutionMode::Strict),
                resources: fullmag_ir::FieldPatch::Absent,
            },
        }];

        let mut scene_v2_val = serde_json::to_value(&scene_v1).unwrap();
        scene_v2_val["materials"][0]["properties"]["Ms"] = json!(925e3);
        let mut scene_v2: SceneDocument = serde_json::from_value(scene_v2_val).unwrap();
        scene_v2.revision = 2;

        let schema = cached_enriched_dsl_schema().unwrap();
        let bindings_v1 = join_provenance_for_file(
            source_v1,
            Some(&script_file.display().to_string()),
            &schema.schema,
            &trace_v1,
        );
        let v1_sha = crate::script::sha256_hex(source_v1.as_bytes());
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.session.script_path = script_file.display().to_string();
            snapshot.scene_history.clear();
            snapshot.record_scene_history(scene_v1.clone());
            snapshot.record_scene_history(scene_v2.clone());
            snapshot.scene_document = Some(scene_v2.clone());
            snapshot.script_revision = 1;
            snapshot.run = None;
            snapshot.runtime_status.is_busy = false;
            snapshot.runtime_status.code = "idle".to_string();
            snapshot.applied_script = Some(AppliedScriptSnapshot {
                source: source_v1.to_string(),
                source_sha256: v1_sha.clone(),
                disk_sha256_at_apply: Some(v1_sha.clone()),
                scene_revision: 1,
                bindings: bindings_v1,
                runtime_trace: trace_v1,
                unpatched_scene_drift: false,
                dependency_fingerprints: BTreeMap::new(),
                generated_canonical: false,
                generated_scene_sha256: None,
            });
            snapshot.ensure_script_binding_identity(&ws_dir);
        }

        let app = build_v2_router().with_state(state.clone());
        let scope_hdr = session_scope_header_for(&state).await;

        // 1. Missing x-fullmag-session-scope with commit=true -> 400 missing_session_scope.
        let no_scope = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": source_v1,
                            "mode": "preview",
                            "target_scene_revision": 2,
                            "commit": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(no_scope.status(), StatusCode::BAD_REQUEST);
        assert_eq!(json_body(no_scope).await["code"], "missing_session_scope");

        // 2. RUN_LOCKED rejects commit=true with 409 accepted_execution_input_locked.
        {
            let mut guard = state.current_live_state.write().await;
            guard.as_mut().unwrap().runtime_status.is_busy = true;
        }
        let locked = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, scope_hdr.as_str())
                    .body(Body::from(
                        json!({
                            "source": source_v1,
                            "mode": "preview",
                            "target_scene_revision": 2,
                            "commit": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(locked.status(), StatusCode::CONFLICT);
        assert_eq!(
            json_body(locked).await["code"],
            "accepted_execution_input_locked"
        );
        {
            let mut guard = state.current_live_state.write().await;
            guard.as_mut().unwrap().runtime_status.is_busy = false;
        }

        // 3. Stale source or stale target_scene_revision -> 409.
        let stale_src = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, scope_hdr.as_str())
                    .body(Body::from(
                        json!({
                            "source": format!("{source_v1}\n# stale\n"),
                            "mode": "preview",
                            "target_scene_revision": 2,
                            "commit": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stale_src.status(), StatusCode::CONFLICT);
        assert_eq!(
            json_body(stale_src).await["code"],
            "script_patch_source_stale"
        );

        let stale_rev = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, scope_hdr.as_str())
                    .body(Body::from(
                        json!({
                            "source": source_v1,
                            "mode": "preview",
                            "target_scene_revision": 1,
                            "commit": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stale_rev.status(), StatusCode::CONFLICT);
        assert_eq!(json_body(stale_rev).await["code"], "scene_stale_revision");

        // 3b. Bypass regression guards for commit=true:
        //     - omitted target_scene_revision -> 400 script_patch_commit_requires_target_scene_revision
        //     - non-empty ops -> 400 script_patch_commit_requires_scene_diff
        //     - non-empty proposed_target_paths -> 400 script_patch_commit_requires_scene_diff
        //     - mismatched base_scene_revision -> 409 scene_stale_revision
        let missing_target_rev = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, scope_hdr.as_str())
                    .body(Body::from(
                        json!({
                            "source": source_v1,
                            "mode": "preview",
                            "commit": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_target_rev.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            json_body(missing_target_rev).await["code"],
            "script_patch_commit_requires_target_scene_revision"
        );

        let with_ops = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, scope_hdr.as_str())
                    .body(Body::from(
                        json!({
                            "source": source_v1,
                            "mode": "preview",
                            "target_scene_revision": 2,
                            "commit": true,
                            "ops": [
                                {
                                    "op": "update_value",
                                    "scope": "object",
                                    "entity_id": "body",
                                    "field_path": "Ms",
                                    "value": 925e3
                                }
                            ]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(with_ops.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            json_body(with_ops).await["code"],
            "script_patch_commit_requires_scene_diff"
        );

        let with_paths = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, scope_hdr.as_str())
                    .body(Body::from(
                        json!({
                            "source": source_v1,
                            "mode": "preview",
                            "target_scene_revision": 2,
                            "commit": true,
                            "proposed_target_paths": [
                                {
                                    "scope": "object",
                                    "entity_id": "body",
                                    "field_path": "Ms",
                                    "value": 925e3
                                }
                            ]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(with_paths.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            json_body(with_paths).await["code"],
            "script_patch_commit_requires_scene_diff"
        );

        let forged_base_rev = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, scope_hdr.as_str())
                    .body(Body::from(
                        json!({
                            "source": source_v1,
                            "mode": "preview",
                            "base_scene_revision": 2,
                            "target_scene_revision": 2,
                            "commit": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(forged_base_rev.status(), StatusCode::CONFLICT);
        assert_eq!(
            json_body(forged_base_rev).await["code"],
            "scene_stale_revision"
        );

        // Confirm none of the rejected commit bypass attempts mutated S2_applied or script_revision.
        {
            let guard = state.current_live_state.read().await;
            let snapshot = guard.as_ref().unwrap();
            assert_eq!(snapshot.script_revision, 1);
            let applied = snapshot.applied_script.as_ref().unwrap();
            assert_eq!(applied.scene_revision, 1);
            assert_eq!(applied.source_sha256, v1_sha);
            assert!(!applied.unpatched_scene_drift);
        }

        // 4. Clean commit=true persists S2_applied at target_scene_revision=2 WITHOUT
        //    bumping scene_document.revision, bumps script_revision +1, emits thin WS Script,
        //    and unblocks Option 1A S2_applied Compute!
        let mut ws_rx = state.current_live_realtime_events.subscribe();
        let committed_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, scope_hdr.as_str())
                    .body(Body::from(
                        json!({
                            "source": source_v1,
                            "mode": "preview",
                            "target_scene_revision": 2,
                            "commit": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(committed_resp.status(), StatusCode::OK);
        let committed_json = json_body(committed_resp).await;
        assert_eq!(committed_json["committed"], true);
        assert_eq!(committed_json["unpatched_scene_drift"], false);
        assert_eq!(committed_json["script_revision"], 2);
        assert_eq!(committed_json["target_scene_revision"], 2);
        let committed_sha = committed_json["source_sha256"]
            .as_str()
            .expect("source_sha256")
            .to_string();
        assert_eq!(
            committed_json["patched_source_sha256"].as_str(),
            Some(committed_sha.as_str())
        );
        assert_ne!(committed_sha, v1_sha);

        // Verify WS thin Script invalidation emitted without script body.
        let ws_record = ws_rx.try_recv().expect("WS Script invalidation expected");
        assert!(!ws_record.json.contains("patch_commit_study"));
        let ws_event: LiveRealtimeServerEvent =
            serde_json::from_str(&ws_record.json).expect("valid realtime WS event");
        match ws_event {
            LiveRealtimeServerEvent::ResourceBatchChanged { payload, .. } => {
                assert!(
                    payload
                        .changes
                        .iter()
                        .any(|c| matches!(c.resource, RealtimeResourceName::Script) && c.revision == 2),
                    "expected thin Script invalidation rev=2, got {:?}",
                    payload.changes
                );
            }
            other => panic!("unexpected WS event: {other:?}"),
        }

        // Verify server state: scene_document.revision stayed 2, applied_script updated.
        {
            let guard = state.current_live_state.read().await;
            let snapshot = guard.as_ref().unwrap();
            assert_eq!(snapshot.scene_document.as_ref().unwrap().revision, 2);
            assert_eq!(snapshot.script_revision, 2);
            let applied = snapshot.applied_script.as_ref().unwrap();
            assert_eq!(applied.scene_revision, 2);
            assert_eq!(applied.source_sha256, committed_sha);
            assert!(!applied.unpatched_scene_drift);
            assert!(applied.source.contains("# keep-comment-across-r1-commit"));
            assert!(applied.source.contains("925"));
            assert!(
                snapshot
                    .script_restore_history
                    .iter()
                    .any(|entry| {
                        entry.applied_script.source_sha256 == committed_sha
                            && entry.scene_revision == 2
                    }),
                "PairedScriptRestoreSnapshot must record committed surgical patch"
            );
        }

        // Verify GET /model/script returns the committed patched S2_applied bytes.
        let get_after = app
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
        assert_eq!(get_after.status(), StatusCode::OK);
        let get_after_json = json_body(get_after).await;
        assert_eq!(get_after_json["source_sha256"], committed_sha);
        assert_eq!(get_after_json["scene_revision"], 2);
        assert_eq!(get_after_json["unpatched_scene_drift"], false);

        // Verify Option 1A S2_applied Compute SUCCEEDS cleanly after committed patch!
        let ctx = crate::capture_current_live_request_context(&state)
            .await
            .expect("capture context");
        let solve_req: crate::schemas::commands::StructuredCommandRequest =
            serde_json::from_value(json!({ "kind": "solve" })).unwrap();
        let solve_cmd = crate::router_v2::handlers::simulation::commands::command_from_structured(
            solve_req,
            "cmd-after-patch-commit".to_string(),
            1,
        );
        let (accepted, _) = crate::live_accepted_execution::submit_live_command_with_transition(
            &state,
            &solve_cmd,
            &ctx,
            Some("idem-after-patch-commit".to_string()),
            None,
        )
        .await
        .expect("Compute after committed surgical patch must NOT fail with 409")
        .expect("accepted execution returned");
        let intent = store
            .read_run_intent(&accepted.run_id)
            .unwrap()
            .expect("committed RunIntent");
        assert_eq!(
            intent.specification["parameters"]["live_workspace"]["applied_script_source_sha256"],
            committed_sha
        );
        let cat_ref = intent.study_catalog_object_ref.as_deref().unwrap();
        let cat_bytes = store.cas().get(cat_ref).unwrap().unwrap();
        let catalog: fullmag_plan::StudyProblemCatalog =
            serde_json::from_slice(&cat_bytes).unwrap();
        let problem = catalog.entries()[0].problem();
        assert_eq!(
            problem.problem_meta.source_hash.as_deref(),
            Some(committed_sha.as_str())
        );
        assert!(
            problem
                .materials
                .iter()
                .any(|mat| (mat.saturation_magnetisation - 925e3).abs() < 1e-3),
            "Compute must execute committed S2_applied with Ms=925e3"
        );

        // 5. Unpatchable diff with commit=true marks unpatched_scene_drift=true on S2_applied
        //    and bumps script_revision without mutating scene_document.revision.
        let mut scene_v3_val = serde_json::to_value(&scene_v2).unwrap();
        scene_v3_val["objects"][0]["geometry"]["geometry_kind"] = json!("Sphere");
        let mut scene_v3: SceneDocument = serde_json::from_value(scene_v3_val).unwrap();
        scene_v3.revision = 3;
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.run = None;
            snapshot.runtime_status.is_busy = false;
            snapshot.runtime_status.code = "idle".to_string();
            snapshot.record_scene_history(scene_v3.clone());
            snapshot.scene_document = Some(scene_v3);
        }
        let unpatchable_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, scope_hdr.as_str())
                    .body(Body::from(
                        json!({
                            "mode": "preview",
                            "target_scene_revision": 3,
                            "commit": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unpatchable_resp.status(), StatusCode::OK);
        let unpatchable_json = json_body(unpatchable_resp).await;
        assert_eq!(unpatchable_json["committed"], false);
        assert_eq!(unpatchable_json["unpatched_scene_drift"], true);
        assert_eq!(unpatchable_json["script_revision"], 3);
        {
            let guard = state.current_live_state.read().await;
            let snapshot = guard.as_ref().unwrap();
            assert_eq!(snapshot.scene_document.as_ref().unwrap().revision, 3);
            let applied = snapshot.applied_script.as_ref().unwrap();
            assert!(applied.unpatched_scene_drift);
            assert_eq!(applied.scene_revision, 2);
            assert_eq!(applied.source_sha256, committed_sha);
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn get_script_returns_disk_source_and_disk_sha256_on_external_disk_drift() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let root = unique_temp_dir("fullmag-get-script-disk-source");
        let user_dir = root.join("user");
        let ws_dir = root.join("workspace");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&ws_dir).unwrap();

        let script_file = user_dir.join("external_drift.py");
        let applied_text = "import fullmag as fm\nstudy = fm.study(\"applied_v1\")\n";
        let applied_sha = crate::script::sha256_hex(applied_text.as_bytes());
        fs::write(&script_file, applied_text).unwrap();

        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            state_mut.current_workspace_root = ws_dir.clone();
        }
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.session.script_path = script_file.display().to_string();
            snapshot.script_revision = 1;
            snapshot.applied_script = Some(AppliedScriptSnapshot {
                source: applied_text.to_string(),
                source_sha256: applied_sha.clone(),
                disk_sha256_at_apply: Some(applied_sha.clone()),
                scene_revision: 1,
                bindings: Vec::new(),
                runtime_trace: Vec::new(),
                unpatched_scene_drift: false,
                dependency_fingerprints: BTreeMap::new(),
                generated_canonical: false,
                generated_scene_sha256: None,
            });
            snapshot.ensure_script_binding_identity(&ws_dir);
        }

        let app = build_v2_router().with_state(state.clone());

        // 1. Before external edit: disk_drift=false, disk_source omitted/null.
        let clean_resp = app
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
        assert_eq!(clean_resp.status(), StatusCode::OK);
        let clean_json = json_body(clean_resp).await;
        assert_eq!(clean_json["disk_drift"], false);
        assert_eq!(clean_json["disk_sha256"], applied_sha);
        assert!(clean_json.get("disk_source").is_none());

        // 2. External editor modifies disk file: GET /model/script preserves S2_applied in `source`
        //    and returns real disk text + hash in `disk_source` & `disk_sha256`!
        let external_text = "import fullmag as fm\n# edited in VS Code\nstudy = fm.study(\"disk_v2\")\n";
        let external_sha = crate::script::sha256_hex(external_text.as_bytes());
        fs::write(&script_file, external_text).unwrap();

        let drift_resp = app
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
        let drift_json = json_body(drift_resp).await;
        assert_eq!(drift_json["source"], applied_text);
        assert_eq!(drift_json["source_sha256"], applied_sha);
        assert_eq!(drift_json["disk_drift"], true);
        assert_eq!(drift_json["disk_sha256"], external_sha);
        assert_eq!(drift_json["disk_source"], external_text);

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn get_script_non_empty_scratch_render_failure_fails_closed_and_export_copies_never_collide() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let root = unique_temp_dir("fullmag-scratch-fail-closed");
        let ws_dir = root.join("workspace");
        let dir_a = root.join("a");
        let dir_b = root.join("b");
        fs::create_dir_all(&ws_dir).unwrap();
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();

        // 1. Export copy paths for two different `model.py` scripts MUST NOT collide.
        let path_a = dir_a.join("model.py");
        let path_b = dir_b.join("model.py");
        fs::write(&path_a, "import fullmag as fm\n# script A\n").unwrap();
        fs::write(&path_b, "import fullmag as fm\n# script B\n").unwrap();
        let copy_a = crate::script::managed_export_copy_path(&ws_dir, "test-session", &path_a);
        let copy_b = crate::script::managed_export_copy_path(&ws_dir, "test-session", &path_b);
        assert_ne!(
            copy_a, copy_b,
            "managed export copies for A/model.py and B/model.py must be keyed by binding identity"
        );

        // 2. Non-empty scratch scene whose canonical render fails MUST fail closed (422),
        //    NEVER silently stamp an empty starter template as S2_applied!
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.current_workspace_root = ws_dir.clone();
        }
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.session.script_path = String::new();
            snapshot.applied_script = None;
            let mut scene = crate::router_v2::tests::sample_scene_document();
            assert!(!scene.objects.is_empty());
            scene.objects[0].geometry.geometry_kind = "__unrenderable_geometry__".to_string();
            snapshot.scene_document = Some(scene);
        }

        let app = build_v2_router().with_state(state.clone());
        let resp = app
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
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(json_body(resp).await["code"], "script_render_failed");
        {
            let guard = state.current_live_state.read().await;
            assert!(
                guard.as_ref().unwrap().applied_script.is_none(),
                "failed scratch render must never stamp an empty template into S2_applied"
            );
        }

        // 3. Initial read of a `user_file` returns exact original user bytes even if a managed
        //    export copy already exists in workspace/exports/.
        fs::create_dir_all(copy_a.parent().unwrap()).unwrap();
        fs::write(&copy_a, "# stale canonical copy that must not override user_file\n").unwrap();
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.session.script_path = path_a.display().to_string();
            snapshot.applied_script = None;
        }
        let user_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/sessions/current/model/script")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(user_resp.status(), StatusCode::OK);
        let user_json = json_body(user_resp).await;
        assert_eq!(user_json["source"], "import fullmag as fm\n# script A\n");
        assert_eq!(user_json["origin"], "user_file");

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn patch_object_insert_emits_custom_region_name() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let base_scene = crate::router_v2::tests::sample_scene_document();
        let mut target_scene = base_scene.clone();
        target_scene.revision = base_scene.revision + 1;

        let mut added = base_scene.objects[0].clone();
        added.id = "region_named_added".to_string();
        added.name = "added_layer".to_string();
        added.region_name = Some("custom_core".to_string());
        added.transform = Default::default();
        added.magnetization_ref = None;
        added.region_overrides.clear();
        added.physics_stack.clear();
        added.object_mesh = None;
        added.mesh_override = None;
        added.regions.clear();
        added.allocated_region_ids.clear();
        added.material_parameter_fields.clear();
        added.absorbing_boundary = None;
        target_scene.objects.push(added);

        let source = "import fullmag as fm\nstudy = fm.study('insert_region_name')\nfilm = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name='film')\nfilm.Ms = 800e3\n";
        let source_sha = crate::script::sha256_hex(source.as_bytes());
        let base_rev = base_scene.revision;
        let target_rev = target_scene.revision;
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.record_scene_history(base_scene.clone());
            snapshot.record_scene_history(target_scene.clone());
            snapshot.scene_document = Some(target_scene);
            snapshot.script_revision = 1;
            snapshot.applied_script = Some(AppliedScriptSnapshot {
                source: source.to_string(),
                source_sha256: source_sha.clone(),
                disk_sha256_at_apply: None,
                scene_revision: base_rev,
                bindings: Vec::new(),
                runtime_trace: Vec::new(),
                unpatched_scene_drift: false,
                dependency_fingerprints: BTreeMap::new(),
                generated_canonical: false,
                generated_scene_sha256: None,
            });
        }

        let app = build_v2_router().with_state(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "base_scene_revision": base_rev,
                            "target_scene_revision": target_rev,
                            "source": source,
                            "source_sha256": source_sha,
                            "mode": "preview",
                            "ops": []
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = json_body(response).await;
        let result: fullmag_script_cst::SurgicalPatchResult =
            serde_json::from_value(body["result"].clone()).expect("typed surgical patch result");
        assert!(result.unpatchable.is_empty(), "{:?}", result.unpatchable);
        let patched = result.patched_source
            .expect("custom region name should produce a surgical script patch");
        assert!(
            patched
                .lines()
                .any(|line| line.trim() == "added_layer.region_name = 'custom_core'"),
            "custom region name was lost from the inserted object: {patched}"
        );
    }

    #[tokio::test]
    async fn patch_object_insert_fails_closed_on_unemitted_non_default_fields() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let base_scene = crate::router_v2::tests::sample_scene_document();
        let mut target_scene = base_scene.clone();
        target_scene.revision = base_scene.revision + 1;

        let mut added = base_scene.objects[0].clone();
        added.id = "rich_added_layer".to_string();
        added.name = "rich_added_layer".to_string();
        added.transform.translation = [15e-9, 0.0, 0.0];
        added.magnetization_ref = Some("vortex_init".to_string());
        added.physics_stack = vec![fullmag_authoring::ScriptBuilderMagneticInteractionEntry {
            kind: fullmag_authoring::ScriptBuilderMagneticInteractionKind::InterfacialDmi,
            enabled: true,
            params: None,
        }];
        target_scene.objects.push(added);

        let base_source = "import fullmag as fm\nstudy = fm.study('insert_completeness')\nfilm = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name='film')\nfilm.Ms = 800e3\n";
        let base_sha = crate::script::sha256_hex(base_source.as_bytes());
        let base_rev = base_scene.revision;
        let target_rev = target_scene.revision;

        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.record_scene_history(base_scene.clone());
            snapshot.record_scene_history(target_scene.clone());
            snapshot.scene_document = Some(target_scene.clone());
            snapshot.script_revision = 1;
            snapshot.applied_script = Some(AppliedScriptSnapshot {
                source: base_source.to_string(),
                source_sha256: base_sha.clone(),
                disk_sha256_at_apply: None,
                scene_revision: base_rev,
                bindings: Vec::new(),
                runtime_trace: Vec::new(),
                unpatched_scene_drift: false,
                dependency_fingerprints: BTreeMap::new(),
                generated_canonical: false,
                generated_scene_sha256: None,
            });
        }

        let app = build_v2_router().with_state(state.clone());
        let resp = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "base_scene_revision": base_rev,
                            "target_scene_revision": target_rev,
                            "source": base_source,
                            "source_sha256": base_sha,
                            "mode": "preview",
                            "ops": []
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = json_body(resp).await;
        let unpatchable = body["result"]["unpatchable"]
            .as_array()
            .expect("result.unpatchable array");
        let fields: Vec<&str> = unpatchable
            .iter()
            .filter_map(|item| item["field_path"].as_str())
            .collect();
        assert!(
            fields.contains(&"transform"),
            "non-default transform must fail closed: {fields:?}"
        );
        assert!(
            fields.contains(&"magnetization_ref"),
            "magnetization_ref must fail closed: {fields:?}"
        );
        assert!(
            fields.contains(&"physics_stack"),
            "physics_stack must fail closed: {fields:?}"
        );
        let edits = body["result"]["edits"]
            .as_array()
            .expect("result.edits array");
        assert!(
            edits.is_empty(),
            "must NOT emit partial InsertEntity that silently drops unemitted object fields: {edits:?}"
        );
    }

    #[tokio::test]
    async fn save_serializes_concurrent_writes_and_rejects_symlink_via_dirfd() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let root = unique_temp_dir("fullmag-save-concurrency");
        let user_dir = root.join("user");
        let ws_dir = root.join("workspace");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&ws_dir).unwrap();

        let target_file = user_dir.join("concurrent.py");
        let initial_bytes = "import fullmag as fm\nMS = 800e3\n";
        let initial_sha = crate::script::sha256_hex(initial_bytes.as_bytes());
        fs::write(&target_file, initial_bytes).unwrap();

        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            state_mut.current_workspace_root = ws_dir.clone();
        }
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.session.script_path = target_file.display().to_string();
            snapshot.ensure_script_binding_identity(&ws_dir);
        }

        let app = build_v2_router().with_state(state.clone());
        let req_a = Request::builder()
            .method(Method::POST)
            .uri("/v2/sessions/current/model/script/save")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "source": "import fullmag as fm\nMS = 810e3\n",
                    "target": "session_script",
                    "expected_disk_sha256": initial_sha
                })
                .to_string(),
            ))
            .unwrap();
        let req_b = Request::builder()
            .method(Method::POST)
            .uri("/v2/sessions/current/model/script/save")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "source": "import fullmag as fm\nMS = 820e3\n",
                    "target": "session_script",
                    "expected_disk_sha256": initial_sha
                })
                .to_string(),
            ))
            .unwrap();

        let (resp_a, resp_b) = tokio::join!(app.clone().oneshot(req_a), app.clone().oneshot(req_b));
        let mut statuses = vec![resp_a.unwrap().status(), resp_b.unwrap().status()];
        statuses.sort_by_key(|s| s.as_u16());
        assert_eq!(
            statuses,
            vec![StatusCode::OK, StatusCode::CONFLICT],
            "concurrent /save with identical expected_disk_sha256 must serialize so exactly one succeeds and the second sees 409 conflict"
        );

        #[cfg(unix)]
        {
            let real_outside = root.join("outside_secret.py");
            fs::write(&real_outside, "SECRET = 1\n").unwrap();
            let symlink_file = user_dir.join("sym_target.py");
            std::os::unix::fs::symlink(&real_outside, &symlink_file).unwrap();
            {
                let mut guard = state.current_live_state.write().await;
                let snapshot = guard.as_mut().unwrap();
                snapshot.session.script_path = symlink_file.display().to_string();
                snapshot.ensure_script_binding_identity(&ws_dir);
            }
            let sym_resp = app
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/v2/sessions/current/model/script/save")
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(
                            json!({
                                "source": "OVERWRITTEN = 1\n",
                                "target": "session_script"
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(sym_resp.status(), StatusCode::FORBIDDEN);
            assert_eq!(
                json_body(sym_resp).await["code"],
                "script_path_read_only_in_container"
            );
            assert_eq!(fs::read_to_string(&real_outside).unwrap(), "SECRET = 1\n");
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn bind_endpoint_rebinds_active_session_from_opaque_workspace_item_id_without_executing_python() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let root = unique_temp_dir("fullmag-bind-endpoint");
        let ws_dir = root.join("workspace");
        let user_dir = root.join("user_scripts");
        fs::create_dir_all(&ws_dir).unwrap();
        fs::create_dir_all(&user_dir).unwrap();

        let db_path = root.join("workspace.db");
        let (ws_db, _) = fullmag_workspace::Workspace::open(&db_path).expect("open temp workspace.db");
        let script_file = user_dir.join("bound_from_dialog.py");
        let script_bytes = "import fullmag as fm\nraise RuntimeError('MUST NEVER EXEC ON BIND')\n";
        let script_sha = crate::script::sha256_hex(script_bytes.as_bytes());
        fs::write(&script_file, script_bytes).unwrap();
        let script_receipt = ws_db
            .record(&fullmag_workspace::RecordEvent::new(
                fullmag_workspace::ItemKind::Script,
                &script_file,
                fullmag_workspace::EventKind::Save,
                fullmag_workspace::Actor::Desktop,
            ))
            .expect("record script item");

        let proj_file = user_dir.join("not_a_script.fms");
        fs::write(&proj_file, b"zipbytes").unwrap();
        let proj_receipt = ws_db
            .record(&fullmag_workspace::RecordEvent::new(
                fullmag_workspace::ItemKind::Project,
                &proj_file,
                fullmag_workspace::EventKind::Save,
                fullmag_workspace::Actor::Desktop,
            ))
            .expect("record project item");
        drop(ws_db);

        let pin_token = "desktop-bind-pin-99";
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            state_mut.repo_root = root.join("nonexistent-repo-root");
            state_mut.current_workspace_root = ws_dir.clone();
            state_mut.local_compute_operator_token = Some(Arc::<str>::from(pin_token));
            state_mut.workspace_db_path_override = Some(db_path.clone());
        }

        let (orig_binding_id, orig_binding_rev) = {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.session.script_path = String::new();
            snapshot.script_revision = 1;
            snapshot.ensure_script_binding_identity(&ws_dir)
        };

        let scope_hdr = session_scope_header_for(&state).await;
        let app = build_v2_router().with_state(state.clone());

        // 1. Missing session scope -> 400.
        let r_no_scope = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/bind")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(AUTHORING_PIN_HEADER, pin_token)
                    .body(Body::from(
                        json!({ "workspace_item_id": script_receipt.item_id.to_string() }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_no_scope.status(), StatusCode::BAD_REQUEST);

        // 2. Missing desktop authoring pin -> 403.
        let r_no_pin = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/bind")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .body(Body::from(
                        json!({ "workspace_item_id": script_receipt.item_id.to_string() }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_no_pin.status(), StatusCode::FORBIDDEN);

        // 3. Path-like string rejected (R2) -> 400.
        let r_path = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/bind")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .header(AUTHORING_PIN_HEADER, pin_token)
                    .body(Body::from(
                        json!({ "workspace_item_id": script_file.display().to_string() }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_path.status(), StatusCode::BAD_REQUEST);
        assert_eq!(json_body(r_path).await["code"], "script_bind_invalid_item_id");

        // 4. Non-script workspace item -> 400.
        let r_non_script = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/bind")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .header(AUTHORING_PIN_HEADER, pin_token)
                    .body(Body::from(
                        json!({ "workspace_item_id": proj_receipt.item_id.to_string() }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_non_script.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            json_body(r_non_script).await["code"],
            "script_bind_invalid_item_kind"
        );

        // 5. Unknown workspace item -> 404.
        let r_missing = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/bind")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .header(AUTHORING_PIN_HEADER, pin_token)
                    .body(Body::from(json!({ "workspace_item_id": "999999" }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_missing.status(), StatusCode::NOT_FOUND);

        // 5b. Blocked under RUN_LOCKED -> 409 accepted_execution_input_locked!
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.runtime_status.is_busy = true;
            snapshot.runtime_status.code = "running".to_string();
        }
        let r_locked = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/bind")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .header(AUTHORING_PIN_HEADER, pin_token)
                    .body(Body::from(
                        json!({ "workspace_item_id": script_receipt.item_id.to_string() }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_locked.status(), StatusCode::CONFLICT);
        assert_eq!(
            json_body(r_locked).await["code"],
            "accepted_execution_input_locked"
        );
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.runtime_status.is_busy = false;
            snapshot.runtime_status.code = "awaiting_command".to_string();
        }

        // 6. Valid opaque workspace script item -> 200 OK, rebinds session, bumps revisions, emits thin WS!
        let mut ws_rx = state.current_live_realtime_events.subscribe();
        let r_ok = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/bind")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &scope_hdr)
                    .header(AUTHORING_PIN_HEADER, pin_token)
                    .body(Body::from(
                        json!({ "workspace_item_id": script_receipt.item_id.to_string() }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_ok.status(), StatusCode::OK);
        let ok_json = json_body(r_ok).await;
        assert_ne!(ok_json["script_binding_id"].as_str(), Some(orig_binding_id.as_str()));
        assert!(ok_json["binding_revision"].as_u64().unwrap() > orig_binding_rev);
        assert_eq!(ok_json["script_revision"], 2);
        assert_eq!(ok_json["disk_sha256"], script_sha);

        {
            let guard = state.current_live_state.read().await;
            let snapshot = guard.as_ref().unwrap();
            assert_eq!(
                PathBuf::from(&snapshot.session.script_path),
                fs::canonicalize(&script_file).unwrap()
            );
        }

        let ws_record = ws_rx.try_recv().expect("thin WS Script invalidation emitted on /bind");
        assert!(!ws_record.json.contains("MUST NEVER EXEC ON BIND"));
        assert!(!ws_record.json.contains("bound_from_dialog.py"));

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn save_lf_buffer_into_crlf_file_clears_unsaved_to_disk_on_save_and_get() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let root = unique_temp_dir("fullmag-save-lf-crlf");
        let user_dir = root.join("user");
        let ws_dir = root.join("workspace");
        fs::create_dir_all(&user_dir).unwrap();
        fs::create_dir_all(&ws_dir).unwrap();

        let script_file = user_dir.join("crlf_study.py");
        let initial_crlf = "import fullmag as fm\r\nMS = 800e3\r\n";
        let initial_disk_sha = crate::script::sha256_hex(initial_crlf.as_bytes());
        fs::write(&script_file, initial_crlf).unwrap();

        // S2_applied holds LF bytes after surgical patch / editor apply, while disk uses CRLF.
        let applied_lf = "import fullmag as fm\nMS = 900e3\n";
        let applied_lf_sha = crate::script::sha256_hex(applied_lf.as_bytes());
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            state_mut.current_workspace_root = ws_dir.clone();
        }
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.session.script_path = script_file.display().to_string();
            snapshot.script_revision = 1;
            snapshot.applied_script = Some(AppliedScriptSnapshot {
                source: applied_lf.to_string(),
                source_sha256: applied_lf_sha.clone(),
                disk_sha256_at_apply: Some(initial_disk_sha.clone()),
                scene_revision: 1,
                bindings: Vec::new(),
                runtime_trace: Vec::new(),
                unpatched_scene_drift: false,
                dependency_fingerprints: BTreeMap::new(),
                generated_canonical: false,
                generated_scene_sha256: None,
            });
            snapshot.ensure_script_binding_identity(&ws_dir);
        }

        let app = build_v2_router().with_state(state.clone());
        let save_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/save")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": applied_lf,
                            "target": "session_script",
                            "expected_disk_sha256": initial_disk_sha
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(save_resp.status(), StatusCode::OK);
        let save_json = json_body(save_resp).await;
        // File on disk preserves CRLF bytes, yet unsaved_to_disk MUST clear to false!
        assert_eq!(
            fs::read(&script_file).unwrap(),
            b"import fullmag as fm\r\nMS = 900e3\r\n"
        );
        assert_eq!(save_json["unsaved_to_disk"], false);

        // Subsequent GET /model/script must ALSO report unsaved_to_disk == false & disk_drift == false!
        let get_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/v2/sessions/current/model/script")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);
        let get_json = json_body(get_resp).await;
        assert_eq!(get_json["unsaved_to_disk"], false);
        assert_eq!(get_json["disk_drift"], false);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn collect_dependency_fingerprints_tracks_imported_geometry_and_fem_domain_mesh_source_field() {
        let root = unique_temp_dir("fullmag-dep-source-field");
        let mesh_dir = root.join("mesh");
        fs::create_dir_all(&mesh_dir).unwrap();
        let script_path = root.join("fem_imported.py");
        let stl_path = root.join("shape.stl");
        let msh_path = mesh_dir.join("domain.msh");
        fs::write(&script_path, b"import fullmag as fm\n").unwrap();
        fs::write(&stl_path, b"solid shape\nendsolid shape\n").unwrap();
        fs::write(&msh_path, b"$MeshFormat\n4.1 0 8\n$EndMeshFormat\n").unwrap();

        let mut scene = crate::router_v2::tests::sample_scene_document();
        scene.objects[0].geometry.geometry_kind = "imported".to_string();
        scene.objects[0].geometry.geometry_params = json!({ "source": "shape.stl" });
        scene.study.fem_domain_mesh = Some(fullmag_authoring::SceneFemDomainMeshReference {
            source: "mesh/domain.msh".to_string(),
            sha256: "0".repeat(64),
            build_requested: false,
        });
        scene.study.study_pipeline = Some(serde_json::from_value(json!({
            "version": "study_pipeline.v1",
            "nodes": [{
                "node_kind": "primitive",
                "id": "relax_0",
                "label": "Relax",
                "stage_kind": "relax",
                "source": "script_imported"
            }]
        })).unwrap());

        // Even with empty `runtime_dependencies` (simulating `lightweight_assets=True`),
        // `collect_dependency_fingerprints` MUST hash both `shape.stl` and `mesh/domain.msh`
        // while ignoring non-file `"source": "script_imported"`.
        let deps = diff::collect_dependency_fingerprints(&scene, &[], &[], &script_path);
        assert_eq!(
            deps.get("shape.stl").map(String::as_str),
            Some(crate::script::sha256_hex(b"solid shape\nendsolid shape\n").as_str()),
            "ImportedGeometry.geometry_params.source must be fingerprinted: {deps:?}"
        );
        assert_eq!(
            deps.get("mesh/domain.msh").map(String::as_str),
            Some(crate::script::sha256_hex(b"$MeshFormat\n4.1 0 8\n$EndMeshFormat\n").as_str()),
            "fem_domain_mesh.source must be fingerprinted: {deps:?}"
        );
        assert!(
            !deps.contains_key("script_imported"),
            "non-file pipeline source enum string must never be fingerprinted: {deps:?}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn docker_dev_browser_script_authoring_allows_apply_without_operator_token_while_desktop_enforces_pin()
    {
        let root = unique_temp_dir("fullmag-docker-dev-pin");
        let ws_dir = root.join("workspace");
        let user_dir = root.join("user_scripts");
        fs::create_dir_all(&ws_dir).unwrap();
        fs::create_dir_all(&user_dir).unwrap();

        let script_file = user_dir.join("study.py");
        let initial_source = r#"import fullmag as fm

study = fm.study("docker_dev_pin_test")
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
        let edited_source = initial_source.replace("800e3", "860e3");
        let edited_sha = crate::script::sha256_hex(edited_source.as_bytes());
        fs::write(&script_file, initial_source).unwrap();

        let operator_token = "0123456789abcdef0123456789abcdef";

        // (a) Direct Docker DEV backend (`docker_dev_browser_script_authoring: true`,
        //     `local_compute_operator_token: Some(...)`, `script_authoring_pin: None`):
        //     Browser `/apply` MUST succeed with 3-part scope + valid R3 consent WITHOUT the
        //     backend-only operator token, while STILL rejecting missing scope / missing consent!
        let mut dev_state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let state_mut = Arc::get_mut(&mut dev_state).expect("uniquely owned");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.current_workspace_root = ws_dir.clone();
            state_mut.local_compute_operator_token = Some(Arc::<str>::from(operator_token));
            state_mut.script_authoring_pin = None;
            state_mut.docker_dev_browser_script_authoring = true;
        }
        let (binding_id, binding_rev) = {
            let mut guard = dev_state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.session.script_path = script_file.display().to_string();
            let mut scene = crate::router_v2::tests::sample_scene_document();
            scene.revision = 1;
            snapshot.scene_document = Some(scene);
            snapshot.script_revision = 1;
            snapshot.ensure_script_binding_identity(&ws_dir)
        };
        let scope_hdr = session_scope_header_for(&dev_state).await;
        let dev_app = build_v2_router().with_state(dev_state.clone());

        // Missing x-fullmag-session-scope -> still 400 missing_session_scope.
        let no_scope = dev_app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/apply")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "source": edited_source,
                            "base_scene_revision": 1,
                            "consent": {
                                "executed_by_user": true,
                                "script_sha256": edited_sha,
                                "script_binding_id": binding_id,
                                "binding_revision": binding_rev
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(no_scope.status(), StatusCode::BAD_REQUEST);
        assert_eq!(json_body(no_scope).await["code"], "missing_session_scope");

        // Missing R3 consent (`executed_by_user: false`) -> still 400 script_consent_required.
        let no_consent = dev_app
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
                            "base_scene_revision": 1,
                            "consent": {
                                "executed_by_user": false,
                                "script_sha256": edited_sha,
                                "script_binding_id": binding_id,
                                "binding_revision": binding_rev
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(no_consent.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            json_body(no_consent).await["code"],
            "script_consent_required"
        );

        // Valid 3-part scope + valid R3 consent WITHOUT operator token -> 200 OK!
        let dev_ok = dev_app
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
                            "base_scene_revision": 1,
                            "consent": {
                                "executed_by_user": true,
                                "script_sha256": edited_sha,
                                "script_binding_id": binding_id,
                                "binding_revision": binding_rev
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let dev_status = dev_ok.status();
        let dev_body = json_body(dev_ok).await;
        assert_eq!(
            dev_status,
            StatusCode::OK,
            "Docker DEV browser /apply must succeed with scope+consent without operator token: {dev_body:?}"
        );
        assert_eq!(dev_body["scene_revision"], 2);
        assert_eq!(dev_body["source_sha256"], edited_sha);

        // (b) Explicit `script_authoring_pin: Some(...)` overrides Docker DEV and enforces 403.
        let mut explicit_pin_state =
            crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let state_mut = Arc::get_mut(&mut explicit_pin_state).expect("uniquely owned");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.current_workspace_root = ws_dir.clone();
            state_mut.local_compute_operator_token = Some(Arc::<str>::from(operator_token));
            state_mut.script_authoring_pin = Some(Arc::<str>::from("explicit-override-pin"));
            state_mut.docker_dev_browser_script_authoring = true;
        }
        let explicit_scope = session_scope_header_for(&explicit_pin_state).await;
        let explicit_app = build_v2_router().with_state(explicit_pin_state);
        let explicit_rejected = explicit_app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/apply")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &explicit_scope)
                    .body(Body::from(
                        json!({
                            "source": edited_source,
                            "consent": {
                                "executed_by_user": true,
                                "script_sha256": edited_sha,
                                "script_binding_id": binding_id,
                                "binding_revision": binding_rev
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(explicit_rejected.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            json_body(explicit_rejected).await["code"],
            "script_authoring_pin_required"
        );

        // (c) Desktop/Tauri mode (`docker_dev_browser_script_authoring: false`,
        //     `local_compute_operator_token: Some(...)`): missing pin MUST still return 403!
        let mut desktop_state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let state_mut = Arc::get_mut(&mut desktop_state).expect("uniquely owned");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.current_workspace_root = ws_dir.clone();
            state_mut.local_compute_operator_token = Some(Arc::<str>::from(operator_token));
            state_mut.script_authoring_pin = None;
            state_mut.docker_dev_browser_script_authoring = false;
        }
        let desktop_scope = session_scope_header_for(&desktop_state).await;
        let desktop_app = build_v2_router().with_state(desktop_state);
        let desktop_rejected = desktop_app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/apply")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, &desktop_scope)
                    .body(Body::from(
                        json!({
                            "source": edited_source,
                            "consent": {
                                "executed_by_user": true,
                                "script_sha256": edited_sha,
                                "script_binding_id": binding_id,
                                "binding_revision": binding_rev
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(desktop_rejected.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            json_body(desktop_rejected).await["code"],
            "script_authoring_pin_required"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn replace_scene_from_empty_starter_resets_stale_script_and_renders_canonical_project_script()
    {
        let root = unique_temp_dir("fullmag-replace-scene-starter");
        let ws_replace = root.join("ws-replace");
        let ws_incremental = root.join("ws-incremental");
        fs::create_dir_all(&ws_replace).unwrap();
        fs::create_dir_all(&ws_incremental).unwrap();

        let build_empty_scene = || {
            let mut scene = crate::router_v2::tests::sample_scene_document();
            scene.revision = 0;
            scene.objects.clear();
            scene.materials.clear();
            scene.magnetization_assets.clear();
            scene.couplings.clear();
            scene.selections.clear();
            scene.magnetization_constraints.clear();
            scene.current_transports.clear();
            scene.spin_transports.clear();
            scene.spin_torques.clear();
            scene.oersted_fields.clear();
            scene.antenna_port_modes.clear();
            scene.antenna_field_solve_stages.clear();
            scene.antenna_target_projections.clear();
            scene.solved_antenna_drives.clear();
            scene.antenna_spectrum_requests.clear();
            scene.elasticity_modules.clear();
            scene.magnetoelastic_modules.clear();
            scene.acoustic_drives.clear();
            scene.mechanical_bcs.clear();
            scene.mechanical_interfaces.clear();
            scene.mechanical_loads.clear();
            scene.field_drives.drives.clear();
            scene.field_drives.mask_drives.clear();
            scene.monitors.planar.clear();
            assert!(
                crate::script::scene_is_genuinely_empty(&scene),
                "empty scene fixture must satisfy scene_is_genuinely_empty"
            );
            scene
        };

        // Part A: Empty rev-0 session -> GET /model/script stamps 9-line starter -> ReplaceScene
        // with a real non-empty scene MUST clear stale starter, emit Script WS invalidation, and
        // render the full canonical project script IN_SYNC on the next GET /model/script!
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.current_workspace_root = ws_replace.clone();
        }
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.session.script_path.clear();
            snapshot.session.problem_name = "template_race_demo".to_string();
            let mut empty = build_empty_scene();
            empty.scene.name = "template_race_demo".to_string();
            snapshot.scene_document = Some(empty);
            snapshot.applied_script = None;
            snapshot.script_revision = 0;
        }
        let app = build_v2_router().with_state(state.clone());

        // 1. Premature GET /model/script races in while rev-0 scene is still empty.
        let starter_resp = app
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
        assert_eq!(starter_resp.status(), StatusCode::OK);
        let starter_json = json_body(starter_resp).await;
        assert_eq!(starter_json["origin"], "generated");
        assert_eq!(starter_json["script_revision"], 1);
        assert_eq!(starter_json["scene_revision"], 0);
        let starter_source = starter_json["source"].as_str().unwrap().to_string();
        assert!(starter_source.contains("template_race_demo"));

        // 2. ReplaceScene commits a full non-empty project scene at rev=1.
        let mut project_scene = crate::router_v2::tests::sample_scene_document();
        project_scene.revision = 0;
        project_scene.scene.name = "umag_sp1_demo".to_string();
        assert!(!crate::script::scene_is_genuinely_empty(&project_scene));

        let mut ws_rx = state.current_live_realtime_events.subscribe();
        let replace_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/transactions")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "kind": "replace_scene",
                            "base_revision": 0,
                            "scene": serde_json::to_value(&project_scene).unwrap()
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let replace_status = replace_resp.status();
        let replace_body = json_body(replace_resp).await;
        assert_eq!(
            replace_status,
            StatusCode::OK,
            "ReplaceScene must succeed: {replace_body:?}"
        );
        assert_eq!(replace_body["scene_revision"], 1);

        // Verify stale empty starter was cleared and script_revision bumped to 2 inside the same lock.
        {
            let guard = state.current_live_state.read().await;
            let snapshot = guard.as_ref().unwrap();
            assert!(
                snapshot.applied_script.is_none(),
                "ReplaceScene from empty rev-0 starter must clear stale applied_script"
            );
            assert!(
                snapshot.session.script_path.is_empty(),
                "ReplaceScene from empty rev-0 starter must clear generated starter script_path"
            );
            assert_eq!(snapshot.script_revision, 2);
        }
        // Verify thin WS batch emitted Script invalidation at revision 2 immediately.
        let ws_record = ws_rx
            .try_recv()
            .expect("ReplaceScene must emit thin WS batch");
        let ws_event: LiveRealtimeServerEvent = serde_json::from_str(&ws_record.json).unwrap();
        match ws_event {
            LiveRealtimeServerEvent::ResourceBatchChanged { payload, .. } => {
                assert!(
                    payload.changes.iter().any(|c| {
                        matches!(c.resource, RealtimeResourceName::Script) && c.revision == 2
                    }),
                    "ReplaceScene WS batch must invalidate Script at revision 2: {:?}",
                    payload.changes
                );
            }
            other => panic!("expected ResourceBatchChanged, got {other:?}"),
        }

        // 3. Subsequent GET /model/script renders the full canonical project script IN_SYNC!
        let rendered_resp = app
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
        let rendered_status = rendered_resp.status();
        let rendered_json = json_body(rendered_resp).await;
        assert_eq!(
            rendered_status,
            StatusCode::OK,
            "GET /model/script after ReplaceScene must render full project script: {rendered_json:?}"
        );
        let rendered_source = rendered_json["source"].as_str().unwrap();
        assert_ne!(
            rendered_source, starter_source,
            "GET /model/script must render real project scene instead of stale 9-line starter"
        );
        assert!(
            rendered_source.contains("fm.Box") || rendered_source.contains(".geometry("),
            "rendered project script must include authored geometry: {rendered_source}"
        );
        assert_eq!(rendered_json["origin"], "generated");
        assert_eq!(rendered_json["scene_revision"], 1);
        assert_eq!(rendered_json["unpatched_scene_drift"], false);
        assert_eq!(rendered_json["unsaved_to_disk"], false);
        assert_eq!(rendered_json["disk_drift"], false);

        // Part B: Incremental `create_object` on an empty rev-0 starter MUST NOT wipe applied_script!
        let mut inc_state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let state_mut = Arc::get_mut(&mut inc_state).expect("uniquely owned");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.current_workspace_root = ws_incremental.clone();
        }
        {
            let mut guard = inc_state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.session.script_path.clear();
            snapshot.session.problem_name = "incremental_starter_demo".to_string();
            let mut empty = build_empty_scene();
            empty.scene.name = "template_race_demo".to_string();
            snapshot.scene_document = Some(empty);
            snapshot.applied_script = None;
            snapshot.script_revision = 0;
        }
        let inc_app = build_v2_router().with_state(inc_state.clone());
        let inc_starter = inc_app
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
        assert_eq!(inc_starter.status(), StatusCode::OK);
        let inc_starter_sha = json_body(inc_starter).await["source_sha256"]
            .as_str()
            .unwrap()
            .to_string();

        let create_resp = inc_app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/transactions")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "kind": "create_object",
                            "base_revision": 0,
                            "object_id": "magnet_1",
                            "name": "Magnet 1",
                            "geometry": {
                                "geometry_kind": "Box",
                                "geometry_params": { "size": [100e-9, 50e-9, 10e-9] }
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let create_status = create_resp.status();
        let create_body = json_body(create_resp).await;
        assert_eq!(
            create_status,
            StatusCode::OK,
            "incremental create_object must succeed: {create_body:?}"
        );
        assert_eq!(create_body["scene_revision"], 1);
        {
            let guard = inc_state.current_live_state.read().await;
            let snapshot = guard.as_ref().unwrap();
            let applied = snapshot
                .applied_script
                .as_ref()
                .expect("incremental create_object must preserve applied_script for surgical patching");
            assert_eq!(applied.source_sha256, inc_starter_sha);
            assert_eq!(applied.scene_revision, 0);
            assert_eq!(snapshot.script_revision, 1);
            assert!(
                applied.generated_canonical,
                "LazyScratch starter must remain tagged generated_canonical=true"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    fn build_genuinely_empty_scene(name: &str, revision: u64) -> SceneDocument {
        let mut scene = crate::router_v2::tests::sample_scene_document();
        scene.revision = revision;
        scene.scene.name = name.to_string();
        scene.objects.clear();
        scene.couplings.clear();
        scene.materials.clear();
        scene.magnetization_assets.clear();
        scene.selections.clear();
        scene.magnetization_constraints.clear();
        scene.current_transports.clear();
        scene.spin_transports.clear();
        scene.spin_torques.clear();
        scene.oersted_fields.clear();
        scene.antenna_port_modes.clear();
        scene.antenna_field_solve_stages.clear();
        scene.antenna_target_projections.clear();
        scene.solved_antenna_drives.clear();
        scene.antenna_spectrum_requests.clear();
        scene.elasticity_modules.clear();
        scene.magnetoelastic_modules.clear();
        scene.acoustic_drives.clear();
        scene.mechanical_bcs.clear();
        scene.mechanical_interfaces.clear();
        scene.mechanical_loads.clear();
        scene.field_drives.drives.clear();
        scene.field_drives.mask_drives.clear();
        scene.monitors.planar.clear();
        assert!(crate::script::scene_is_genuinely_empty(&scene));
        scene
    }

    #[tokio::test]
    async fn starter_script_uses_valid_engine_and_device_calls_and_executes_in_apply() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let root = unique_temp_dir("fullmag-starter-script-apply");
        let ws_dir = root.join("workspace");
        fs::create_dir_all(&ws_dir).unwrap();
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.current_workspace_root = ws_dir.clone();
        }
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.session.script_path.clear();
            snapshot.session.problem_name = "starter_apply_smoke".to_string();
            snapshot.session.requested_backend = "fdm".to_string();
            snapshot.session.requested_device = "auto".to_string();
            snapshot.session.requested_precision = "double".to_string();
            let mut empty = build_genuinely_empty_scene("starter_apply_smoke", 1);
            empty.study.requested_backend = "fdm".to_string();
            empty.study.requested_device = "auto".to_string();
            empty.study.requested_precision = "double".to_string();
            snapshot.record_scene_history(empty.clone());
            snapshot.scene_document = Some(empty);
            snapshot.applied_script = None;
            snapshot.script_revision = 0;
        }
        let app = build_v2_router().with_state(state.clone());

        let get_resp = app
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
        assert_eq!(get_resp.status(), StatusCode::OK);
        let get_json = json_body(get_resp).await;
        let starter_source = get_json["source"].as_str().unwrap().to_string();
        assert!(
            starter_source.contains("study.engine(\"fdm\")\nstudy.device(\"auto\", precision=\"double\")"),
            "starter script must emit separate study.engine() and study.device() calls, got:\n{starter_source}"
        );
        assert!(
            !starter_source.contains("study.engine(\"fdm\", device="),
            "starter script must never pass device= to StudyBuilder.engine()"
        );

        let scope_hdr = {
            let guard = state.current_live_state.read().await;
            crate::current_live_publisher_scope_header(&state, guard.as_ref().unwrap())
        };
        let completed_from_starter = format!(
            "{starter_source}film = study.geometry(fm.Box(100e-9, 50e-9, 10e-9), name=\"film\")\nfilm.Ms = 800e3\nfilm.Aex = 13e-12\nfilm.alpha = 0.01\n"
        );
        let completed_sha = crate::script::sha256_hex(completed_from_starter.as_bytes());
        let apply_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/apply")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, scope_hdr)
                    .body(Body::from(
                        json!({
                            "source": completed_from_starter,
                            "base_scene_revision": 1,
                            "expected_script_revision": 1,
                            "consent": {
                                "executed_by_user": true,
                                "script_sha256": completed_sha,
                                "script_binding_id": get_json["script_binding_id"],
                                "binding_revision": get_json["binding_revision"],
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = apply_resp.status();
        let body = json_body(apply_resp).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "applying starter script with an authored magnet must succeed without TypeError: {body:?}"
        );
        {
            let guard = state.current_live_state.read().await;
            let applied = guard.as_ref().unwrap().applied_script.as_ref().unwrap();
            assert!(
                !applied.generated_canonical,
                "explicit user /apply must transition applied_script to user-owned (generated_canonical=false)"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn generated_scratch_patch_recovers_via_canonical_rerender_and_syncs_clears_drift() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let root = unique_temp_dir("fullmag-scratch-canonical-rerender");
        let ws_dir = root.join("workspace");
        fs::create_dir_all(&ws_dir).unwrap();
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned");
            state_mut.repo_root = crate::script::repo_root();
            state_mut.current_workspace_root = ws_dir.clone();
        }
        let empty = build_genuinely_empty_scene("scratch_gui_flow", 1);
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active session");
            snapshot.session.script_path.clear();
            snapshot.session.problem_name = "scratch_gui_flow".to_string();
            snapshot.record_scene_history(empty.clone());
            snapshot.scene_document = Some(empty.clone());
            snapshot.applied_script = None;
            snapshot.script_revision = 0;
        }
        let app = build_v2_router().with_state(state.clone());

        // 1. Hydrate empty starter script (`generated_canonical = true`, rev = 1).
        let get_resp = app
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
        assert_eq!(get_resp.status(), StatusCode::OK);
        let starter_json = json_body(get_resp).await;
        let starter_source = starter_json["source"].as_str().unwrap().to_string();

        // 2. Advance GUI scene with non-patchable study/physics fields (full valid scene rev=2).
        let mut complete_scene = crate::router_v2::tests::sample_scene_document();
        complete_scene.revision = 2;
        complete_scene.scene.name = "scratch_gui_flow".to_string();
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.record_scene_history(complete_scene.clone());
            snapshot.scene_document = Some(complete_scene.clone());
        }
        let scope_hdr = {
            let guard = state.current_live_state.read().await;
            crate::current_live_publisher_scope_header(&state, guard.as_ref().unwrap())
        };

        // 3. Auto-sync `/patch` (`commit: true`) detects unmapped GUI fields on an untouched
        //    generated scratch script and recovers automatically via canonical re-render!
        let patch_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/script/patch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, scope_hdr.as_str())
                    .body(Body::from(
                        json!({
                            "mode": "preview",
                            "source": starter_source,
                            "base_scene_revision": 1,
                            "target_scene_revision": 2,
                            "commit": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(patch_resp.status(), StatusCode::OK);
        let patch_json = json_body(patch_resp).await;
        assert_eq!(patch_json["committed"], true, "generated scratch must recover cleanly: {patch_json:?}");
        assert_eq!(patch_json["unpatched_scene_drift"], false);
        assert!(
            patch_json["result"]["unpatchable"]
                .as_array()
                .is_none_or(|arr| arr.is_empty()),
            "canonical re-render must clear unpatchable items: {patch_json:?}"
        );
        let rerendered = patch_json["result"]["patched_source"].as_str().unwrap();
        assert!(
            rerendered.contains(".geometry("),
            "re-rendered script must reflect authored geometry: {rerendered}"
        );
        assert_eq!(
            fs::read_to_string(ws_dir.join("scene_document.py")).unwrap(),
            rerendered,
            "managed scene_document.py must stay synchronized on disk"
        );

        // 4. Even if drift is forced on a generated_canonical script, `POST /model/syncs`
        //    regenerates `scene_document.py`, updates `applied_script`, clears drift, and emits WS!
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            let applied = snapshot.applied_script.as_mut().unwrap();
            applied.unpatched_scene_drift = true;
            applied.scene_revision = 1;
        }
        let mut ws_rx = state.current_live_realtime_events.subscribe();
        let sync_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/sessions/current/model/syncs")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(session_scope::HEADER_NAME, scope_hdr.as_str())
                    .body(Body::from(json!({ "expected_scene_revision": 2 }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sync_resp.status(), StatusCode::OK);
        {
            let guard = state.current_live_state.read().await;
            let applied = guard.as_ref().unwrap().applied_script.as_ref().unwrap();
            assert!(!applied.unpatched_scene_drift, "/model/syncs must clear drift");
            assert_eq!(applied.scene_revision, 2, "/model/syncs must advance applied scene_revision");
            assert!(applied.generated_canonical);
        }
        let ws_record = ws_rx
            .try_recv()
            .expect("/model/syncs must emit thin WS Script invalidation");
        let ws_event: LiveRealtimeServerEvent = serde_json::from_str(&ws_record.json).unwrap();
        match ws_event {
            LiveRealtimeServerEvent::ResourceBatchChanged { payload, .. } => {
                assert!(payload
                    .changes
                    .iter()
                    .any(|c| matches!(c.resource, RealtimeResourceName::Script)));
            }
            other => panic!("expected ResourceBatchChanged, got {other:?}"),
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn incomplete_physics_lowering_returns_clean_error_without_python_traceback() {
        let root = crate::script::repo_root();
        let temp = unique_temp_dir("fullmag-incomplete-physics-err");
        fs::create_dir_all(&temp).unwrap();
        let mut scene_val = serde_json::to_value(crate::router_v2::tests::sample_scene_document())
            .expect("serialize sample scene");
        if let Some(objects) = scene_val["objects"].as_array_mut() {
            for obj in objects {
                obj["physics_stack"] = json!([]);
            }
        }
        if let Some(materials) = scene_val["materials"].as_array_mut() {
            for mat in materials {
                if let Some(props) = mat["properties"].as_object_mut() {
                    for key in ["Ku1", "Ku2", "ku1", "ku2", "Kc1", "Kc2", "kc1", "kc2"] {
                        props.remove(key);
                    }
                }
            }
        }
        scene_val["couplings"] = json!([]);
        scene_val["study"]["exchange_enabled"] = json!(false);
        scene_val["study"]["demag_enabled"] = json!(false);
        scene_val["study"]["external_field"] = Value::Null;
        scene_val["study"]["rotated_interfacial_dmi"] = Value::Null;
        let scene: SceneDocument = serde_json::from_value(scene_val).expect("deserialize scene");
        let requested = fullmag_application::RequestedExecution {
            backend: "fdm".to_string(),
            device: "cpu".to_string(),
            precision: "double".to_string(),
            mode: "strict".to_string(),
            minimum_resources: None,
        };
        let err = crate::script::scene_document_to_authored_script_config_with_asset_root(
            &root,
            &temp,
            None,
            &scene,
            &requested,
        )
        .expect_err("incomplete physics must fail lowering");
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert_eq!(err.code.as_deref(), Some("scene_incomplete_physics"));
        assert!(
            !err.message.contains("Traceback (most recent call last)"),
            "UI error must not dump raw Python traceback: {}",
            err.message
        );
        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn fem_geometry_order_patch_has_a_distinct_binding() {
        use fullmag_ir::FemGeometryOrderIR::{Auto, Quadratic};
        let mut base = crate::router_v2::tests::sample_scene_document();
        base.study.requested_backend = "fem".into();
        let mut target = base.clone();
        target.study.fem_geometry_order = Some(Auto);
        let insert = diff::diff_scenes_to_patch_ops(
            &base, &target, &[], ConstEditStrategy::Protect, false,
        );
        assert!(insert.unmapped_diffs.is_empty(), "{:?}", insert.unmapped_diffs);
        assert!(matches!(insert.ops.as_slice(), [ScenePatchOp::InsertEntity { payload, .. }]
            if payload["fem_geometry_order"] == "auto"));
        let schema = &cached_enriched_dsl_schema().unwrap().schema;
        let script = "import fullmag as fm\nstudy = fm.study('body')\nstudy.fem_geometry_order('auto')\n";
        let trace = [serde_json::from_value::<fullmag_script_cst::RuntimeCallSite>(json!({
            "scope": "base", "field_path": "fem_geometry_order",
            "f_lineno": 3, "callee_name": "fem_geometry_order", "evaluated_value": "auto"
        })).unwrap()];
        let bindings = join_provenance_for_file(script, None, schema, &trace);
        base = target.clone();
        target.study.fem_geometry_order = Some(Quadratic);
        let update = diff::diff_scenes_to_patch_ops(
            &base, &target, &bindings, ConstEditStrategy::Protect, false,
        );
        assert!(update.unmapped_diffs.is_empty(), "{:?}", update.unmapped_diffs);
        assert!(matches!(update.ops.as_slice(), [ScenePatchOp::UpdateValue { value, .. }]
            if value == "quadratic"));
    }

    #[test]
    fn p2_formulation_patch_cannot_overwrite_the_mesh_or_field_order() {
        use fullmag_ir::FemP2FormulationIR::{BernsteinLumped, LagrangeConsistent};
        let mut base = crate::router_v2::tests::sample_scene_document();
        base.study.requested_backend = "fem".into();
        base.study.fem_magnetization_order = Some(2);
        let mut target = base.clone();
        target.study.fem_p2_formulation = Some(LagrangeConsistent);
        let insert = diff::diff_scenes_to_patch_ops(&base, &target, &[], ConstEditStrategy::Protect, false);
        assert!(insert.unmapped_diffs.is_empty(), "{:?}", insert.unmapped_diffs);
        assert!(matches!(insert.ops.as_slice(), [ScenePatchOp::InsertEntity { payload, .. }]
            if payload["fem_p2_formulation"] == "lagrange_consistent"));
        let schema = &cached_enriched_dsl_schema().unwrap().schema;
        let script = "import fullmag as fm\nstudy = fm.study('body')\nstudy.fem_magnetization_order(2)\nstudy.fem_p2_formulation('lagrange_consistent')\n";
        let trace = [serde_json::from_value::<fullmag_script_cst::RuntimeCallSite>(json!({
            "scope": "base", "field_path": "fem_p2_formulation",
            "f_lineno": 4, "callee_name": "fem_p2_formulation", "evaluated_value": "lagrange_consistent"
        })).unwrap()];
        let bindings = join_provenance_for_file(script, None, schema, &trace);
        base = target.clone();
        target.study.fem_p2_formulation = Some(BernsteinLumped);
        let update = diff::diff_scenes_to_patch_ops(&base, &target, &bindings, ConstEditStrategy::Protect, false);
        assert!(update.unmapped_diffs.is_empty(), "{:?}", update.unmapped_diffs);
        assert!(matches!(update.ops.as_slice(), [ScenePatchOp::UpdateValue { field_path, value, .. }]
            if field_path.ends_with("fem_p2_formulation") && value == "bernstein_lumped"));
    }

    fn fem_order_plan(
        before: Option<u8>,
        after: Option<u8>,
        bindings: &[ScriptEntityBinding],
    ) -> diff::SceneDiffPlan {
        let mut base = crate::router_v2::tests::sample_scene_document();
        base.study.requested_backend = "fem".into();
        base.study.requested_device = "cpu".into();
        base.study.requested_precision = "double".into();
        base.study.fem_magnetization_order = before;
        let mut target = base.clone();
        target.study.fem_magnetization_order = after;
        diff::diff_scenes_to_patch_ops(&base, &target, bindings, ConstEditStrategy::Protect, false)
    }

    #[test]
    fn fem_order_patch_preserves_geometry_and_rebinds_after_commit() {
        let schema = &cached_enriched_dsl_schema().unwrap().schema;
        for keyword in ["", "order="] {
            let script = |order: u8| {
                format!(
                    "import fullmag as fm\nstudy = fm.study('Ni')\nstudy.engine('fem')\n\
                     study.fem_magnetization_order({keyword}{order})  # field\n\
                     body = study.geometry(fm.Box(1e-8, 1e-8, 1e-8), name='body')\n\
                     body.mesh(order=1)\n"
                )
            };
            let trace = [serde_json::from_value::<fullmag_script_cst::RuntimeCallSite>(json!({
                "scope": "base", "field_path": "fem_magnetization_order",
                "f_lineno": 4, "callee_name": "fem_magnetization_order", "evaluated_value": 1
            })).unwrap()];
            let mut current = script(1);
            let mut bindings = join_provenance_for_file(&current, None, schema, &trace);
            for (before, after) in [(1, 2), (2, 1)] {
                let plan = fem_order_plan(Some(before), Some(after), &bindings);
                assert!(plan.unmapped_diffs.is_empty(), "{:?}", plan.unmapped_diffs);
                assert!(matches!(plan.ops.as_slice(), [ScenePatchOp::UpdateValue { .. }]));
                let result = compute_surgical_patch_with_schema(
                    &current, &plan.ops, &bindings, PatchMode::Preview, &[], &NoopFragmentProvider, schema,
                );
                assert!(result.rebase_safe, "{result:?}");
                assert_eq!(result.edits.len(), 1);
                current = result.patched_source.unwrap();
                assert_eq!(current, script(after));
                // The commit path refreshes static bindings without re-executing the script.
                bindings = analyze_script_with_path(&current, None, None, schema, None).bindings;
            }
        }
    }

    #[test]
    fn fem_order_patch_only_inserts_when_the_setting_is_absent() {
        let schema = &cached_enriched_dsl_schema().unwrap().schema;
        let source = "import fullmag as fm\njob = fm.study('Ni')\njob.engine('fem')\n\
                      body = job.geometry(fm.Box(1e-8, 1e-8, 1e-8), name='body')\n\
                      body.mesh(order=1)\njob.build_domain_mesh()\njob.stages.add_relax()\n";
        let bindings = analyze_script_with_path(source, None, None, schema, None).bindings;
        let plan = fem_order_plan(None, Some(2), &bindings);
        assert!(plan.unmapped_diffs.is_empty(), "{:?}", plan.unmapped_diffs);
        assert!(matches!(plan.ops.as_slice(), [ScenePatchOp::InsertEntity { .. }]));
        let workspace = unique_temp_dir("fullmag-fem-order-insert");
        let provider = diff::SubprocessDomainFragmentProvider::new(
            crate::script::repo_root(), workspace.clone(),
        );
        let result = compute_surgical_patch_with_schema(
            source, &plan.ops, &bindings, PatchMode::Preview, &[], &provider, schema,
        );
        let _ = fs::remove_dir_all(&workspace);
        assert!(result.rebase_safe, "{result:?}");
        assert_eq!(
            result.patched_source.unwrap(),
            source.replace(
                "job.build_domain_mesh()",
                "job.fem_magnetization_order(2)\njob.build_domain_mesh()"
            )
        );
        let missing = fem_order_plan(Some(1), Some(2), &bindings);
        assert!(missing.ops.is_empty() && !missing.unmapped_diffs.is_empty());
    }

    #[test]
    fn fem_order_patch_does_not_override_expressions_or_clear_explicit_intent() {
        let schema = &cached_enriched_dsl_schema().unwrap().schema;
        let source = "import fullmag as fm\nstudy = fm.study('Ni')\n\
                      study.fem_magnetization_order(select_order())\n";
        let mut bindings = analyze_script_with_path(source, None, None, schema, None).bindings;
        let plan = fem_order_plan(Some(1), Some(2), &bindings);
        assert!(plan.unmapped_diffs.is_empty());
        let result = compute_surgical_patch_with_schema(
            source, &plan.ops, &bindings, PatchMode::Preview, &[], &NoopFragmentProvider, schema,
        );
        assert!(result.edits.is_empty() && !result.unpatchable.is_empty());
        for (before, after) in [(Some(2), None), (None, Some(2))] {
            let rejected = fem_order_plan(before, after, &bindings);
            assert!(rejected.ops.is_empty());
            assert_eq!(rejected.unmapped_diffs[0].field_path, "study.fem_magnetization_order");
        }
        let old = bindings.iter_mut().find(|b| b.field_path == "fem_magnetization_order").unwrap();
        old.value_span.end = old.span.end;
        let stale = fem_order_plan(Some(1), Some(2), &bindings);
        assert!(stale.ops.is_empty() && !stale.unmapped_diffs.is_empty());
    }

    #[test]
    fn diff_scenes_matches_study_backend_device_and_canonical_anisotropy_attrs() {
        let base = crate::router_v2::tests::sample_scene_document();
        let mut target = base.clone();
        target.study.requested_backend = if base.study.requested_backend == "fem" {
            "fdm".to_string()
        } else {
            "fem".to_string()
        };
        target.study.requested_device = if base.study.requested_device == "gpu" {
            "cpu".to_string()
        } else {
            "gpu".to_string()
        };
        let target_obj_id = target.objects[0].id.clone();
        let target_mat_id = target.objects[0].material_ref.clone();
        if let Some(mat) = target.materials.iter_mut().find(|m| m.id == target_mat_id) {
            mat.properties.ku1 = Some(5e5);
        }

        let bindings = vec![
            fullmag_script_cst::ScriptEntityBinding {
                scope: "base".into(),
                entity_id: None,
                field_path: "study.backend".into(),
                span: fullmag_script_cst::ByteRange::new(0, 10),
                value_span: fullmag_script_cst::ByteRange::new(5, 9),
                editability: fullmag_script_cst::EditabilityClass::Literal,
                evaluated_value: Some(json!(base.study.requested_backend)),
                runtime_trace_index: None,
            },
            fullmag_script_cst::ScriptEntityBinding {
                scope: "base".into(),
                entity_id: None,
                field_path: "study.device".into(),
                span: fullmag_script_cst::ByteRange::new(11, 21),
                value_span: fullmag_script_cst::ByteRange::new(16, 20),
                editability: fullmag_script_cst::EditabilityClass::Literal,
                evaluated_value: Some(json!(base.study.requested_device)),
                runtime_trace_index: None,
            },
            fullmag_script_cst::ScriptEntityBinding {
                scope: "base".into(),
                entity_id: Some(target_obj_id.clone()),
                field_path: "material.Ku1".into(),
                span: fullmag_script_cst::ByteRange::new(22, 35),
                value_span: fullmag_script_cst::ByteRange::new(30, 35),
                editability: fullmag_script_cst::EditabilityClass::Literal,
                evaluated_value: Some(json!(0.0)),
                runtime_trace_index: None,
            },
        ];

        let plan = crate::router_v2::handlers::model::diff::diff_scenes_to_patch_ops(
            &base,
            &target,
            &bindings,
            fullmag_script_cst::ConstEditStrategy::Protect,
            false,
        );
        let field_paths: Vec<String> = plan
            .ops
            .iter()
            .filter_map(|op| match op {
                fullmag_script_cst::ScenePatchOp::UpdateValue { field_path, .. } => {
                    Some(field_path.clone())
                }
                _ => None,
            })
            .collect();
        assert!(
            field_paths.contains(&"study.backend".to_string()),
            "expected study.backend in {field_paths:?}"
        );
        assert!(
            field_paths.contains(&"study.device".to_string()),
            "expected study.device in {field_paths:?}"
        );
        assert!(
            field_paths.contains(&"material.Ku1".to_string()),
            "expected material.Ku1 in {field_paths:?}"
        );
    }
}
