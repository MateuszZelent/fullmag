//! End-to-end integration tests for `fullmag-mcp` (`McpService` + `ObserverToolService`
//! + `ListCursorStore` + `GrantLivenessCheck` + concurrency limits + request timeout) (P08).

use bytes::Bytes;
use fullmag_application::agent_control::{
    AllowedSiParameter, Availability, DecimalU64, DiagnosticEntry, DiagnosticSeverity,
    DiagnosticsPage, ExecutedExecutionTier, ExecutionEvidence, ExecutionModeCode, ExecutionSummary,
    ExecutionTier, FiniteF64, GrantId, GrantProfile, LiveRef, ModelMaterialSummary,
    ModelObjectSummary, ModelSummary, Observation, ObservationData, ObservationSource, Observer,
    ObserverPermission, OperationAvailability, PerformanceSummary, Principal, PrincipalId,
    QualificationStatus, QualificationSummary, QuantityValueStatus, RateMeasurement, ReadContext,
    ReadError, ReadFuture, ReadQuery, RequestedExecutionTier, ResolvedExecutionTier,
    ResultsSummary, SafeParamValue, ScalarObservation, ScalarQuantityEntry, ScriptDiskState,
    ScriptDivergenceReason, ScriptMetadata, ScriptSceneSyncState, ScriptSourceKind,
    SessionActiveLaneSummary, SessionPin, SessionSourceAvailability, SessionSummary,
    SiParameterValue, SolverStageSummary, StageMetric, StageMetricName, StageResultRef,
    StageStopReasonCode, StageTimingsMs, StepRange, OBSERVER_AUDIENCE,
};
use fullmag_mcp::{
    build_transport, build_transport_with_config, validate_against_schema, GrantLivenessCheck,
    ListCursorStore, McpBody, McpService, McpTransportConfig, ObserverToolService, WireProfile,
    MAX_RESPONSE_WIRE_BYTES, MCP_PROTOCOL_VERSION_2025_06_18, MCP_PROTOCOL_VERSION_2025_11_25,
    MCP_PROTOCOL_VERSION_2026_07_28,
};
use http::{header, Method, Request, StatusCode};
use http_body_util::{BodyExt, Full};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tower::ServiceExt;

const EXPECTED_CATALOG_ORDER: [&str; 8] = [
    "fm_get_session",
    "fm_get_model",
    "fm_get_script",
    "fm_get_execution",
    "fm_get_solver_status",
    "fm_get_performance",
    "fm_get_diagnostics",
    "fm_get_results",
];

fn sample_pin() -> SessionPin {
    SessionPin {
        api_instance_id: "api-inst-p08".into(),
        session_id: "sess-p08".into(),
        session_epoch: "epoch-p08-a".into(),
        request_scope_epoch: "reqscope-p08:7".into(),
    }
}

fn sample_live_ref() -> LiveRef {
    LiveRef {
        api_instance_id: "api-inst-p08".into(),
        session_id: "sess-p08".into(),
        session_epoch: "epoch-p08-a".into(),
        request_scope_epoch: "reqscope-p08:7".into(),
        scene_revision: Some(DecimalU64::new(27)),
        script_revision: Some(DecimalU64::new(5)),
        run_id: Some("run-p08".into()),
        attempt_id: Some("attempt-p08-1".into()),
        ownership_epoch: Some(DecimalU64::new(3)),
    }
}

fn make_read_ctx(
    grant_id: &str,
    principal: &str,
    request_id: &str,
    permissions: BTreeSet<ObserverPermission>,
) -> ReadContext {
    ReadContext {
        request_id: request_id.into(),
        principal: Principal::new(
            PrincipalId::parse(principal).expect("principal"),
            OBSERVER_AUDIENCE,
        )
        .expect("principal struct"),
        grant_id: GrantId::parse(grant_id).expect("grant id"),
        profile: GrantProfile::ObserverV1,
        policy_revision: DecimalU64::new(1),
        permissions,
        session_pin: sample_pin(),
    }
}

fn all_permissions() -> BTreeSet<ObserverPermission> {
    ObserverPermission::ALL.into_iter().collect()
}

fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": MCP_PROTOCOL_VERSION_2026_07_28,
        "io.modelcontextprotocol/clientInfo": {
            "name": "p08-observer-test",
            "version": "1.0.0"
        },
        "io.modelcontextprotocol/clientCapabilities": {}
    })
}

fn post_mcp_request(
    read_ctx: Option<ReadContext>,
    extra_headers: &[(&str, &str)],
    body: &Value,
) -> Request<Full<Bytes>> {
    let raw = serde_json::to_vec(body).expect("serialize JSON-RPC body");
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri("/v2/mcp")
        .header(header::HOST, "127.0.0.1:3271")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream");
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let mut req = builder
        .body(Full::new(Bytes::from(raw)))
        .expect("build HTTP request");
    if let Some(ctx) = read_ctx {
        req.extensions_mut().insert(ctx);
    }
    req
}

async fn collect_wire_response(
    resp: http::Response<McpBody>,
) -> (StatusCode, http::HeaderMap, Bytes, Value) {
    let status = resp.status();
    let headers = resp.headers().clone();
    let raw = resp
        .into_body()
        .collect()
        .await
        .expect("collect response body")
        .to_bytes();

    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store"),
        "every MCP response must carry Cache-Control: no-store"
    );
    assert!(
        raw.len() <= MAX_RESPONSE_WIRE_BYTES,
        "actual HTTP wire response ({} B) exceeded 64 KiB limit ({MAX_RESPONSE_WIRE_BYTES} B)",
        raw.len()
    );
    if let Some(cl) = headers.get(header::CONTENT_LENGTH) {
        assert_eq!(
            cl.to_str().ok(),
            Some(raw.len().to_string().as_str()),
            "Content-Length must equal exact serialized UTF-8 byte length"
        );
    }

    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let parsed = if content_type.starts_with("text/event-stream") {
        let text = String::from_utf8_lossy(&raw);
        let data = text
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_else(|| panic!("expected SSE data line, got: {text}"));
        serde_json::from_str(data).expect("parse SSE JSON payload")
    } else {
        serde_json::from_slice(&raw).unwrap_or_else(|err| {
            panic!(
                "expected valid JSON response for status {status}: err={err}, raw={}",
                String::from_utf8_lossy(&raw)
            )
        })
    };

    (status, headers, raw, parsed)
}

struct FakeObserver {
    live_ref: Mutex<LiveRef>,
    /// Optional forced ReadError for next call.
    forced_error: Mutex<Option<ReadError>>,
    /// Grant-bound model cursors: cursor_handle -> grant_id.
    model_cursors: Mutex<HashMap<String, GrantId>>,
    /// Optional gate blocking `Observer::read` until notified.
    started_notify: Mutex<Option<Arc<Notify>>>,
    release_notify: Mutex<Option<Arc<Notify>>>,
    /// Counts how many times `Observer::read` was entered.
    read_calls: AtomicUsize,
    /// Counts how many in-flight `Observer::read` futures were dropped.
    dropped_reads: Arc<AtomicUsize>,
    dropped_notify: Arc<Notify>,
}

struct DropRecorder {
    counter: Arc<AtomicUsize>,
    notify: Arc<Notify>,
    completed: bool,
}

impl Drop for DropRecorder {
    fn drop(&mut self) {
        if !self.completed {
            self.counter.fetch_add(1, Ordering::SeqCst);
            self.notify.notify_waiters();
        }
    }
}

impl FakeObserver {
    fn new() -> Self {
        Self {
            live_ref: Mutex::new(sample_live_ref()),
            forced_error: Mutex::new(None),
            model_cursors: Mutex::new(HashMap::new()),
            started_notify: Mutex::new(None),
            release_notify: Mutex::new(None),
            read_calls: AtomicUsize::new(0),
            dropped_reads: Arc::new(AtomicUsize::new(0)),
            dropped_notify: Arc::new(Notify::new()),
        }
    }

    fn set_forced_error(&self, err: Option<ReadError>) {
        *self.forced_error.lock().unwrap() = err;
    }

    fn set_gate(&self, started: Option<Arc<Notify>>, release: Option<Arc<Notify>>) {
        *self.started_notify.lock().unwrap() = started;
        *self.release_notify.lock().unwrap() = release;
    }

    fn build_observation(&self, ctx: &ReadContext, query: &ReadQuery) -> Result<Observation, ReadError> {
        let live_ref = self.live_ref.lock().unwrap().clone();
        match query {
            ReadQuery::GetSession => {
                let mut ops = BTreeMap::new();
                ops.insert(
                    "solve".into(),
                    OperationAvailability {
                        available: true,
                        reason_code: None,
                    },
                );
                Ok(Observation {
                    ref_pin: live_ref,
                    source: ObservationSource::LiveSession,
                    revision: DecimalU64::new(42),
                    availability: Availability::Available,
                    data: Some(ObservationData::Session(SessionSummary {
                        session_status: "running".into(),
                        runtime_status: "running".into(),
                        connectivity_status: "connected".into(),
                        active_stage_id: Some("relax-1".into()),
                        stage_ids: vec!["relax-1".into(), "dynamics-2".into()],
                        stage_ids_truncated: false,
                        sources: SessionSourceAvailability {
                            scene_loaded: true,
                            script_applied: true,
                            run_present: true,
                            stage_execution_present: true,
                            solver_profile_present: true,
                            scalars_present: true,
                        },
                        api_version: "2.0".into(),
                        catalog_version: "fullmag.mcp.observer.v1".into(),
                        active_lane: SessionActiveLaneSummary {
                            authored_backend: "auto".into(),
                            requested_backend: "fdm_cpu".into(),
                            resolved_backend: Some("fdm_cpu".into()),
                            operations: ops,
                        },
                    })),
                    warnings: Vec::new(),
                    truncated: false,
                    next_cursor: None,
                })
            }
            ReadQuery::GetModel(mq) => {
                let mut si_parameters = BTreeMap::new();
                si_parameters.insert(
                    AllowedSiParameter::Ms,
                    SiParameterValue {
                        value: FiniteF64::new(8.0e5).unwrap(),
                        unit: "A/m".into(),
                    },
                );
                si_parameters.insert(
                    AllowedSiParameter::Aex,
                    SiParameterValue {
                        value: FiniteF64::new(1.3e-11).unwrap(),
                        unit: "J/m".into(),
                    },
                );
                let mat = ModelMaterialSummary {
                    material_id: "mat-py".into(),
                    material_class: "ferromagnet".into(),
                    si_parameters,
                };
                if let Some(ref handle) = mq.cursor {
                    let owners = self.model_cursors.lock().unwrap();
                    match owners.get(handle) {
                        Some(owner) if owner == &ctx.grant_id => {}
                        _ => return Err(ReadError::InvalidCursor),
                    }
                    Ok(Observation {
                        ref_pin: live_ref,
                        source: ObservationSource::SceneDocument,
                        revision: DecimalU64::new(27),
                        availability: Availability::Available,
                        data: Some(ObservationData::Model(ModelSummary {
                            total_objects: DecimalU64::new(2),
                            objects: vec![ModelObjectSummary {
                                object_id: "obj-02".into(),
                                role: "magnet".into(),
                                geometry_kind: "cylinder".into(),
                                material_ref: Some(mat),
                                physics_modules: vec!["demag".into(), "exchange".into()],
                            }],
                        })),
                        warnings: Vec::new(),
                        truncated: false,
                        next_cursor: None,
                    })
                } else {
                    let cursor_handle = format!("mcur-p08-{}", ctx.grant_id.as_str());
                    self.model_cursors
                        .lock()
                        .unwrap()
                        .insert(cursor_handle.clone(), ctx.grant_id.clone());
                    Ok(Observation {
                        ref_pin: live_ref,
                        source: ObservationSource::SceneDocument,
                        revision: DecimalU64::new(27),
                        availability: Availability::Available,
                        data: Some(ObservationData::Model(ModelSummary {
                            total_objects: DecimalU64::new(2),
                            objects: vec![ModelObjectSummary {
                                object_id: "obj-01".into(),
                                role: "magnet".into(),
                                geometry_kind: "box".into(),
                                material_ref: Some(mat),
                                physics_modules: vec!["demag".into(), "exchange".into()],
                            }],
                        })),
                        warnings: Vec::new(),
                        truncated: true,
                        next_cursor: Some(cursor_handle),
                    })
                }
            }
            ReadQuery::GetScript(_) => Ok(Observation {
                ref_pin: live_ref,
                source: ObservationSource::AppliedScript,
                revision: DecimalU64::new(5),
                availability: Availability::Available,
                data: Some(ObservationData::Script(ScriptMetadata {
                    source_kind: ScriptSourceKind::UserApplied,
                    content_sha256: "a".repeat(64),
                    script_revision: DecimalU64::new(5),
                    linked_scene_revision: DecimalU64::new(25),
                    current_scene_revision: Some(DecimalU64::new(27)),
                    generated_scene_sha256: None,
                    scene_sync_state: ScriptSceneSyncState::Diverged,
                    divergence_reason: Some(ScriptDivergenceReason::SceneRevisionChanged),
                    disk_state: ScriptDiskState::Unknown,
                })),
                warnings: Vec::new(),
                truncated: false,
                next_cursor: None,
            }),
            ReadQuery::GetExecution(_) => Ok(Observation {
                ref_pin: live_ref,
                source: ObservationSource::ExecutionIdentity,
                revision: DecimalU64::new(42),
                availability: Availability::Available,
                data: Some(ObservationData::Execution(ExecutionSummary {
                    authored: Some(ExecutionTier {
                        backend: "auto".into(),
                        discretization: "fdm".into(),
                        device: "auto".into(),
                        precision: "double".into(),
                        mode: ExecutionModeCode::Strict,
                        intent_source: Some("scene".into()),
                    }),
                    requested: Some(RequestedExecutionTier {
                        backend: "fdm_cpu".into(),
                        discretization: "fdm".into(),
                        device: "cpu".into(),
                        precision: "double".into(),
                        mode: ExecutionModeCode::Strict,
                        launcher_override: Some(true),
                    }),
                    resolved: Some(ResolvedExecutionTier {
                        backend: "fdm_cpu".into(),
                        discretization: "fdm".into(),
                        device: "cpu".into(),
                        precision: "double".into(),
                        mode: ExecutionModeCode::Strict,
                        runtime_family: Some("native_fdm".into()),
                        engine_id: Some("fdm-cpu-double".into()),
                        worker_kind: Some("study_worker".into()),
                    }),
                    executed: Some(ExecutedExecutionTier {
                        backend: "fdm_cpu".into(),
                        discretization: "fdm".into(),
                        device: "cpu".into(),
                        precision: "double".into(),
                        mode: ExecutionModeCode::Strict,
                        attempt_id: "attempt-p08-1".into(),
                        device_identity: Some("cpu:0".into()),
                    }),
                    evidence: ExecutionEvidence {
                        worker_lifecycle_state: "running".into(),
                        solve_started_proof: true,
                        attempt_bound_proof: true,
                        proof_source: Some("execution_proof.v1".into()),
                        missing_evidence: Vec::new(),
                    },
                    fallback: None,
                    qualification: QualificationSummary {
                        status: QualificationStatus::Unknown,
                        evidence_ref: None,
                    },
                })),
                warnings: Vec::new(),
                truncated: false,
                next_cursor: None,
            }),
            ReadQuery::GetSolverStatus(_) => Ok(Observation {
                ref_pin: live_ref,
                source: ObservationSource::StageExecution,
                revision: DecimalU64::new(9_007_199_254_740_993), // 2^53 + 1
                availability: Availability::Available,
                data: Some(ObservationData::SolverStatus(SolverStageSummary {
                    stage_id: "relax-1".into(),
                    stage_kind: Some("relax".into()),
                    status: "completed".into(),
                    step: Some(DecimalU64::new(5000)),
                    solver_time_seconds: Some(FiniteF64::new(1.25e-9).unwrap()),
                    converged: false,
                    reason: Some(StageStopReasonCode::MaxSteps),
                    metric: Some(StageMetric::new(
                        StageMetricName::MaxTorqueApm,
                        FiniteF64::new(7.0e-4).unwrap(),
                        Some(FiniteF64::new(1.0e-4).unwrap()),
                    )),
                    time_to_tolerance_seconds: None,
                    available_stage_ids: vec!["relax-1".into(), "dynamics-2".into()],
                })),
                warnings: Vec::new(),
                truncated: false,
                next_cursor: None,
            }),
            ReadQuery::GetPerformance(_) => Ok(Observation {
                ref_pin: live_ref,
                source: ObservationSource::ProfilerWindow,
                revision: DecimalU64::new(18),
                availability: Availability::Available,
                data: Some(ObservationData::Performance(PerformanceSummary {
                    profiler_enabled: true,
                    window_id: Some("win-18".into()),
                    window_revision: Some(DecimalU64::new(18)),
                    window_step_range: Some(StepRange {
                        start_step: DecimalU64::new(100),
                        end_step: DecimalU64::new(200),
                    }),
                    solver_rate: Some(RateMeasurement {
                        value: FiniteF64::new(250.0).unwrap(),
                        unit: "steps/s".into(),
                        source_revision: DecimalU64::new(18),
                        window_step_count: DecimalU64::new(100),
                        window_wall_time_ns: DecimalU64::new(400_000_000),
                        window_scope: "solver_trace".into(),
                    }),
                    end_to_end_rate: None,
                    publish_rate: Some(RateMeasurement {
                        value: FiniteF64::new(20.0).unwrap(),
                        unit: "publishes/s".into(),
                        source_revision: DecimalU64::new(42),
                        window_step_count: DecimalU64::new(10),
                        window_wall_time_ns: DecimalU64::new(500_000_000),
                        window_scope: "publisher".into(),
                    }),
                    stage_timings_ms: Some(StageTimingsMs {
                        total_step_ms: Some(FiniteF64::new(4.0).unwrap()),
                        rhs_ms: Some(FiniteF64::new(3.4).unwrap()),
                        exchange_ms: Some(FiniteF64::new(0.8).unwrap()),
                        demag_ms: Some(FiniteF64::new(2.2).unwrap()),
                        local_fields_ms: Some(FiniteF64::new(0.4).unwrap()),
                        integrator_ms: None,
                        publish_ms: None,
                    }),
                })),
                warnings: Vec::new(),
                truncated: false,
                next_cursor: None,
            }),
            ReadQuery::GetDiagnostics(_) => {
                let mut params = BTreeMap::new();
                params.insert("step_limit".into(), SafeParamValue::Uint(DecimalU64::new(5000)));
                Ok(Observation {
                    ref_pin: live_ref,
                    source: ObservationSource::SessionDiagnostics,
                    revision: DecimalU64::new(42),
                    availability: Availability::Available,
                    data: Some(ObservationData::Diagnostics(DiagnosticsPage {
                        scanned_records: 3,
                        unclassified_count: 1,
                        entries: vec![DiagnosticEntry {
                            code: "stage_max_steps_reached".into(),
                            category: "solver".into(),
                            severity: DiagnosticSeverity::Warning,
                            step: Some(DecimalU64::new(5000)),
                            safe_params: params,
                        }],
                    })),
                    warnings: Vec::new(),
                    truncated: false,
                    next_cursor: None,
                })
            }
            ReadQuery::GetResults(_) => Ok(Observation {
                ref_pin: live_ref,
                source: ObservationSource::ScalarAndStageResults,
                revision: DecimalU64::new(88),
                availability: Availability::Available,
                data: Some(ObservationData::Results(ResultsSummary {
                    stage_id: Some("relax-1".into()),
                    latest_scalar: Some(ScalarObservation {
                        run_id: "run-p08".into(),
                        attempt_id: Some("attempt-p08-1".into()),
                        ownership_epoch: Some(DecimalU64::new(3)),
                        step: DecimalU64::new(5000),
                        time_seconds: Some(FiniteF64::new(1.25e-9).unwrap()),
                        scalar_revision: DecimalU64::new(88),
                        quantities: vec![
                            ScalarQuantityEntry {
                                quantity_id: "mx".into(),
                                unit: "1".into(),
                                status: QuantityValueStatus::Verified,
                                value: Some(FiniteF64::new(0.9998).unwrap()),
                            },
                            ScalarQuantityEntry {
                                quantity_id: "e_zeeman".into(),
                                unit: "J".into(),
                                status: QuantityValueStatus::Missing,
                                value: None,
                            },
                        ],
                    }),
                    stage_result_refs: vec![StageResultRef {
                        ref_id: "sref-relax1-00".into(),
                        stage_id: "relax-1".into(),
                        kind: "scalar_table".into(),
                        content_sha256: Some("b".repeat(64)),
                        availability: Availability::Available,
                    }],
                })),
                warnings: Vec::new(),
                truncated: false,
                next_cursor: None,
            }),
        }
    }
}

impl Observer for FakeObserver {
    fn read<'a>(&'a self, ctx: ReadContext, query: ReadQuery) -> ReadFuture<'a> {
        self.read_calls.fetch_add(1, Ordering::SeqCst);
        let started = self.started_notify.lock().unwrap().clone();
        let release = self.release_notify.lock().unwrap().clone();
        let forced = self.forced_error.lock().unwrap().clone();
        let dropped = Arc::clone(&self.dropped_reads);
        let dropped_notify = Arc::clone(&self.dropped_notify);

        Box::pin(async move {
            let mut drop_guard = DropRecorder {
                counter: dropped,
                notify: dropped_notify,
                completed: false,
            };
            if let Some(n) = started {
                n.notify_one();
            }
            if let Some(r) = release {
                r.notified().await;
            }
            drop_guard.completed = true;
            if let Some(err) = forced {
                return Err(err);
            }
            self.build_observation(&ctx, &query)
        })
    }
}

async fn call_modern_tool(
    svc: &McpService,
    ctx: ReadContext,
    rpc_id: Value,
    tool_name: &str,
    arguments: Value,
) -> (StatusCode, http::HeaderMap, Bytes, Value) {
    let req = post_mcp_request(
        Some(ctx),
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", tool_name),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": arguments,
                "_meta": modern_meta()
            }
        }),
    );
    let resp = svc.clone().oneshot(req).await.expect("infallible service");
    collect_wire_response(resp).await
}

/// All 8 observer tools round-trip end-to-end through `McpService` + `ObserverToolService`
/// in BOTH `Modern2026` and `Dual2026AndLegacy2025`, staying `<= 65 536 B` on the real HTTP
/// wire, carrying `Cache-Control: no-store`, and validating strictly against the exact
/// `outputSchema` returned by live `tools/list`.
#[tokio::test]
async fn all_eight_tools_roundtrip_and_match_live_schemas() {
    let observer = Arc::new(FakeObserver::new());
    let tool_service = Arc::new(ObserverToolService::new(observer.clone()));
    let active_grants: Arc<Mutex<BTreeSet<GrantId>>> = Arc::new(Mutex::new(BTreeSet::from([
        GrantId::parse("grant-a").unwrap(),
    ])));
    let liveness_grants = Arc::clone(&active_grants);
    let liveness: GrantLivenessCheck =
        Arc::new(move |gid| liveness_grants.lock().unwrap().contains(gid));

    let svc = build_transport(WireProfile::Modern2026, tool_service.clone())
        .with_grant_liveness_check(liveness.clone());

    let ctx = make_read_ctx("grant-a", "codex-p08", "req-p08-1", all_permissions());

    // 1. Stateless server/discover
    let discover_req = post_mcp_request(
        Some(ctx.clone()),
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "server/discover"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": "disc-p08",
            "method": "server/discover",
            "params": { "_meta": modern_meta() }
        }),
    );
    let (status, headers, _raw, discover_json) =
        collect_wire_response(svc.clone().oneshot(discover_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK, "discover: {discover_json}");
    assert!(headers.get("mcp-session-id").is_none());
    assert!(discover_json["result"]["capabilities"]["tools"].is_object());

    // 2. Direct tools/list -> collect exact live outputSchemas in canonical order
    let list_req = post_mcp_request(
        Some(ctx.clone()),
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/list"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": "list-p08",
            "method": "tools/list",
            "params": { "_meta": modern_meta() }
        }),
    );
    let (status, _headers, _raw, list_json) =
        collect_wire_response(svc.clone().oneshot(list_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK, "tools/list: {list_json}");
    assert_eq!(list_json["result"]["ttlMs"], json!(0));
    assert_eq!(list_json["result"]["cacheScope"], json!("private"));

    let tools = list_json["result"]["tools"]
        .as_array()
        .expect("tools array");
    let names: Vec<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().expect("tool name"))
        .collect();
    assert_eq!(names, EXPECTED_CATALOG_ORDER);

    let mut schemas: HashMap<String, Map<String, Value>> = HashMap::new();
    for tool in tools {
        let name = tool["name"].as_str().unwrap().to_string();
        let output_schema = tool["outputSchema"]
            .as_object()
            .expect("outputSchema must be JSON object")
            .clone();
        assert_eq!(output_schema.get("type"), Some(&json!("object")));
        schemas.insert(name, output_schema);
    }

    // 3. Call fm_get_session and capture its 9-key LiveRef
    let (status, _h, _raw, sess_resp) =
        call_modern_tool(&svc, ctx.clone(), json!(1), "fm_get_session", json!({})).await;
    assert_eq!(status, StatusCode::OK, "fm_get_session: {sess_resp}");
    assert_eq!(sess_resp["result"]["isError"], json!(false));
    let sess_structured = &sess_resp["result"]["structuredContent"];
    let sess_text: Value =
        serde_json::from_str(sess_resp["result"]["content"][0]["text"].as_str().unwrap())
            .expect("parse TextContent JSON");
    assert_eq!(sess_structured, &sess_text);
    validate_against_schema(&schemas["fm_get_session"], sess_structured)
        .expect("fm_get_session matches live outputSchema");
    let expected_ref = sess_structured["ref"].clone();
    assert_eq!(expected_ref.as_object().unwrap().len(), 9);

    // 4. Call the remaining 7 tools (including 2-page fm_get_model cursor roundtrip)
    let tool_calls: Vec<(&str, Value)> = vec![
        ("fm_get_model", json!({ "expected": expected_ref, "limit": 1 })),
        ("fm_get_script", json!({ "expected": expected_ref })),
        ("fm_get_execution", json!({ "expected": expected_ref })),
        (
            "fm_get_solver_status",
            json!({ "expected": expected_ref, "stage_id": "relax-1" }),
        ),
        ("fm_get_performance", json!({ "expected": expected_ref })),
        (
            "fm_get_diagnostics",
            json!({ "expected": expected_ref, "severity": "all", "limit": 10 }),
        ),
        (
            "fm_get_results",
            json!({ "expected": expected_ref, "stage_id": "relax-1", "quantity_ids": ["mx", "e_zeeman"] }),
        ),
    ];

    let mut model_page_cursor = None;
    for (idx, (tool_name, args)) in tool_calls.into_iter().enumerate() {
        let (status, _h, _raw, body) = call_modern_tool(
            &svc,
            ctx.clone(),
            json!(idx + 2),
            tool_name,
            args,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{tool_name}: {body}");
        assert_eq!(body["result"]["isError"], json!(false), "{tool_name}: {body}");
        let structured = &body["result"]["structuredContent"];
        let text_parsed: Value =
            serde_json::from_str(body["result"]["content"][0]["text"].as_str().unwrap())
                .expect("TextContent JSON");
        assert_eq!(structured, &text_parsed, "{tool_name} TextContent parity");
        validate_against_schema(&schemas[tool_name], structured)
            .unwrap_or_else(|e| panic!("{tool_name} failed live outputSchema validation: {e}"));
        if tool_name == "fm_get_model" {
            assert_eq!(structured["truncated"], json!(true));
            model_page_cursor = structured["next_cursor"].as_str().map(str::to_owned);
        }
    }

    // Follow page 2 of fm_get_model using the issued opaque cursor.
    let cursor_handle = model_page_cursor.expect("page 1 next_cursor");
    let (status, _h, _raw, p2_body) = call_modern_tool(
        &svc,
        ctx.clone(),
        json!(10),
        "fm_get_model",
        json!({ "expected": expected_ref, "cursor": cursor_handle, "limit": 1 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "model page 2: {p2_body}");
    assert_eq!(p2_body["result"]["isError"], json!(false));
    assert_eq!(p2_body["result"]["structuredContent"]["truncated"], json!(false));
    assert_eq!(
        p2_body["result"]["structuredContent"]["data"]["objects"][0]["object_id"],
        json!("obj-02")
    );
    validate_against_schema(
        &schemas["fm_get_model"],
        &p2_body["result"]["structuredContent"],
    )
    .expect("model page 2 matches live outputSchema");

    // 5. Explicit Dual2026AndLegacy2025 handshake + tools/call roundtrip.
    let dual_svc = build_transport(WireProfile::Dual2026AndLegacy2025, tool_service)
        .with_grant_liveness_check(liveness);
    let init_req = post_mcp_request(
        Some(ctx.clone()),
        &[],
        &json!({
            "jsonrpc": "2.0",
            "id": 100,
            "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION_2025_11_25,
                "capabilities": {},
                "clientInfo": { "name": "legacy-p08", "version": "0.1.0" }
            }
        }),
    );
    let (status, init_headers, _raw, init_json) =
        collect_wire_response(dual_svc.clone().oneshot(init_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK, "dual init: {init_json}");
    assert_eq!(
        init_json["result"]["protocolVersion"],
        json!(MCP_PROTOCOL_VERSION_2025_11_25)
    );
    let sid = init_headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let mut legacy_headers = vec![("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2025_11_25)];
    if let Some(ref s) = sid {
        legacy_headers.push(("Mcp-Session-Id", s.as_str()));
    }
    let notif = post_mcp_request(
        Some(ctx.clone()),
        &legacy_headers,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    );
    let notif_resp = dual_svc.clone().oneshot(notif).await.unwrap();
    assert!(
        notif_resp.status() == StatusCode::ACCEPTED || notif_resp.status() == StatusCode::OK,
        "legacy notifications/initialized status: {}",
        notif_resp.status()
    );

    let legacy_call = post_mcp_request(
        Some(ctx.clone()),
        &legacy_headers,
        &json!({
            "jsonrpc": "2.0",
            "id": 101,
            "method": "tools/call",
            "params": {
                "name": "fm_get_session",
                "arguments": {}
            }
        }),
    );
    let (status, _h, _raw, legacy_body) =
        collect_wire_response(dual_svc.clone().oneshot(legacy_call).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK, "legacy fm_get_session: {legacy_body}");
    assert_eq!(legacy_body["result"]["isError"], json!(false));
    validate_against_schema(
        &schemas["fm_get_session"],
        &legacy_body["result"]["structuredContent"],
    )
    .expect("legacy fm_get_session matches outputSchema");

    // 6. Explicit Dual2026AndLegacy2025 `2025-06-18` (codex-cli 0.180.0) roundtrip +
    //    post-serialization GrantLivenessCheck enforcement even with active Mcp-Session-Id.
    let init_0618_req = post_mcp_request(
        Some(ctx.clone()),
        &[],
        &json!({
            "jsonrpc": "2.0",
            "id": 200,
            "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION_2025_06_18,
                "capabilities": {},
                "clientInfo": { "name": "codex-cli", "version": "0.180.0" }
            }
        }),
    );
    let (status, init_0618_headers, _raw, init_0618_json) =
        collect_wire_response(dual_svc.clone().oneshot(init_0618_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK, "2025-06-18 init: {init_0618_json}");
    assert_eq!(
        init_0618_json["result"]["protocolVersion"],
        json!(MCP_PROTOCOL_VERSION_2025_06_18)
    );
    let sid_0618 = init_0618_headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let mut hdrs_0618 = vec![("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2025_06_18)];
    if let Some(ref s) = sid_0618 {
        hdrs_0618.push(("Mcp-Session-Id", s.as_str()));
    }
    let notif_0618 = post_mcp_request(
        Some(ctx.clone()),
        &hdrs_0618,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    );
    let notif_0618_resp = dual_svc.clone().oneshot(notif_0618).await.unwrap();
    assert!(
        notif_0618_resp.status() == StatusCode::ACCEPTED
            || notif_0618_resp.status() == StatusCode::OK
    );

    let list_0618 = post_mcp_request(
        Some(ctx.clone()),
        &hdrs_0618,
        &json!({
            "jsonrpc": "2.0",
            "id": 201,
            "method": "tools/list",
            "params": {}
        }),
    );
    let (status, _h, _raw, list_0618_json) =
        collect_wire_response(dual_svc.clone().oneshot(list_0618).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK, "2025-06-18 tools/list: {list_0618_json}");
    assert_eq!(
        list_0618_json["result"]["tools"]
            .as_array()
            .expect("tools array")
            .len(),
        8
    );

    let call_0618 = post_mcp_request(
        Some(ctx.clone()),
        &hdrs_0618,
        &json!({
            "jsonrpc": "2.0",
            "id": 202,
            "method": "tools/call",
            "params": {
                "name": "fm_get_session",
                "arguments": {}
            }
        }),
    );
    let (status, _h, _raw, call_0618_json) =
        collect_wire_response(dual_svc.clone().oneshot(call_0618).await.unwrap()).await;
    assert_eq!(status, StatusCode::OK, "2025-06-18 fm_get_session: {call_0618_json}");
    assert_eq!(call_0618_json["result"]["isError"], json!(false));
    validate_against_schema(
        &schemas["fm_get_session"],
        &call_0618_json["result"]["structuredContent"],
    )
    .expect("2025-06-18 fm_get_session matches outputSchema");

    // Revoke grant while active 2025-06-18 Mcp-Session-Id exists -> immediate HTTP 401!
    active_grants.lock().unwrap().clear();
    let revoked_0618 = post_mcp_request(
        Some(ctx),
        &hdrs_0618,
        &json!({
            "jsonrpc": "2.0",
            "id": 203,
            "method": "tools/call",
            "params": {
                "name": "fm_get_session",
                "arguments": {}
            }
        }),
    );
    let (status, _h, _raw, rev_body) =
        collect_wire_response(dual_svc.oneshot(revoked_0618).await.unwrap()).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "revoked grant on active 2025-06-18 session must return 401: {rev_body}"
    );
    assert_eq!(rev_body, json!({ "error": "unauthorized" }));
}

/// Domain conflict errors (`attempt_changed`, `revision_conflict`, `stage_required`)
/// serialize into the closed `isError=true` schema branch with zero domain data.
#[tokio::test]
async fn attempt_changed_matches_closed_error_schema() {
    let observer = Arc::new(FakeObserver::new());
    let tool_service = Arc::new(ObserverToolService::new(observer.clone()));
    let svc = build_transport(WireProfile::Modern2026, tool_service);
    let ctx = make_read_ctx("grant-err", "codex-err", "req-err-1", all_permissions());

    let list_req = post_mcp_request(
        Some(ctx.clone()),
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/list"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": { "_meta": modern_meta() }
        }),
    );
    let (_s, _h, _r, list_json) =
        collect_wire_response(svc.clone().oneshot(list_req).await.unwrap()).await;
    let solver_schema = list_json["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "fm_get_solver_status")
        .unwrap()["outputSchema"]
        .as_object()
        .expect("solver outputSchema object")
        .clone();

    let expected_ref = serde_json::to_value(sample_live_ref()).unwrap();
    for (err, expected_code, expected_action) in [
        (ReadError::AttemptChanged, "attempt_changed", "refresh_session_ref"),
        (ReadError::RevisionConflict, "revision_conflict", "refresh_session_ref"),
        (ReadError::StageRequired, "stage_required", "specify_stage_id"),
    ] {
        observer.set_forced_error(Some(err));
        let (status, _h, _r, body) = call_modern_tool(
            &svc,
            ctx.clone(),
            json!(2),
            "fm_get_solver_status",
            json!({ "expected": expected_ref }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["result"]["isError"], json!(true));
        let structured = &body["result"]["structuredContent"];
        assert_eq!(structured["error"]["code"], json!(expected_code));
        assert_eq!(structured["error"]["retryable"], json!(false));
        assert_eq!(structured["error"]["next_action"], json!(expected_action));
        assert!(structured.get("data").is_none());
        assert!(structured.get("ref").is_none());
        validate_against_schema(&solver_schema, structured)
            .unwrap_or_else(|e| panic!("{expected_code} failed outputSchema error branch: {e}"));
    }
}

/// Mid-read grant revocation across `tools/call` (post-serialization barrier AND
/// `ReadError::GrantRevoked`), `tools/list`, and `server/discover` returns HTTP 401
/// with zero domain payload and immediately purges all grant cursors.
#[tokio::test]
async fn revoke_during_read() {
    let observer = Arc::new(FakeObserver::new());
    let list_cursors = Arc::new(ListCursorStore::default());
    let tool_service = Arc::new(ObserverToolService::with_cursor_store(
        observer.clone(),
        Arc::clone(&list_cursors),
    ));

    let grant_a = GrantId::parse("grant-revoke-a").unwrap();
    let is_active = Arc::new(AtomicBool::new(true));
    let active_flag = Arc::clone(&is_active);
    let liveness: GrantLivenessCheck =
        Arc::new(move |_gid| active_flag.load(Ordering::SeqCst));

    let svc = build_transport(WireProfile::Modern2026, tool_service.clone())
        .with_grant_liveness_check(liveness);
    let ctx = make_read_ctx("grant-revoke-a", "codex-rev", "req-rev-1", all_permissions());

    // Pre-populate a tools/list cursor for grant_a (using small budget so page 1 issues a cursor).
    let (_page, seeded_cursor) = list_cursors
        .paginate_for_grant(&ctx.grant_view(), &json!(1), None, 20_000, Instant::now())
        .expect("seed tools/list cursor");
    let seeded_cursor = seeded_cursor.expect("tight budget must emit tools/list cursor");
    assert_eq!(list_cursors.len_for_grant(grant_a.as_str()), 1);

    // Case A: Pause inside Observer::read with a strict enter->revoke->release
    // gate, revoke grant while blocked, then let Observer::read return Ok(Observation).
    // Post-serialization GrantLivenessCheck MUST discard the serialized payload and
    // emit HTTP 401 with zero domain fields.
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    observer.set_gate(Some(Arc::clone(&entered)), Some(Arc::clone(&release)));

    let svc_call = svc.clone();
    let ctx_call = ctx.clone();
    let in_flight = tokio::spawn(async move {
        call_modern_tool(&svc_call, ctx_call, json!(77), "fm_get_session", json!({})).await
    });

    // Wait until Observer::read is actively executing, revoke & purge cursors, THEN release.
    entered.notified().await;
    is_active.store(false, Ordering::SeqCst);
    assert!(Arc::ptr_eq(&tool_service.cursor_store(), &list_cursors));
    tool_service.purge_grant(&grant_a);
    assert_eq!(
        list_cursors.len_for_grant(grant_a.as_str()),
        0,
        "purge_grant must immediately clear tools/list cursors"
    );
    release.notify_one();

    let (status, headers, raw, body) = in_flight.await.expect("join in-flight call");
    assert_eq!(status, StatusCode::UNAUTHORIZED, "revoked mid-read must return 401: {body}");
    assert!(headers.get(header::WWW_AUTHENTICATE).is_some());
    assert_eq!(body, json!({ "error": "unauthorized" }));
    let raw_str = String::from_utf8_lossy(&raw);
    for forbidden in ["sess-p08", "relax-1", "fdm_cpu", "structuredContent"] {
        assert!(
            !raw_str.contains(forbidden),
            "401 response must leak zero domain payload (found {forbidden})"
        );
    }

    // Re-activate temporarily to test Case B: Observer returning ReadError::GrantRevoked
    // purges ListCursorStore inside ObserverToolService and maps to HTTP 401.
    observer.set_gate(None, None);
    is_active.store(true, Ordering::SeqCst);
    let (_p, cursor_b) = list_cursors
        .paginate_for_grant(&ctx.grant_view(), &json!(2), None, 20_000, Instant::now())
        .expect("re-seed cursor");
    assert!(cursor_b.is_some());
    assert_eq!(list_cursors.len_for_grant(grant_a.as_str()), 1);

    observer.set_forced_error(Some(ReadError::GrantRevoked));
    let (status, headers, _raw, body) =
        call_modern_tool(&svc, ctx.clone(), json!(78), "fm_get_session", json!({})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(headers.get(header::WWW_AUTHENTICATE).is_some());
    assert_eq!(body, json!({ "error": "unauthorized" }));
    assert_eq!(
        list_cursors.len_for_grant(grant_a.as_str()),
        0,
        "ObserverToolService must purge cursors on ReadError::GrantRevoked"
    );
    observer.set_forced_error(None);

    // Confirm old seeded tools/list cursor is rejected after purge.
    let stale_list = post_mcp_request(
        Some(ctx.clone()),
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/list"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 79,
            "method": "tools/list",
            "params": {
                "cursor": seeded_cursor,
                "_meta": modern_meta()
            }
        }),
    );
    let (_s, _h, _r, stale_body) =
        collect_wire_response(svc.clone().oneshot(stale_list).await.unwrap()).await;
    assert!(
        stale_body.get("error").is_some(),
        "purged cursor must be rejected: {stale_body}"
    );

    // Case C & D: Post-serialization liveness check fails on 2nd check (pre=true, post=false)
    // for BOTH `tools/list` and `server/discover` -> HTTP 401 with zero catalog/discovery data!
    for (method, req_body) in [
        (
            "tools/list",
            json!({
                "jsonrpc": "2.0",
                "id": 80,
                "method": "tools/list",
                "params": { "_meta": modern_meta() }
            }),
        ),
        (
            "server/discover",
            json!({
                "jsonrpc": "2.0",
                "id": 81,
                "method": "server/discover",
                "params": { "_meta": modern_meta() }
            }),
        ),
    ] {
        let checks = Arc::new(AtomicUsize::new(0));
        let checks_hook = Arc::clone(&checks);
        let flip_liveness: GrantLivenessCheck = Arc::new(move |_gid| {
            // 1st call (pre-dispatch) returns true; 2nd call (post-serialization) returns false.
            checks_hook.fetch_add(1, Ordering::SeqCst) == 0
        });
        let flip_svc = build_transport(WireProfile::Modern2026, tool_service.clone())
            .with_grant_liveness_check(flip_liveness);

        let req = post_mcp_request(
            Some(ctx.clone()),
            &[
                ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
                ("Mcp-Method", method),
            ],
            &req_body,
        );
        let (status, headers, raw, body) =
            collect_wire_response(flip_svc.oneshot(req).await.unwrap()).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "post-serialization revocation on {method} must return 401: {body}"
        );
        assert!(headers.get(header::WWW_AUTHENTICATE).is_some());
        assert_eq!(body, json!({ "error": "unauthorized" }));
        assert_eq!(
            checks.load(Ordering::SeqCst),
            2,
            "{method} must invoke grant_liveness both pre-dispatch and post-serialization"
        );
        let raw_str = String::from_utf8_lossy(&raw);
        assert!(!raw_str.contains("fm_get_session"));
        assert!(!raw_str.contains("supportedVersions"));
    }

    // Case E: Missing ReadContext when grant_liveness is configured -> fail-closed HTTP 401.
    let unauth_req = post_mcp_request(
        None,
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "server/discover"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 82,
            "method": "server/discover",
            "params": { "_meta": modern_meta() }
        }),
    );
    let (status, _h, _r, body) =
        collect_wire_response(svc.oneshot(unauth_req).await.unwrap()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
}

/// Cursors issued to grant A cannot be replayed by grant B (`tools/list` AND `fm_get_model`),
/// and a grant lacking a tool's permission receives HTTP 403 with zero data.
#[tokio::test]
async fn foreign_cursor_fails() {
    let observer = Arc::new(FakeObserver::new());
    let list_cursors = Arc::new(ListCursorStore::default());
    let tool_service = Arc::new(ObserverToolService::with_cursor_store(
        observer.clone(),
        Arc::clone(&list_cursors),
    ));
    let svc = build_transport(WireProfile::Modern2026, tool_service);

    let grant_a = make_read_ctx("grant-alpha", "codex-a", "req-fa-1", all_permissions());
    let grant_b = make_read_ctx("grant-beta", "codex-b", "req-fb-1", all_permissions());
    let grant_narrow = make_read_ctx(
        "grant-narrow",
        "codex-c",
        "req-fc-1",
        BTreeSet::from([ObserverPermission::SessionRead]),
    );

    // 1. Foreign `tools/list` cursor rejected.
    let (_p, list_cursor_a) = list_cursors
        .paginate_for_grant(&grant_a.grant_view(), &json!(1), None, 20_000, Instant::now())
        .expect("grant A list cursor");
    let list_cursor_a = list_cursor_a.expect("cursor emitted");

    let foreign_list_req = post_mcp_request(
        Some(grant_b.clone()),
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/list"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 201,
            "method": "tools/list",
            "params": {
                "cursor": list_cursor_a,
                "_meta": modern_meta()
            }
        }),
    );
    let (_s, _h, _r, foreign_list_body) =
        collect_wire_response(svc.clone().oneshot(foreign_list_req).await.unwrap()).await;
    assert_eq!(
        foreign_list_body["error"]["code"],
        json!(-32602),
        "foreign tools/list cursor must fail with InvalidParams: {foreign_list_body}"
    );
    assert!(foreign_list_body.get("result").is_none());

    // 2. Foreign `fm_get_model` cursor rejected with closed `invalid_cursor` error branch.
    let expected_ref = serde_json::to_value(sample_live_ref()).unwrap();
    let (_s, _h, _r, p1_a) = call_modern_tool(
        &svc,
        grant_a,
        json!(202),
        "fm_get_model",
        json!({ "expected": expected_ref, "limit": 1 }),
    )
    .await;
    let model_cursor_a = p1_a["result"]["structuredContent"]["next_cursor"]
        .as_str()
        .expect("grant A model cursor")
        .to_string();

    let (status, _h, _r, foreign_model_body) = call_modern_tool(
        &svc,
        grant_b,
        json!(203),
        "fm_get_model",
        json!({ "expected": expected_ref, "cursor": model_cursor_a, "limit": 1 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(foreign_model_body["result"]["isError"], json!(true));
    assert_eq!(
        foreign_model_body["result"]["structuredContent"]["error"]["code"],
        json!("invalid_cursor")
    );
    assert_eq!(
        foreign_model_body["result"]["structuredContent"]["error"]["next_action"],
        json!("restart_pagination")
    );
    assert!(foreign_model_body["result"]["structuredContent"]
        .get("data")
        .is_none());

    // 3. Narrow grant without `model.summary` receives HTTP 403 Forbidden with zero data.
    let (status, _h, raw, forbidden_body) = call_modern_tool(
        &svc,
        grant_narrow,
        json!(204),
        "fm_get_model",
        json!({ "expected": expected_ref }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "missing scope must return 403: {forbidden_body}");
    assert_eq!(forbidden_body, json!({ "error": "forbidden" }));
    assert!(!String::from_utf8_lossy(&raw).contains("obj-01"));
}

/// Per-grant (`2`) and per-process (`8`) concurrency limits hold permits across the
/// full request lifetime, reject excess with HTTP `429` + `Retry-After: 1`, and release
/// cleanly upon both normal completion and mid-flight cancellation (future drop).
#[tokio::test]
async fn concurrency_limits_return_429_and_release_on_cancel() {
    let observer = Arc::new(FakeObserver::new());
    let tool_service = Arc::new(ObserverToolService::new(observer.clone()));
    // Uses default pilot limits: 2 per grant, 8 per process.
    let svc = build_transport(WireProfile::Modern2026, tool_service);

    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    observer.set_gate(Some(Arc::clone(&started)), Some(Arc::clone(&release)));

    let grant_a = make_read_ctx("grant-conc-a", "codex-a", "req-ca-1", all_permissions());
    let grant_b = make_read_ctx("grant-conc-b", "codex-b", "req-cb-1", all_permissions());

    // Saturate grant A with 2 concurrent in-flight requests.
    let svc1 = svc.clone();
    let ga1 = grant_a.clone();
    let mut h1 = tokio::spawn(async move {
        call_modern_tool(&svc1, ga1, json!(1), "fm_get_session", json!({})).await
    });
    started.notified().await;

    let svc2 = svc.clone();
    let ga2 = grant_a.clone();
    let h2 = tokio::spawn(async move {
        call_modern_tool(&svc2, ga2, json!(2), "fm_get_session", json!({})).await
    });
    started.notified().await;

    let calls_before_429 = observer.read_calls.load(Ordering::SeqCst);
    assert_eq!(calls_before_429, 2);

    // 3rd concurrent request for grant A must immediately fail with HTTP 429 + Retry-After: 1
    // without ever invoking Observer::read.
    let (status, headers, _raw, body_429) =
        call_modern_tool(&svc, grant_a.clone(), json!(3), "fm_get_session", json!({})).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "body: {body_429}");
    assert_eq!(
        headers
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok()),
        Some("1")
    );
    assert_eq!(observer.read_calls.load(Ordering::SeqCst), calls_before_429);

    // Cancel (abort) task h1 mid-flight -> its ConcurrencyPermit MUST drop cleanly!
    h1.abort();
    let _ = (&mut h1).await;
    // Allow aborted task teardown to complete on the runtime.
    tokio::task::yield_now().await;

    // Now unblock observer gate and verify grant A can acquire the freed slot & finish cleanly,
    // and grant B succeeds concurrently.
    observer.set_gate(None, None);
    release.notify_waiters();
    let (s2, _, _, _) = h2.await.expect("join h2");
    assert_eq!(s2, StatusCode::OK);

    let (sa_after, _, _, _) =
        call_modern_tool(&svc, grant_a.clone(), json!(4), "fm_get_session", json!({})).await;
    assert_eq!(sa_after, StatusCode::OK);
    let (sb_after, _, _, _) =
        call_modern_tool(&svc, grant_b, json!(5), "fm_get_session", json!({})).await;
    assert_eq!(sb_after, StatusCode::OK);

    // Now test the process-wide limit (8): 4 grants x 2 concurrent requests each = 8 in-flight.
    let proc_started = Arc::new(Notify::new());
    let proc_release = Arc::new(Notify::new());
    observer.set_gate(
        Some(Arc::clone(&proc_started)),
        Some(Arc::clone(&proc_release)),
    );

    let mut handles = Vec::new();
    for g_idx in 0..4 {
        for r_idx in 0..2 {
            let svc_i = svc.clone();
            let ctx_i = make_read_ctx(
                &format!("grant-proc-{g_idx}"),
                "codex-proc",
                &format!("req-p-{g_idx}-{r_idx}"),
                all_permissions(),
            );
            handles.push(tokio::spawn(async move {
                call_modern_tool(&svc_i, ctx_i, json!(10 + g_idx * 2 + r_idx), "fm_get_session", json!({})).await
            }));
            proc_started.notified().await;
        }
    }

    // 9th concurrent request from a brand-new 5th grant hits the process cap (8) -> HTTP 429.
    let grant_fifth = make_read_ctx("grant-proc-4", "codex-proc", "req-p-9", all_permissions());
    let (status_9th, headers_9th, _raw, body_9th) = call_modern_tool(
        &svc,
        grant_fifth.clone(),
        json!(99),
        "fm_get_session",
        json!({}),
    )
    .await;
    assert_eq!(
        status_9th,
        StatusCode::TOO_MANY_REQUESTS,
        "9th process-wide concurrent request must return 429: {body_9th}"
    );
    assert_eq!(
        headers_9th
            .get(header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok()),
        Some("1")
    );

    // Release all 8 -> all complete 200 OK, and the 5th grant immediately succeeds afterward.
    observer.set_gate(None, None);
    proc_release.notify_waiters();
    for h in handles {
        let (st, _, _, _) = h.await.expect("join process worker");
        assert_eq!(st, StatusCode::OK);
    }
    let (status_after, _, _, _) =
        call_modern_tool(&svc, grant_fifth, json!(100), "fm_get_session", json!({})).await;
    assert_eq!(status_after, StatusCode::OK);
}

/// Enforces the observer request+serialization timeout: cancels the slow `Observer::read`
/// future, returns a schema-valid `observation_busy` error envelope, releases concurrency
/// permits, and still overrides with HTTP 401 if the grant was revoked before timeout return.
#[tokio::test]
async fn request_timeout_cancels_slow_observer() {
    let observer = Arc::new(FakeObserver::new());
    let tool_service = Arc::new(ObserverToolService::new(observer.clone()));
    let is_active = Arc::new(AtomicBool::new(true));
    let active_flag = Arc::clone(&is_active);
    let liveness: GrantLivenessCheck =
        Arc::new(move |_gid| active_flag.load(Ordering::SeqCst));

    let svc = build_transport_with_config(
        WireProfile::Modern2026,
        tool_service,
        McpTransportConfig {
            max_concurrent_per_grant: 1,
            max_concurrent_per_process: 2,
            request_timeout: Duration::from_millis(80),
            grant_liveness: Some(liveness),
        },
    );

    let ctx = make_read_ctx("grant-to", "codex-to", "req-to-1", all_permissions());

    // Fetch live schema for fm_get_session while observer is unblocked.
    let list_req = post_mcp_request(
        Some(ctx.clone()),
        &[
            ("MCP-Protocol-Version", MCP_PROTOCOL_VERSION_2026_07_28),
            ("Mcp-Method", "tools/list"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": { "_meta": modern_meta() }
        }),
    );
    let (_s, _h, _r, list_json) =
        collect_wire_response(svc.clone().oneshot(list_req).await.unwrap()).await;
    let session_schema = list_json["result"]["tools"][0]["outputSchema"]
        .as_object()
        .expect("session outputSchema object")
        .clone();

    // 1. Block observer indefinitely -> timeout triggers, cancels future, returns observation_busy.
    let never_release = Arc::new(Notify::new());
    observer.set_gate(None, Some(Arc::clone(&never_release)));

    let started = Instant::now();
    let (status, _h, _r, body) =
        call_modern_tool(&svc, ctx.clone(), json!(10), "fm_get_session", json!({})).await;
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "configured 80ms timeout must trigger promptly"
    );
    assert_eq!(status, StatusCode::OK, "timeout tools/call: {body}");
    assert_eq!(body["result"]["isError"], json!(true));
    assert_eq!(
        body["result"]["structuredContent"]["error"]["code"],
        json!("observation_busy")
    );
    assert_eq!(
        body["result"]["structuredContent"]["error"]["retryable"],
        json!(true)
    );
    assert_eq!(
        body["result"]["structuredContent"]["error"]["retry_after_ms"],
        json!(1000)
    );
    validate_against_schema(&session_schema, &body["result"]["structuredContent"])
        .expect("timeout observation_busy matches live outputSchema");
    if observer.dropped_reads.load(Ordering::SeqCst) == 0 {
        tokio::time::timeout(Duration::from_secs(2), observer.dropped_notify.notified())
            .await
            .expect("timed-out Observer::read future must be cancelled/dropped");
    }
    assert_eq!(
        observer.dropped_reads.load(Ordering::SeqCst),
        1,
        "timed-out Observer::read future must be cancelled/dropped"
    );

    // Concurrency limit is 1/grant: verify the timed-out permit was released cleanly!
    observer.set_gate(None, None);
    let (status_ok, _h, _r, body_ok) =
        call_modern_tool(&svc, ctx.clone(), json!(11), "fm_get_session", json!({})).await;
    assert_eq!(status_ok, StatusCode::OK, "permit freed after timeout: {body_ok}");
    assert_eq!(body_ok["result"]["isError"], json!(false));

    // 2. If grant is revoked while blocked and timing out -> post-serialization liveness
    //    check overrides observation_busy with HTTP 401 Unauthorized.
    let gate_started = Arc::new(Notify::new());
    let gate_never = Arc::new(Notify::new());
    observer.set_gate(Some(Arc::clone(&gate_started)), Some(Arc::clone(&gate_never)));

    let svc_rev = svc.clone();
    let ctx_rev = ctx.clone();
    let handle = tokio::spawn(async move {
        call_modern_tool(&svc_rev, ctx_rev, json!(12), "fm_get_session", json!({})).await
    });
    gate_started.notified().await;
    is_active.store(false, Ordering::SeqCst);

    let (status_rev, _h, _r, body_rev) = handle.await.expect("join revoked timeout");
    assert_eq!(
        status_rev,
        StatusCode::UNAUTHORIZED,
        "revocation during timeout must return 401, never 200 observation_busy: {body_rev}"
    );
    assert_eq!(body_rev, json!({ "error": "unauthorized" }));
}
