//! Full-router TDD integration tests for Fullmag MCP Observer v1 ingress (P08).
//!
//! Exercises the real Axum router stack (`build_full_api_router_with_mcp`),
//! dedicated `/v2/mcp` auth separation, outer Host/Origin/attestation guard
//! outside `Local` CORS, exact-route enforcement, mid-read revocation
//! (Mandatory Trial #4), foreign cursor rejection, handoff/diagnostic-only
//! fail-closed behavior, concurrency limits, and all 8 observer tools.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::http::{header, Method, Request, StatusCode};
use fullmag_application::agent_control::{
    DecimalU64, GrantId, ObserverPermission, PrincipalId, SessionPin, OBSERVER_AUDIENCE,
};
use fullmag_mcp::{
    WireProfile, JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE, MAX_REQUEST_BODY_BYTES,
    MAX_RESPONSE_WIRE_BYTES, MCP_PROTOCOL_VERSION_2026_07_28,
};
use fullmag_quantities::StepDataKind;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{Barrier, Notify};
use tower::ServiceExt;

use crate::agent_control::audit::AuditRing;
use crate::agent_control::auth::{
    ApprovedBinding, GrantStore, GATEWAY_ATTESTATION_HEADER, INSTANCE_PIN_HEADER,
};
use crate::agent_control::ingress::{McpIngress, McpIngressRuntime};
use crate::build_full_api_router_with_mcp;
use crate::router_v2::middleware::version;
use crate::schemas::scalars::ScalarObservationSource;
use crate::types::{
    AcceptedLiveScalarIdentity, AppState, CurrentScalarSeries, CurrentScalarSourceState,
    EngineLogEntry, RunManifest, RuntimeLifecycleState, ScalarRow, SessionStateResponse,
    StageExecutionRecord, StageExecutionState, StageLifecycleState,
};

const TEST_PUBLIC_PORT: u16 = 3271;
const TEST_REST_TOKEN: &str = "rest-secret-token-for-p08-ingress-tests";
const TEST_GATEWAY_TOKEN: &str =
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn sha256_bytes(input: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(input.as_bytes()));
    out
}

fn all_observer_permissions() -> BTreeSet<ObserverPermission> {
    ObserverPermission::ALL.into_iter().collect()
}

fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": MCP_PROTOCOL_VERSION_2026_07_28,
        "io.modelcontextprotocol/clientInfo": {
            "name": "p08-ingress-test-client",
            "version": "1.0.0"
        },
        "io.modelcontextprotocol/clientCapabilities": {}
    })
}

#[inline(never)]
fn clone_snapshot_box(snapshot: &SessionStateResponse) -> Box<SessionStateResponse> {
    Box::new(snapshot.clone())
}

#[inline(never)]
fn store_snapshot_box(slot: &mut Option<SessionStateResponse>, snapshot: Box<SessionStateResponse>) {
    *slot = Some(*snapshot);
}

#[inline(never)]
fn populate_rich_scene(snap: &mut SessionStateResponse) {
    let mut scene = crate::router_v2::tests::sample_scene_document();
    scene.revision = 7;
    scene.study.requested_backend = "fdm".to_string();
    scene.study.requested_device = "gpu".to_string();
    scene.study.requested_precision = "double".to_string();
    scene.study.requested_mode = "strict".to_string();

    // Ensure at least 3 distinct objects so fm_get_model(limit=1) paginates cleanly.
    let template_obj = scene.objects[0].clone();
    scene.objects.clear();
    for (idx, oid) in ["obj-alpha", "obj-beta", "obj-gamma"].into_iter().enumerate() {
        let mut obj = template_obj.clone();
        obj.id = oid.to_string();
        obj.name = format!("PRIVATE_NAME_{idx}");
        scene.objects.push(obj);
    }
    snap.scene_document = Some(scene);
}

async fn make_rich_live_snapshot(session_id: &str) -> Box<SessionStateResponse> {
    let template = crate::router_v2::tests::test_app_state_with_live_session().await;
    let mut snap = {
        let guard = template.bound_session.current_live_state.read().await;
        clone_snapshot_box(guard.as_ref().expect("template live snapshot"))
    };
    snap.session.session_id = session_id.to_string();
    snap.session.problem_name = "PRIVATE_P08_PROBLEM".to_string();
    snap.session.started_at_unix_ms = 1_700_000_200_000;
    snap.session.finished_at_unix_ms = 0;
    snap.session.status = "running".to_string();
    snap.session.requested_backend = "fdm".to_string();
    snap.session.authored_requested_device = "gpu".to_string();
    snap.session.requested_device = "gpu".to_string();
    snap.session.requested_precision = "double".to_string();
    snap.session.requested_mode = "strict".to_string();
    snap.session.resolved_backend = Some("fdm".to_string());
    snap.session.resolved_device = Some("gpu".to_string());
    snap.session.resolved_precision = Some("double".to_string());
    snap.session.resolved_mode = Some("strict".to_string());
    populate_rich_scene(&mut snap);

    let script_src = "print('SECRET_PYTHON_BODY')\n";
    let script_hash = format!("{:x}", Sha256::digest(script_src.as_bytes()));
    snap.applied_script = Some(crate::types::AppliedScriptSnapshot {
        source: script_src.to_string(),
        source_sha256: script_hash,
        disk_sha256_at_apply: None,
        scene_revision: 7,
        bindings: Vec::new(),
        runtime_trace: Vec::new(),
        unpatched_scene_drift: false,
        dependency_fingerprints: Default::default(),
        generated_canonical: false,
        generated_scene_sha256: None,
    });
    snap.script_revision = 3;

    snap.run = Some(RunManifest {
        run_id: "run-p08-1".to_string(),
        session_id: session_id.to_string(),
        status: "running".to_string(),
        total_steps: 25,
        final_time: Some(1.25e-11),
        final_e_ex: Some(-1.0e-18),
        final_e_demag: Some(2.0e-18),
        final_e_ext: Some(0.0),
        final_e_ani: Some(0.0),
        final_e_dmi: Some(0.0),
        final_e_rotated_dmi: Some(0.0),
        final_e_total: Some(1.0e-18),
        artifact_dir: "/secret/host/artifacts".to_string(),
    });

    let relax_stage: StageExecutionRecord = serde_json::from_value(json!({
        "stage_id": "relax-1",
        "kind": "relax",
        "status": "running",
        "completed_step": 25,
        "applied_time_seconds": 1.25e-11,
        "metric": "max_torque_apm",
        "metric_name": "max_torque_apm",
        "metric_value": 5.0e-4,
        "threshold": 1.0e-4
    }))
    .expect("valid stage record");

    snap.stage_execution = Some(StageExecutionState {
        total_stages: 1,
        completed_stage_indexes: Vec::new(),
        stages: vec![relax_stage],
        stage_statuses: vec![StageLifecycleState::Running],
        active_stage_index: Some(0),
        active_stage_kind: Some("relax".to_string()),
        runtime_state: RuntimeLifecycleState::Running,
    });
    snap.stage_execution_revision = 5;

    snap.clear_scalar_rows_with_cache();
    let row = ScalarRow {
        kind: StepDataKind::PhysicalObservation,
        solver_progress: None,
        observation_frame: None,
        step: 25,
        time: 1.25e-11,
        solver_dt: 1.0e-13,
        error_estimate: None,
        max_error: None,
        dt_suggested: None,
        rejected_attempts: 0,
        pseudo_time_s: None,
        active_runtime_s: None,
        mx: 0.99,
        my: 0.01,
        mz: 0.0,
        e_ex: -1.0e-18,
        e_demag: 2.0e-18,
        e_ext: 0.0,
        e_ani: 0.0,
        e_dmi: 0.0,
        e_rotated_dmi: None,
        e_total: 1.0e-18,
        direct_spin_torque: None,
        max_dm_dt: 1.0e5,
        max_h_eff: 1.0e4,
        max_h_demag: 5.0e3,
        max_torque_Apm: 5.0e-4,
        max_torque_T: 6.0e-10,
        per_object_scalars: HashMap::new(),
        table_expressions: Vec::new(),
        unmeasured_scalars: Default::default(),
    };
    snap.upsert_scalar_row_with_cache(row);

    snap.engine_log = vec![EngineLogEntry {
        timestamp_unix_ms: 1_700_000_201_000,
        level: "warning".to_string(),
        source: Some("solver".to_string()),
        message: "max_steps reached at step=25 SECRET_LOG_TEXT /mnt/c/secret".to_string(),
        phase_id: Some("relax".to_string()),
        command_id: None,
    }];
    snap.state_version = 19;
    snap
}

struct TestRig {
    state: Arc<AppState>,
    runtime: Arc<McpIngressRuntime>,
    grant_id: GrantId,
    bearer_token: String,
    session_id: String,
}

async fn setup_rig_with_permissions(
    session_id: &str,
    permissions: BTreeSet<ObserverPermission>,
    runtime_diagnostic_only: bool,
) -> TestRig {
    let mut state = crate::router_v2::tests::test_app_state();
    Arc::get_mut(&mut state)
        .expect("fresh test AppState must be uniquely owned")
        .server_config
        .auth_required = true;
    let mut snapshot = make_rich_live_snapshot(session_id).await;

    let ctx = state.new_live_session_context(64, 1_700_000_200_000);
    let epoch_counter = state
        .allocate_live_session_epoch_at_least(1)
        .expect("allocate live session epoch");
    ctx.current_live_session_epoch
        .store(epoch_counter, Ordering::Release);
    let request_scope_epoch = format!("{}:{epoch_counter}", state.request_scope_instance_id);
    let attempt = AcceptedLiveScalarIdentity {
        run_id: "run-p08-1".to_string(),
        task_id: "task-p08".to_string(),
        step_id: "relax-1".to_string(),
        case_id: "case-0".to_string(),
        attempt_id: "attempt-p08-1".to_string(),
        ownership_epoch: 2,
    };
    let scalar_rev = snapshot.scalar_revision;
    snapshot.latest_scalar_source = Some(CurrentScalarSourceState {
        public_source: Some(ScalarObservationSource {
            session_id: session_id.to_string(),
            run_id: "run-p08-1".to_string(),
            request_scope_epoch,
            source_step: 25,
            scalar_revision: scalar_rev,
        }),
        active_live_identity: Some(attempt.clone()),
        accepted_live_identity: Some(attempt.clone()),
        series: Some(CurrentScalarSeries {
            identity: attempt,
            row_revisions: vec![scalar_rev],
        }),
    });

    let canonical_scope = {
        let mut guard = ctx.current_live_state.write().await;
        let scope = crate::router_v2::session_scope_for_live_snapshot(
            &state.request_scope_instance_id,
            epoch_counter,
            &snapshot,
        );
        store_snapshot_box(&mut guard, snapshot);
        scope
    };
    state.register_or_rekey_live_session(None, session_id.to_string(), ctx, true);

    let parsed_scope =
        crate::router_v2::middleware::session_scope::parse_expected_session_scope(&canonical_scope)
            .expect("canonical scope must parse");
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes(TEST_GATEWAY_TOKEN),
    ));
    let audit = Arc::new(AuditRing::new());
    let runtime = McpIngressRuntime::new(
        state.clone(),
        grants.clone(),
        audit,
        TEST_PUBLIC_PORT,
        runtime_diagnostic_only,
    );

    let issued = grants
        .issue(ApprovedBinding {
            principal_id: PrincipalId::parse("operator-p08").expect("principal"),
            audience: OBSERVER_AUDIENCE.to_string(),
            session_pin: SessionPin {
                api_instance_id: version::instance_id().to_string(),
                session_id: parsed_scope.session_id,
                session_epoch: parsed_scope.session_epoch,
                request_scope_epoch: parsed_scope.request_scope_epoch,
            },
            permissions,
            ttl: Duration::from_secs(900),
        })
        .expect("issue grant");

    let bearer_token = issued
        .bearer_token
        .expose_str()
        .expect("utf8 token")
        .to_string();

    TestRig {
        state,
        runtime,
        grant_id: issued.metadata.grant_id,
        bearer_token,
        session_id: session_id.to_string(),
    }
}

fn issue_second_grant(rig: &TestRig, principal: &str, permissions: BTreeSet<ObserverPermission>) -> (GrantId, String) {
    let existing = rig
        .runtime
        .grants
        .list(std::time::Instant::now())
        .into_iter()
        .find(|m| m.grant_id == rig.grant_id)
        .expect("primary grant metadata");
    let issued = rig
        .runtime
        .grants
        .issue(ApprovedBinding {
            principal_id: PrincipalId::parse(principal).expect("principal"),
            audience: OBSERVER_AUDIENCE.to_string(),
            session_pin: SessionPin {
                api_instance_id: existing.api_instance_id,
                session_id: existing.session_id,
                session_epoch: existing.session_epoch,
                request_scope_epoch: existing.request_scope_epoch,
            },
            permissions,
            ttl: Duration::from_secs(900),
        })
        .expect("issue second grant");
    let token = issued
        .bearer_token
        .expose_str()
        .expect("utf8 token")
        .to_string();
    (issued.metadata.grant_id, token)
}

fn mcp_post_request(
    uri: &str,
    bearer_token: Option<&str>,
    mcp_method: &str,
    mcp_name: Option<&str>,
    body: &Value,
) -> Request<Body> {
    let raw = serde_json::to_vec(body).expect("serialize jsonrpc");
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header(header::HOST, "backend:8081")
        .header("x-forwarded-host", format!("127.0.0.1:{TEST_PUBLIC_PORT}"))
        .header(GATEWAY_ATTESTATION_HEADER, TEST_GATEWAY_TOKEN)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28)
        .header("Mcp-Method", mcp_method);
    if let Some(name) = mcp_name {
        builder = builder.header("Mcp-Name", name);
    }
    if let Some(tok) = bearer_token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {tok}"));
    }
    builder.body(Body::from(raw)).expect("build mcp request")
}

fn call_tool_body(id: &str, tool_name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": arguments,
            "_meta": modern_meta()
        }
    })
}

fn list_tools_body(id: &str, cursor: Option<&str>) -> Value {
    let mut params = serde_json::Map::new();
    params.insert("_meta".into(), modern_meta());
    if let Some(c) = cursor {
        params.insert("cursor".into(), json!(c));
    }
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/list",
        "params": Value::Object(params)
    })
}

async fn collect_response(resp: axum::response::Response) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024)
        .await
        .expect("collect response body")
        .to_vec();
    (status, headers, bytes)
}

#[tokio::test]
async fn mcp_route_is_exact() {
    let static_dir = tempfile::tempdir().expect("temp static dir");
    std::fs::write(
        static_dir.path().join("index.html"),
        "<!doctype html><html><body>STATIC_CONTROL_ROOM_HTML</body></html>",
    )
    .expect("write index.html");

    // 1. Profile OFF: /v2/mcp MUST return JSON 404 (NEVER static HTML or CORS *).
    let off_state = crate::router_v2::tests::test_app_state();
    let off_router = build_full_api_router_with_mcp(
        off_state,
        Some(Arc::<str>::from(TEST_REST_TOKEN)),
        Some(static_dir.path()),
        false,
        McpIngress::Off,
    );
    for method in [Method::POST, Method::GET, Method::OPTIONS] {
        let req = Request::builder()
            .method(method.clone())
            .uri("/v2/mcp")
            .header(header::HOST, "backend:8081")
            .header(header::ORIGIN, "http://evil.example:3271")
            .body(Body::empty())
            .expect("build off req");
        let (status, headers, bytes) = collect_response(
            off_router.clone().oneshot(req).await.expect("infallible"),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "OFF {method} /v2/mcp must be 404");
        let body_text = String::from_utf8_lossy(&bytes);
        assert!(
            !body_text.contains("STATIC_CONTROL_ROOM_HTML"),
            "OFF /v2/mcp must never return static HTML"
        );
        let parsed: Value = serde_json::from_slice(&bytes).expect("OFF /v2/mcp must return JSON");
        assert!(parsed.is_object());
        assert!(
            headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none(),
            "OFF /v2/mcp must not emit Access-Control-Allow-Origin"
        );
    }

    // 2. Profile observer.v1: exact POST /v2/mcp succeeds; path variants/subpaths/query/WS/bad headers fail closed.
    let rig = setup_rig_with_permissions("sess-exact", all_observer_permissions(), false).await;
    let router = build_full_api_router_with_mcp(
        rig.state.clone(),
        Some(Arc::<str>::from(TEST_REST_TOKEN)),
        Some(static_dir.path()),
        false,
        McpIngress::ObserverV1(rig.runtime.clone()),
    );

    // Exact POST /v2/mcp succeeds with no-store and zero CORS wildcard.
    let ok_req = mcp_post_request(
        "/v2/mcp",
        Some(&rig.bearer_token),
        "tools/call",
        Some("fm_get_session"),
        &call_tool_body("exact-1", "fm_get_session", json!({})),
    );
    let (status, headers, bytes) = collect_response(
        router.clone().oneshot(ok_req).await.expect("infallible"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "exact /v2/mcp failed: {}",
        String::from_utf8_lossy(&bytes)
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert!(headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none());
    assert!(headers.get("x-request-id").is_some());
    assert!(headers.get("x-api-contract-version").is_some());
    assert!(headers.get(INSTANCE_PIN_HEADER).is_some());

    // Exact query-less path: /v2/mcp?foo=bar rejected (404), subpaths /v2/mcp/ and /v2/mcp/extra
    // NEVER invoke MCP (401 with MCP token; JSON 404 — NEVER HTML — even with REST token!).
    let query_req = mcp_post_request(
        "/v2/mcp?foo=bar",
        Some(&rig.bearer_token),
        "tools/list",
        None,
        &list_tools_body("exact-q", None),
    );
    let (status, _, _) = collect_response(
        router.clone().oneshot(query_req).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "/v2/mcp?foo=bar must fail closed");

    for variant in ["/v2/mcp/", "/v2/mcp/extra", "/v2/mcp2", "/mcp"] {
        let with_mcp_tok = mcp_post_request(
            variant,
            Some(&rig.bearer_token),
            "tools/list",
            None,
            &list_tools_body("exact-var", None),
        );
        let (status, _, bytes) = collect_response(
            router.clone().oneshot(with_mcp_tok).await.expect("infallible"),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "variant {variant} with MCP token must hit REST auth 401, got {}: {}",
            status,
            String::from_utf8_lossy(&bytes)
        );
    }

    for subpath in ["/v2/mcp/", "/v2/mcp/extra"] {
        let with_rest_tok = Request::builder()
            .method(Method::GET)
            .uri(subpath)
            .header(header::HOST, "backend:8081")
            .header(header::AUTHORIZATION, format!("Bearer {TEST_REST_TOKEN}"))
            .body(Body::empty())
            .expect("build subpath req");
        let (status, _, bytes) = collect_response(
            router.clone().oneshot(with_rest_tok).await.expect("infallible"),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{subpath} must be 404");
        assert!(
            !String::from_utf8_lossy(&bytes).contains("STATIC_CONTROL_ROOM_HTML"),
            "{subpath} must never fall through to static HTML"
        );
    }

    // Authenticated GET /v2/mcp -> 405 Method Not Allowed with Allow: POST;
    // Unauthenticated GET /v2/mcp -> 401 Unauthorized.
    let auth_get = Request::builder()
        .method(Method::GET)
        .uri("/v2/mcp")
        .header(header::HOST, "backend:8081")
        .header("x-forwarded-host", format!("127.0.0.1:{TEST_PUBLIC_PORT}"))
        .header(GATEWAY_ATTESTATION_HEADER, TEST_GATEWAY_TOKEN)
        .header(header::AUTHORIZATION, format!("Bearer {}", rig.bearer_token))
        .body(Body::empty())
        .expect("build auth GET");
    let (status, headers, _) = collect_response(
        router.clone().oneshot(auth_get).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        headers.get(header::ALLOW).and_then(|v| v.to_str().ok()),
        Some("POST")
    );

    let unauth_get = Request::builder()
        .method(Method::GET)
        .uri("/v2/mcp")
        .header(header::HOST, "backend:8081")
        .header("x-forwarded-host", format!("127.0.0.1:{TEST_PUBLIC_PORT}"))
        .header(GATEWAY_ATTESTATION_HEADER, TEST_GATEWAY_TOKEN)
        .body(Body::empty())
        .expect("build unauth GET");
    let (status, _, _) = collect_response(
        router.clone().oneshot(unauth_get).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // OPTIONS with foreign Origin -> 403 without CORS *; OPTIONS with valid Origin -> 405 without CORS *.
    let foreign_opt = Request::builder()
        .method(Method::OPTIONS)
        .uri("/v2/mcp")
        .header(header::HOST, "backend:8081")
        .header("x-forwarded-host", format!("127.0.0.1:{TEST_PUBLIC_PORT}"))
        .header(GATEWAY_ATTESTATION_HEADER, TEST_GATEWAY_TOKEN)
        .header(header::ORIGIN, "http://evil.example:3271")
        .body(Body::empty())
        .expect("build foreign OPTIONS");
    let (status, headers, _) = collect_response(
        router.clone().oneshot(foreign_opt).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none());

    let valid_opt = Request::builder()
        .method(Method::OPTIONS)
        .uri("/v2/mcp")
        .header(header::HOST, "backend:8081")
        .header("x-forwarded-host", format!("127.0.0.1:{TEST_PUBLIC_PORT}"))
        .header(GATEWAY_ATTESTATION_HEADER, TEST_GATEWAY_TOKEN)
        .header(header::ORIGIN, format!("http://127.0.0.1:{TEST_PUBLIC_PORT}"))
        .body(Body::empty())
        .expect("build valid OPTIONS");
    let (status, headers, _) = collect_response(
        router.clone().oneshot(valid_opt).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none());

    // Foreign Origin, null Origin, duplicate Origin, bad/dup Host, missing/bad attestation, WS upgrade -> 403 without CORS *.
    let bad_origin = {
        let mut req = mcp_post_request(
            "/v2/mcp",
            Some(&rig.bearer_token),
            "tools/list",
            None,
            &list_tools_body("bad-org", None),
        );
        req.headers_mut()
            .insert(header::ORIGIN, "http://evil.example:3271".parse().unwrap());
        req
    };
    let (status, headers, _) = collect_response(
        router.clone().oneshot(bad_origin).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none());

    let null_origin = {
        let mut req = mcp_post_request(
            "/v2/mcp",
            Some(&rig.bearer_token),
            "tools/list",
            None,
            &list_tools_body("null-org", None),
        );
        req.headers_mut()
            .insert(header::ORIGIN, "null".parse().unwrap());
        req
    };
    let (status, _, _) = collect_response(
        router.clone().oneshot(null_origin).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let dup_host = {
        let mut req = mcp_post_request(
            "/v2/mcp",
            Some(&rig.bearer_token),
            "tools/list",
            None,
            &list_tools_body("dup-host", None),
        );
        req.headers_mut()
            .append(header::HOST, "localhost:8081".parse().unwrap());
        req
    };
    let (status, _, _) = collect_response(
        router.clone().oneshot(dup_host).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let bad_attest = {
        let mut req = mcp_post_request(
            "/v2/mcp",
            Some(&rig.bearer_token),
            "tools/list",
            None,
            &list_tools_body("bad-att", None),
        );
        req.headers_mut()
            .insert(GATEWAY_ATTESTATION_HEADER, "wrong-token".parse().unwrap());
        req
    };
    let (status, _, _) = collect_response(
        router.clone().oneshot(bad_attest).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let ws_upgrade = Request::builder()
        .method(Method::GET)
        .uri("/v2/mcp")
        .header(header::HOST, "backend:8081")
        .header("x-forwarded-host", format!("127.0.0.1:{TEST_PUBLIC_PORT}"))
        .header(GATEWAY_ATTESTATION_HEADER, TEST_GATEWAY_TOKEN)
        .header(header::AUTHORIZATION, format!("Bearer {}", rig.bearer_token))
        .header(header::UPGRADE, "websocket")
        .header(header::CONNECTION, "Upgrade")
        .body(Body::empty())
        .expect("build ws upgrade");
    let (status, _, _) = collect_response(
        router.clone().oneshot(ws_upgrade).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Valid same-origin localhost:<port> request succeeds without emitting CORS *.
    let valid_same_origin = {
        let mut req = mcp_post_request(
            "/v2/mcp",
            Some(&rig.bearer_token),
            "tools/list",
            None,
            &list_tools_body("same-org", None),
        );
        req.headers_mut().insert(
            "x-forwarded-host",
            format!("localhost:{TEST_PUBLIC_PORT}").parse().unwrap(),
        );
        req.headers_mut().insert(
            header::ORIGIN,
            format!("http://localhost:{TEST_PUBLIC_PORT}").parse().unwrap(),
        );
        req
    };
    let (status, headers, bytes) = collect_response(
        router
            .clone()
            .oneshot(valid_same_origin)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "valid same-origin failed: {}",
        String::from_utf8_lossy(&bytes)
    );
    assert!(headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none());

    // Oversized request (> 32 KiB) returns HTTP 413 Payload Too Large.
    let mut huge_body = serde_json::to_vec(&list_tools_body("huge-1", None)).expect("serialize");
    huge_body.resize(MAX_REQUEST_BODY_BYTES + 1, b' ');
    let oversized = Request::builder()
        .method(Method::POST)
        .uri("/v2/mcp")
        .header(header::HOST, "backend:8081")
        .header("x-forwarded-host", format!("127.0.0.1:{TEST_PUBLIC_PORT}"))
        .header(GATEWAY_ATTESTATION_HEADER, TEST_GATEWAY_TOKEN)
        .header(header::AUTHORIZATION, format!("Bearer {}", rig.bearer_token))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28)
        .header("Mcp-Method", "tools/list")
        .body(Body::from(huge_body))
        .expect("build huge req");
    let (status, _, _) = collect_response(
        router.oneshot(oversized).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn ordinary_api_stays_protected() {
    let rig = setup_rig_with_permissions("sess-prot", all_observer_permissions(), false).await;
    let router = build_full_api_router_with_mcp(
        rig.state.clone(),
        Some(Arc::<str>::from(TEST_REST_TOKEN)),
        None,
        false,
        McpIngress::ObserverV1(rig.runtime.clone()),
    );

    // 1. Unauthenticated /v2/sessions -> 401.
    let unauth_rest = Request::builder()
        .method(Method::GET)
        .uri("/v2/sessions")
        .body(Body::empty())
        .expect("req");
    let (status, _, _) = collect_response(
        router.clone().oneshot(unauth_rest).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 2. MCP Bearer token sent to ordinary REST /v2/sessions -> 401!
    let mcp_on_rest = Request::builder()
        .method(Method::GET)
        .uri("/v2/sessions")
        .header(header::AUTHORIZATION, format!("Bearer {}", rig.bearer_token))
        .body(Body::empty())
        .expect("req");
    let (status, _, _) = collect_response(
        router.clone().oneshot(mcp_on_rest).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 3. Valid REST token works on /v2/sessions -> 200 OK.
    let valid_rest = Request::builder()
        .method(Method::GET)
        .uri("/v2/sessions")
        .header(header::AUTHORIZATION, format!("Bearer {TEST_REST_TOKEN}"))
        .body(Body::empty())
        .expect("req");
    let (status, _, _) = collect_response(
        router.clone().oneshot(valid_rest).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 4. Public context remains readable without token and reports auth_required: true.
    let pub_ctx = Request::builder()
        .method(Method::GET)
        .uri("/v2/platform/public-context")
        .body(Body::empty())
        .expect("req");
    let (status, _, bytes) = collect_response(
        router.clone().oneshot(pub_ctx).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let pub_json: Value = serde_json::from_slice(&bytes).expect("public-context json");
    assert_eq!(pub_json["auth_required"], json!(true));

    // 5. REST token sent to /v2/mcp -> 401 Unauthorized!
    let rest_on_mcp = mcp_post_request(
        "/v2/mcp",
        Some(TEST_REST_TOKEN),
        "tools/list",
        None,
        &list_tools_body("swap-1", None),
    );
    let (status, _, _) = collect_response(
        router.clone().oneshot(rest_on_mcp).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 6. Duplicate Authorization headers on /v2/mcp -> 401 Unauthorized!
    let dup_auth = {
        let mut req = mcp_post_request(
            "/v2/mcp",
            Some(&rig.bearer_token),
            "tools/list",
            None,
            &list_tools_body("dup-auth", None),
        );
        req.headers_mut().append(
            header::AUTHORIZATION,
            format!("Bearer {}", rig.bearer_token).parse().unwrap(),
        );
        req
    };
    let (status, _, _) = collect_response(
        router.clone().oneshot(dup_auth).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 7. Narrow grant (session.read only) calling fm_get_model -> HTTP 403 Forbidden!
    let (_narrow_id, narrow_token) = issue_second_grant(
        &rig,
        "operator-narrow",
        BTreeSet::from([ObserverPermission::SessionRead]),
    );
    // First obtain a real LiveRef using narrow grant's fm_get_session.
    let sess_req = mcp_post_request(
        "/v2/mcp",
        Some(&narrow_token),
        "tools/call",
        Some("fm_get_session"),
        &call_tool_body("narrow-sess", "fm_get_session", json!({})),
    );
    let (status, _, bytes) = collect_response(
        router.clone().oneshot(sess_req).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let sess_rpc: Value = serde_json::from_slice(&bytes).expect("session jsonrpc");
    let live_ref = sess_rpc["result"]["structuredContent"]["ref"].clone();
    assert!(live_ref.is_object(), "expected LiveRef: {sess_rpc}");

    let forbidden_model = mcp_post_request(
        "/v2/mcp",
        Some(&narrow_token),
        "tools/call",
        Some("fm_get_model"),
        &call_tool_body("narrow-model", "fm_get_model", json!({ "expected": live_ref })),
    );
    let (status, _, _) = collect_response(
        router
            .clone()
            .oneshot(forbidden_model)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 8. Wrong x-fullmag-api-instance -> 409 Conflict!
    let wrong_inst = {
        let mut req = mcp_post_request(
            "/v2/mcp",
            Some(&rig.bearer_token),
            "tools/list",
            None,
            &list_tools_body("wrong-inst", None),
        );
        req.headers_mut()
            .insert(INSTANCE_PIN_HEADER, "00000000-0000-0000-0000-000000000001".parse().unwrap());
        req
    };
    let (status, _, _) = collect_response(
        router.clone().oneshot(wrong_inst).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 9. All 8 tools end-to-end through the full Axum router!
    let all_tool_calls: [(&str, Value); 8] = [
        ("fm_get_session", json!({})),
        ("fm_get_model", json!({ "expected": live_ref })),
        ("fm_get_script", json!({ "expected": live_ref })),
        ("fm_get_execution", json!({ "expected": live_ref })),
        ("fm_get_solver_status", json!({ "expected": live_ref, "stage_id": "relax-1" })),
        ("fm_get_performance", json!({ "expected": live_ref })),
        ("fm_get_diagnostics", json!({ "expected": live_ref })),
        ("fm_get_results", json!({ "expected": live_ref })),
    ];
    for (idx, (tool, args)) in all_tool_calls.into_iter().enumerate() {
        let req = mcp_post_request(
            "/v2/mcp",
            Some(&rig.bearer_token),
            "tools/call",
            Some(tool),
            &call_tool_body(&format!("all8-{idx}"), tool, args),
        );
        let (status, headers, bytes) = collect_response(
            router.clone().oneshot(req).await.expect("infallible"),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "tool {tool} failed: {}",
            String::from_utf8_lossy(&bytes)
        );
        assert!(bytes.len() <= MAX_RESPONSE_WIRE_BYTES);
        assert_eq!(
            headers
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        let raw_text = String::from_utf8_lossy(&bytes);
        assert!(!raw_text.contains("PRIVATE_P08_PROBLEM"));
        assert!(!raw_text.contains("SECRET_PYTHON_BODY"));
        assert!(!raw_text.contains("SECRET_LOG_TEXT"));
        assert!(!raw_text.contains("/secret/host/artifacts"));

        let rpc: Value = serde_json::from_slice(&bytes).expect("valid jsonrpc");
        let structured = &rpc["result"]["structuredContent"];
        let text_copy = rpc["result"]["content"][0]["text"]
            .as_str()
            .expect("content[0].text string");
        let parsed_text: Value = serde_json::from_str(text_copy).expect("text JSON parity");
        assert_eq!(structured, &parsed_text, "structured/text parity for {tool}");
        assert_eq!(rpc["result"]["isError"], json!(false), "unexpected isError for {tool}: {rpc}");
    }

    // 10. Concurrency limit (>2 active RPCs per grant -> 429 + Retry-After: 1).
    let entered_1 = Arc::new(Notify::new());
    let release_1 = Arc::new(Notify::new());
    {
        let e = entered_1.clone();
        let r = release_1.clone();
        rig.runtime
            .observer
            .set_before_read_hook(Box::new(move || {
                Box::pin(async move {
                    e.notify_one();
                    r.notified().await;
                })
            }))
            .await;
    }
    let router_c1 = router.clone();
    let tok_c1 = rig.bearer_token.clone();
    let h1 = tokio::spawn(async move {
        let req = mcp_post_request(
            "/v2/mcp",
            Some(&tok_c1),
            "tools/call",
            Some("fm_get_session"),
            &call_tool_body("conc-1", "fm_get_session", json!({})),
        );
        collect_response(router_c1.oneshot(req).await.expect("infallible")).await
    });
    tokio::time::timeout(Duration::from_secs(2), entered_1.notified())
        .await
        .expect("rpc 1 entered");

    let entered_2 = Arc::new(Notify::new());
    let release_2 = Arc::new(Notify::new());
    {
        let e = entered_2.clone();
        let r = release_2.clone();
        rig.runtime
            .observer
            .set_before_read_hook(Box::new(move || {
                Box::pin(async move {
                    e.notify_one();
                    r.notified().await;
                })
            }))
            .await;
    }
    let router_c2 = router.clone();
    let tok_c2 = rig.bearer_token.clone();
    let h2 = tokio::spawn(async move {
        let req = mcp_post_request(
            "/v2/mcp",
            Some(&tok_c2),
            "tools/call",
            Some("fm_get_session"),
            &call_tool_body("conc-2", "fm_get_session", json!({})),
        );
        collect_response(router_c2.oneshot(req).await.expect("infallible")).await
    });
    tokio::time::timeout(Duration::from_secs(2), entered_2.notified())
        .await
        .expect("rpc 2 entered");

    // Third concurrent RPC for the same grant must immediately fail with 429 + Retry-After: 1.
    let req3 = mcp_post_request(
        "/v2/mcp",
        Some(&rig.bearer_token),
        "tools/call",
        Some("fm_get_session"),
        &call_tool_body("conc-3", "fm_get_session", json!({})),
    );
    let (status3, headers3, _) = collect_response(
        router.clone().oneshot(req3).await.expect("infallible"),
    )
    .await;
    assert_eq!(status3, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        headers3
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok()),
        Some("1")
    );

    release_1.notify_one();
    release_2.notify_one();
    let (s1, _, _) = h1.await.expect("join h1");
    let (s2, _, _) = h2.await.expect("join h2");
    assert_eq!(s1, StatusCode::OK);
    assert_eq!(s2, StatusCode::OK);

    // 11. AuditRing recorded events with ZERO raw bearer/REST/gateway secrets.
    let audit_records = rig.runtime.audit.snapshot();
    assert!(!audit_records.is_empty(), "audit ring must record MCP ingress events");
    let audit_json = serde_json::to_string(&audit_records).expect("serialize audit");
    assert!(!audit_json.contains(&rig.bearer_token));
    assert!(!audit_json.contains(TEST_REST_TOKEN));
    assert!(!audit_json.contains(TEST_GATEWAY_TOKEN));
    assert!(!audit_json.contains("PRIVATE_P08_PROBLEM"));
}

#[tokio::test]
async fn revoke_during_read() {
    // Sub-case A: revoke mid-read BEFORE projection finishes (Mandatory Trial #4).
    let rig = setup_rig_with_permissions("sess-revoke-mid", all_observer_permissions(), false).await;
    let router = build_full_api_router_with_mcp(
        rig.state.clone(),
        Some(Arc::<str>::from(TEST_REST_TOKEN)),
        None,
        false,
        McpIngress::ObserverV1(rig.runtime.clone()),
    );

    // Fetch LiveRef and mint a model cursor first so we can verify cursor purge on revoke.
    let sess_req = mcp_post_request(
        "/v2/mcp",
        Some(&rig.bearer_token),
        "tools/call",
        Some("fm_get_session"),
        &call_tool_body("rev-sess", "fm_get_session", json!({})),
    );
    let (status, _, bytes) = collect_response(
        router.clone().oneshot(sess_req).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let sess_rpc: Value = serde_json::from_slice(&bytes).expect("session jsonrpc");
    let live_ref = sess_rpc["result"]["structuredContent"]["ref"].clone();

    let page1_req = mcp_post_request(
        "/v2/mcp",
        Some(&rig.bearer_token),
        "tools/call",
        Some("fm_get_model"),
        &call_tool_body(
            "rev-page1",
            "fm_get_model",
            json!({ "expected": live_ref, "limit": 1 }),
        ),
    );
    let (status, _, bytes) = collect_response(
        router.clone().oneshot(page1_req).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let page1_rpc: Value = serde_json::from_slice(&bytes).expect("page1 jsonrpc");
    assert!(
        page1_rpc["result"]["structuredContent"]["next_cursor"].is_string(),
        "expected model cursor before revoke: {page1_rpc}"
    );
    assert_eq!(rig.runtime.model_cursors.len_for_grant(&rig.grant_id), 1);

    // Arm barrier mid-read: request passes Bearer auth, enters Observer::read, pauses at barrier.
    let barrier = Arc::new(Barrier::new(2));
    let release = Arc::new(Notify::new());
    {
        let b = barrier.clone();
        let r = release.clone();
        rig.runtime
            .observer
            .set_before_read_hook(Box::new(move || {
                Box::pin(async move {
                    b.wait().await;
                    r.notified().await;
                })
            }))
            .await;
    }

    let router_task = router.clone();
    let tok_task = rig.bearer_token.clone();
    let ref_task = live_ref.clone();
    let inflight = tokio::spawn(async move {
        let req = mcp_post_request(
            "/v2/mcp",
            Some(&tok_task),
            "tools/call",
            Some("fm_get_model"),
            &call_tool_body("rev-mid", "fm_get_model", json!({ "expected": ref_task })),
        );
        collect_response(router_task.oneshot(req).await.expect("infallible")).await
    });

    // Wait until in-flight request is paused mid-read, revoke the grant, then resume it.
    tokio::time::timeout(Duration::from_secs(2), barrier.wait())
        .await
        .expect("mid-read barrier reached");
    assert_eq!(
        rig.runtime.grants.revoke(&rig.grant_id),
        Ok(true),
        "revoke mid-read must succeed"
    );
    assert_eq!(
        rig.runtime.model_cursors.len_for_grant(&rig.grant_id),
        0,
        "revocation callback must immediately purge model cursors"
    );
    release.notify_one();

    let (status, headers, bytes) = inflight.await.expect("join inflight");
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "revoked mid-read MUST return HTTP 401, got {}: {}",
        status,
        String::from_utf8_lossy(&bytes)
    );
    assert!(headers.get(header::WWW_AUTHENTICATE).is_some());
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let body_text = String::from_utf8_lossy(&bytes);
    assert!(!body_text.contains("obj-alpha"), "must not leak model data");
    assert!(!body_text.contains(&rig.session_id), "must not leak session id");

    // Sub-case B: revoke AFTER projection finished (right before response emission).
    let rig2 = setup_rig_with_permissions("sess-revoke-post", all_observer_permissions(), false).await;
    let router2 = build_full_api_router_with_mcp(
        rig2.state.clone(),
        Some(Arc::<str>::from(TEST_REST_TOKEN)),
        None,
        false,
        McpIngress::ObserverV1(rig2.runtime.clone()),
    );
    let barrier2 = Arc::new(Barrier::new(2));
    let release2 = Arc::new(Notify::new());
    {
        let b = barrier2.clone();
        let r = release2.clone();
        rig2.runtime
            .observer
            .set_after_read_hook(Box::new(move || {
                Box::pin(async move {
                    b.wait().await;
                    r.notified().await;
                })
            }))
            .await;
    }
    let router2_task = router2.clone();
    let tok2 = rig2.bearer_token.clone();
    let inflight2 = tokio::spawn(async move {
        let req = mcp_post_request(
            "/v2/mcp",
            Some(&tok2),
            "tools/call",
            Some("fm_get_session"),
            &call_tool_body("rev-post", "fm_get_session", json!({})),
        );
        collect_response(router2_task.oneshot(req).await.expect("infallible")).await
    });
    tokio::time::timeout(Duration::from_secs(2), barrier2.wait())
        .await
        .expect("post-read barrier reached");
    assert_eq!(rig2.runtime.grants.revoke(&rig2.grant_id), Ok(true));
    release2.notify_one();

    let (status2, _, bytes2) = inflight2.await.expect("join inflight2");
    assert_eq!(status2, StatusCode::UNAUTHORIZED);
    assert!(!String::from_utf8_lossy(&bytes2).contains(&rig2.session_id));
}

#[tokio::test]
async fn foreign_cursor_fails() {
    let rig = setup_rig_with_permissions("sess-cursors", all_observer_permissions(), false).await;
    let (grant_b_id, token_b) =
        issue_second_grant(&rig, "operator-second", all_observer_permissions());
    let router = build_full_api_router_with_mcp(
        rig.state.clone(),
        Some(Arc::<str>::from(TEST_REST_TOKEN)),
        None,
        false,
        McpIngress::ObserverV1(rig.runtime.clone()),
    );

    // Obtain LiveRef with Grant A.
    let sess_req = mcp_post_request(
        "/v2/mcp",
        Some(&rig.bearer_token),
        "tools/call",
        Some("fm_get_session"),
        &call_tool_body("cur-sess", "fm_get_session", json!({})),
    );
    let (status, _, bytes) = collect_response(
        router.clone().oneshot(sess_req).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let sess_rpc: Value = serde_json::from_slice(&bytes).expect("session jsonrpc");
    let live_ref = sess_rpc["result"]["structuredContent"]["ref"].clone();

    // Grant A requests page 1 of fm_get_model(limit=1) and receives a bound cursor.
    let p1_req = mcp_post_request(
        "/v2/mcp",
        Some(&rig.bearer_token),
        "tools/call",
        Some("fm_get_model"),
        &call_tool_body(
            "cur-p1",
            "fm_get_model",
            json!({ "expected": live_ref, "limit": 1 }),
        ),
    );
    let (status, _, bytes) = collect_response(
        router.clone().oneshot(p1_req).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let p1_rpc: Value = serde_json::from_slice(&bytes).expect("p1 jsonrpc");
    let cursor_a = p1_rpc["result"]["structuredContent"]["next_cursor"]
        .as_str()
        .expect("grant A model next_cursor")
        .to_string();

    // Grant B tries to redeem Grant A's model cursor -> MUST FAIL CLOSED with invalid_cursor & ZERO data.
    let foreign_model_req = mcp_post_request(
        "/v2/mcp",
        Some(&token_b),
        "tools/call",
        Some("fm_get_model"),
        &call_tool_body(
            "cur-foreign-model",
            "fm_get_model",
            json!({ "expected": live_ref, "cursor": cursor_a, "limit": 1 }),
        ),
    );
    let (status, _, bytes) = collect_response(
        router
            .clone()
            .oneshot(foreign_model_req)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let foreign_rpc: Value = serde_json::from_slice(&bytes).expect("foreign model jsonrpc");
    assert_eq!(foreign_rpc["result"]["isError"], json!(true));
    assert_eq!(
        foreign_rpc["result"]["structuredContent"]["error"]["code"],
        json!("invalid_cursor")
    );
    assert!(!String::from_utf8_lossy(&bytes).contains("obj-beta"));

    // Grant A CAN redeem its own cursor and receives page 2 (obj-beta).
    let own_p2_req = mcp_post_request(
        "/v2/mcp",
        Some(&rig.bearer_token),
        "tools/call",
        Some("fm_get_model"),
        &call_tool_body(
            "cur-own-p2",
            "fm_get_model",
            json!({ "expected": live_ref, "cursor": cursor_a, "limit": 1 }),
        ),
    );
    let (status, _, bytes) = collect_response(
        router.clone().oneshot(own_p2_req).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let own_p2_rpc: Value = serde_json::from_slice(&bytes).expect("own p2 jsonrpc");
    assert_eq!(own_p2_rpc["result"]["isError"], json!(false));
    assert_eq!(
        own_p2_rpc["result"]["structuredContent"]["data"]["objects"][0]["object_id"],
        json!("obj-beta")
    );

    // tools/list pagination cursor minted for Grant A fails closed when presented by Grant B.
    let grant_a_meta = rig
        .runtime
        .grants
        .list(std::time::Instant::now())
        .into_iter()
        .find(|m| m.grant_id == rig.grant_id)
        .expect("grant A metadata");
    let grant_a_view = fullmag_application::agent_control::GrantView {
        grant_id: rig.grant_id.clone(),
        principal: fullmag_application::agent_control::Principal::new(
            grant_a_meta.principal_id,
            grant_a_meta.audience,
        )
        .expect("principal"),
        profile: grant_a_meta.profile,
        policy_revision: DecimalU64::new(1),
        permissions: all_observer_permissions(),
        session_pin: SessionPin {
            api_instance_id: grant_a_meta.api_instance_id,
            session_id: grant_a_meta.session_id,
            session_epoch: grant_a_meta.session_epoch,
            request_scope_epoch: grant_a_meta.request_scope_epoch,
        },
    };
    let (_page, list_cursor_a) = rig
        .runtime
        .list_cursors
        .paginate_for_grant(
            &grant_a_view,
            &json!("list-seed"),
            None,
            10_000, // Force pagination across multiple pages of the 8-tool catalog.
            std::time::Instant::now(),
        )
        .expect("mint list cursor for grant A");
    let list_cursor_a = list_cursor_a.expect("tight budget must emit tools/list cursor");

    let foreign_list_req = mcp_post_request(
        "/v2/mcp",
        Some(&token_b),
        "tools/list",
        None,
        &list_tools_body("cur-foreign-list", Some(&list_cursor_a)),
    );
    let (status, _, bytes) = collect_response(
        router
            .clone()
            .oneshot(foreign_list_req)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let foreign_list_rpc: Value = serde_json::from_slice(&bytes).expect("foreign list jsonrpc");
    assert!(
        foreign_list_rpc.get("error").is_some(),
        "foreign tools/list cursor must return JSON-RPC error: {foreign_list_rpc}"
    );
    assert!(foreign_list_rpc.get("result").is_none());

    // Revoking Grant A purges BOTH model_cursors and list_cursors immediately without touching Grant B.
    assert_eq!(rig.runtime.grants.revoke(&rig.grant_id), Ok(true));
    assert_eq!(rig.runtime.model_cursors.len_for_grant(&rig.grant_id), 0);
    assert!(
        rig.runtime
            .list_cursors
            .paginate_for_grant(
                &grant_a_view,
                &json!("after-revoke"),
                Some(&list_cursor_a),
                65_536,
                std::time::Instant::now(),
            )
            .is_err(),
        "revoked grant tools/list cursor must be purged immediately"
    );

    // Grant B remains active and functional after Grant A revocation.
    let b_ok = mcp_post_request(
        "/v2/mcp",
        Some(&token_b),
        "tools/call",
        Some("fm_get_session"),
        &call_tool_body("b-still-ok", "fm_get_session", json!({})),
    );
    let (status, _, _) = collect_response(
        router.oneshot(b_ok).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(rig
        .runtime
        .grants
        .check_active(&grant_b_id, std::time::Instant::now())
        .is_ok());
}

#[tokio::test]
async fn handoff_fails_closed() {
    // 1. Active development handoff freeze -> HTTP 409 and MUST NOT unlock admission!
    let rig = setup_rig_with_permissions("sess-handoff", all_observer_permissions(), false).await;
    let router = build_full_api_router_with_mcp(
        rig.state.clone(),
        Some(Arc::<str>::from(TEST_REST_TOKEN)),
        None,
        false,
        McpIngress::ObserverV1(rig.runtime.clone()),
    );

    let freeze = rig
        .state
        .development_admission
        .begin_freeze()
        .await
        .expect("begin handoff freeze");

    let frozen_req = mcp_post_request(
        "/v2/mcp",
        Some(&rig.bearer_token),
        "tools/call",
        Some("fm_get_session"),
        &call_tool_body("hf-1", "fm_get_session", json!({})),
    );
    let (status, _, bytes) = collect_response(
        router.clone().oneshot(frozen_req).await.expect("infallible"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "handoff freeze must fail closed with 409, got {}: {}",
        status,
        String::from_utf8_lossy(&bytes)
    );
    assert!(!String::from_utf8_lossy(&bytes).contains(&rig.session_id));

    // Verify handoff admission is STILL closed (was NOT unlocked by the rejected MCP call).
    assert!(
        rig.state.development_admission.admit().await.is_err(),
        "rejected MCP call must NOT unlock development admission"
    );

    // Releasing the handoff freeze restores /v2/mcp cleanly.
    drop(freeze);
    let recovered_req = mcp_post_request(
        "/v2/mcp",
        Some(&rig.bearer_token),
        "tools/call",
        Some("fm_get_session"),
        &call_tool_body("hf-2", "fm_get_session", json!({})),
    );
    let (status, _, _) = collect_response(
        router
            .clone()
            .oneshot(recovered_req)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 2. Runtime failure fence -> HTTP 503 and fence stays latched!
    rig.state
        .development_admission
        .latch_runtime_failure("simulated post-failure fence");
    let fenced_req = mcp_post_request(
        "/v2/mcp",
        Some(&rig.bearer_token),
        "tools/call",
        Some("fm_get_session"),
        &call_tool_body("hf-3", "fm_get_session", json!({})),
    );
    let (status, _, bytes) = collect_response(
        router.clone().oneshot(fenced_req).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(!String::from_utf8_lossy(&bytes).contains(&rig.session_id));
    assert!(rig
        .state
        .development_admission
        .runtime_failure_reason()
        .is_some());

    // 3. Cold runtime_diagnostic_only router -> /v2/mcp returns HTTP 503 while /v2/platform/health works!
    let cold_rig = setup_rig_with_permissions("sess-cold", all_observer_permissions(), true).await;
    let cold_router = build_full_api_router_with_mcp(
        cold_rig.state.clone(),
        Some(Arc::<str>::from(TEST_REST_TOKEN)),
        None,
        true,
        McpIngress::ObserverV1(cold_rig.runtime.clone()),
    );
    let cold_mcp = mcp_post_request(
        "/v2/mcp",
        Some(&cold_rig.bearer_token),
        "tools/call",
        Some("fm_get_session"),
        &call_tool_body("hf-cold", "fm_get_session", json!({})),
    );
    let (status, _, bytes) = collect_response(
        cold_router
            .clone()
            .oneshot(cold_mcp)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(!String::from_utf8_lossy(&bytes).contains(&cold_rig.session_id));

    let cold_health = Request::builder()
        .method(Method::GET)
        .uri("/v2/platform/health")
        .header(header::AUTHORIZATION, format!("Bearer {TEST_REST_TOKEN}"))
        .body(Body::empty())
        .expect("health req");
    let (status, _, _) = collect_response(
        cold_router.oneshot(cold_health).await.expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

fn legacy_post_request(
    bearer_token: Option<&str>,
    session_id: Option<&str>,
    protocol_version: Option<&str>,
    body: &Value,
) -> Request<Body> {
    let raw = serde_json::to_vec(body).expect("serialize legacy jsonrpc");
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/v2/mcp")
        .header(header::HOST, "backend:8081")
        .header("x-forwarded-host", format!("127.0.0.1:{TEST_PUBLIC_PORT}"))
        .header(GATEWAY_ATTESTATION_HEADER, TEST_GATEWAY_TOKEN)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream");
    if let Some(tok) = bearer_token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {tok}"));
    }
    if let Some(sid) = session_id {
        builder = builder.header("Mcp-Session-Id", sid);
    }
    if let Some(ver) = protocol_version {
        builder = builder.header("MCP-Protocol-Version", ver);
    }
    builder.body(Body::from(raw)).expect("build legacy request")
}

fn parse_streamable_json_body(headers: &axum::http::HeaderMap, bytes: &[u8]) -> Value {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if content_type.starts_with("text/event-stream") {
        let text = String::from_utf8_lossy(bytes);
        let data = text
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_else(|| panic!("expected SSE data event, raw={text}"));
        return serde_json::from_str(data)
            .unwrap_or_else(|e| panic!("invalid SSE JSON: {e}, raw={data}"));
    }
    serde_json::from_slice(bytes).unwrap_or_else(|e| {
        panic!(
            "invalid JSON body: {e}, raw={}",
            String::from_utf8_lossy(bytes)
        )
    })
}

#[tokio::test]
async fn wire_profile_opt_in_enforces_explicit_legacy_handshake() {
    let init_2025_06_18 = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "codex-cli-compat-test", "version": "0.180.0" }
        }
    });

    // 1. Default Modern2026 profile strictly rejects legacy 2025-06-18 initialize with -32022.
    let modern_rig =
        setup_rig_with_permissions("sess-wire-modern", all_observer_permissions(), false).await;
    let modern_router = build_full_api_router_with_mcp(
        modern_rig.state.clone(),
        Some(Arc::<str>::from(TEST_REST_TOKEN)),
        None,
        false,
        McpIngress::ObserverV1(modern_rig.runtime.clone()),
    );
    let reject_req = legacy_post_request(Some(&modern_rig.bearer_token), None, None, &init_2025_06_18);
    let (_status, headers, bytes) = collect_response(
        modern_router
            .oneshot(reject_req)
            .await
            .expect("infallible"),
    )
    .await;
    let reject_rpc = parse_streamable_json_body(&headers, &bytes);
    assert_eq!(
        reject_rpc["error"]["code"],
        json!(JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE),
        "Modern2026 must reject 2025-06-18 initialize with -32022: {reject_rpc}"
    );
    assert_eq!(
        reject_rpc["error"]["data"]["supported"],
        json!([MCP_PROTOCOL_VERSION_2026_07_28])
    );

    // 2. Explicit opt-in Dual2026AndLegacy2025 enforces full Bearer/Host/Origin/attestation
    //    and serves 2025-06-18 initialize -> notifications/initialized -> tools/list -> tools/call
    //    with immediate HTTP 401 fail-closed revocation even with an existing Mcp-Session-Id.
    let dual_rig =
        setup_rig_with_permissions("sess-wire-dual", all_observer_permissions(), false).await;
    let dual_runtime = McpIngressRuntime::new_with_wire_profile(
        dual_rig.state.clone(),
        dual_rig.runtime.grants.clone(),
        dual_rig.runtime.audit.clone(),
        TEST_PUBLIC_PORT,
        false,
        WireProfile::Dual2026AndLegacy2025,
    );
    let dual_router = build_full_api_router_with_mcp(
        dual_rig.state.clone(),
        Some(Arc::<str>::from(TEST_REST_TOKEN)),
        None,
        false,
        McpIngress::ObserverV1(dual_runtime.clone()),
    );

    // Missing Bearer token -> 401; swapped REST token -> 401; foreign Origin -> 403.
    let (status, _, _) = collect_response(
        dual_router
            .clone()
            .oneshot(legacy_post_request(None, None, None, &init_2025_06_18))
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _, _) = collect_response(
        dual_router
            .clone()
            .oneshot(legacy_post_request(
                Some(TEST_REST_TOKEN),
                None,
                None,
                &init_2025_06_18,
            ))
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let foreign_origin_init = {
        let mut req = legacy_post_request(
            Some(&dual_rig.bearer_token),
            None,
            None,
            &init_2025_06_18,
        );
        req.headers_mut()
            .insert(header::ORIGIN, "http://evil.example:3271".parse().unwrap());
        req
    };
    let (status, headers, _) = collect_response(
        dual_router
            .clone()
            .oneshot(foreign_origin_init)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none());

    // Step 2a: initialize (2025-06-18).
    let (status, init_headers, init_bytes) = collect_response(
        dual_router
            .clone()
            .oneshot(legacy_post_request(
                Some(&dual_rig.bearer_token),
                None,
                None,
                &init_2025_06_18,
            ))
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "2025-06-18 initialize failed: {}",
        String::from_utf8_lossy(&init_bytes)
    );
    assert!(init_bytes.len() <= MAX_RESPONSE_WIRE_BYTES);
    assert_eq!(
        init_headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let session_id = init_headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .expect("dual legacy initialize must return Mcp-Session-Id")
        .to_string();
    let init_rpc = parse_streamable_json_body(&init_headers, &init_bytes);
    assert_eq!(init_rpc["result"]["protocolVersion"], json!("2025-06-18"));

    // Step 2b: notifications/initialized.
    let initialized_notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    let (status, notif_headers, _) = collect_response(
        dual_router
            .clone()
            .oneshot(legacy_post_request(
                Some(&dual_rig.bearer_token),
                Some(&session_id),
                Some("2025-06-18"),
                &initialized_notif,
            ))
            .await
            .expect("infallible"),
    )
    .await;
    assert!(
        status == StatusCode::ACCEPTED || status == StatusCode::OK,
        "notifications/initialized expected 202/200, got {status}"
    );
    assert_eq!(
        notif_headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );

    // Step 2c: tools/list.
    let list_req = legacy_post_request(
        Some(&dual_rig.bearer_token),
        Some(&session_id),
        Some("2025-06-18"),
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }),
    );
    let (status, list_headers, list_bytes) = collect_response(
        dual_router
            .clone()
            .oneshot(list_req)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(list_bytes.len() <= MAX_RESPONSE_WIRE_BYTES);
    assert_eq!(
        list_headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let list_rpc = parse_streamable_json_body(&list_headers, &list_bytes);
    assert_eq!(
        list_rpc["result"]["tools"]
            .as_array()
            .map(Vec::len),
        Some(8)
    );

    // Step 2d: tools/call (fm_get_session).
    let call_req = legacy_post_request(
        Some(&dual_rig.bearer_token),
        Some(&session_id),
        Some("2025-06-18"),
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "fm_get_session",
                "arguments": {}
            }
        }),
    );
    let (status, call_headers, call_bytes) = collect_response(
        dual_router
            .clone()
            .oneshot(call_req)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(call_bytes.len() <= MAX_RESPONSE_WIRE_BYTES);
    assert_eq!(
        call_headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let call_rpc = parse_streamable_json_body(&call_headers, &call_bytes);
    assert_eq!(call_rpc["result"]["isError"], json!(false));
    assert_eq!(
        call_rpc["result"]["structuredContent"]["ref"]["session_id"],
        json!("sess-wire-dual")
    );

    // Step 2e: live grant revocation MUST immediately reject the active legacy Mcp-Session-Id with HTTP 401.
    assert_eq!(dual_runtime.grants.revoke(&dual_rig.grant_id), Ok(true));
    let revoked_call = legacy_post_request(
        Some(&dual_rig.bearer_token),
        Some(&session_id),
        Some("2025-06-18"),
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "fm_get_session",
                "arguments": {}
            }
        }),
    );
    let (status, rev_headers, rev_bytes) = collect_response(
        dual_router
            .oneshot(revoked_call)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(rev_headers.get(header::WWW_AUTHENTICATE).is_some());
    assert_eq!(
        rev_headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert!(!String::from_utf8_lossy(&rev_bytes).contains("sess-wire-dual"));
}

#[tokio::test]
async fn single_request_id_correlation_and_honest_audit_error_outcomes() {
    let rig = setup_rig_with_permissions("sess-r19-audit", all_observer_permissions(), false).await;
    let router = build_full_api_router_with_mcp(
        rig.state.clone(),
        Some(Arc::<str>::from(TEST_REST_TOKEN)),
        None,
        false,
        McpIngress::ObserverV1(rig.runtime.clone()),
    );

    // 1. Successful tool call without x-request-id -> HTTP header == AuditRing request_id, outcome == "ok".
    let ok_req = mcp_post_request(
        "/v2/mcp",
        Some(&rig.bearer_token),
        "tools/call",
        Some("fm_get_session"),
        &call_tool_body("r19-1", "fm_get_session", json!({})),
    );
    assert!(ok_req.headers().get("x-request-id").is_none());
    let (status, headers, bytes) = collect_response(
        router
            .clone()
            .oneshot(ok_req)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let ok_http_rid = headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .expect("x-request-id response header")
        .to_string();
    assert!(ok_http_rid.starts_with("fm-"));
    let audit_snapshot = rig.runtime.audit.snapshot();
    let ok_entry = audit_snapshot.last().expect("audit entry for ok call");
    assert_eq!(
        ok_entry.request_id, ok_http_rid,
        "HTTP x-request-id header and AuditRing request_id MUST be identical"
    );
    assert_eq!(ok_entry.outcome, "ok");
    assert!(ok_entry.response_bytes > 0);
    let ok_rpc = parse_streamable_json_body(&headers, &bytes);
    let live_ref = ok_rpc["result"]["structuredContent"]["ref"].clone();

    // 2. HTTP 200 tool error (isError=true via revision_conflict) without x-request-id:
    //    - HTTP x-request-id == AuditRing request_id (single UUID)
    //    - AuditRing MUST NOT log "ok"!
    let mut bad_ref = live_ref.clone();
    bad_ref["scene_revision"] = json!("999999");
    let err_req = mcp_post_request(
        "/v2/mcp",
        Some(&rig.bearer_token),
        "tools/call",
        Some("fm_get_results"),
        &call_tool_body("r19-2", "fm_get_results", json!({ "expected": bad_ref })),
    );
    assert!(err_req.headers().get("x-request-id").is_none());
    let (err_status, err_headers, err_bytes) = collect_response(
        router
            .clone()
            .oneshot(err_req)
            .await
            .expect("infallible"),
    )
    .await;
    assert_eq!(err_status, StatusCode::OK);
    let err_http_rid = err_headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .expect("x-request-id on tool error")
        .to_string();
    let err_rpc = parse_streamable_json_body(&err_headers, &err_bytes);
    assert_eq!(err_rpc["result"]["isError"], json!(true));
    let audit_after_tool_err = rig.runtime.audit.snapshot();
    let tool_err_entry = audit_after_tool_err
        .last()
        .expect("audit entry for tool error");
    assert_eq!(
        tool_err_entry.request_id, err_http_rid,
        "tool-error HTTP x-request-id and AuditRing request_id MUST be identical"
    );
    assert_ne!(
        tool_err_entry.outcome, "ok",
        "HTTP 200 tool error (isError=true) MUST NOT be logged as ok"
    );
    assert!(
        tool_err_entry.outcome.starts_with("http_200_tool_error"),
        "expected http_200_tool_error*, got {}",
        tool_err_entry.outcome
    );

    // 3. JSON-RPC method error without x-request-id -> single request_id + NOT "ok"!
    let rpc_err_req = mcp_post_request(
        "/v2/mcp",
        Some(&rig.bearer_token),
        "nonexistent/method",
        None,
        &json!({
            "jsonrpc": "2.0",
            "id": "r19-3",
            "method": "nonexistent/method",
            "params": {
                "_meta": modern_meta()
            }
        }),
    );
    assert!(rpc_err_req.headers().get("x-request-id").is_none());
    let (rpc_status, rpc_headers, _rpc_bytes) = collect_response(
        router
            .oneshot(rpc_err_req)
            .await
            .expect("infallible"),
    )
    .await;
    let rpc_http_rid = rpc_headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .expect("x-request-id on rpc error")
        .to_string();
    let audit_after_rpc_err = rig.runtime.audit.snapshot();
    let rpc_err_entry = audit_after_rpc_err
        .last()
        .expect("audit entry for rpc error");
    assert_eq!(rpc_err_entry.request_id, rpc_http_rid);
    assert_ne!(
        rpc_err_entry.outcome, "ok",
        "JSON-RPC error (status={rpc_status}) MUST NOT be logged as ok"
    );
}
