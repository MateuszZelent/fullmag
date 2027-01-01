use fullmag_application::agent_control::{
    AllowedSiParameter, Availability, DecimalU64, DiagnosticEntry, DiagnosticSeverity,
    DiagnosticsPage, ExecutedExecutionTier, ExecutionEvidence, ExecutionFallbackRecord,
    ExecutionSummary, ExecutionTier, FiniteF64, GrantId, GrantProfile, GrantView, LiveRef,
    ModelMaterialSummary, ModelObjectSummary, ModelSummary, Observation, ObservationData,
    ObservationSource, Observer, ObserverPermission, OperationAvailability, PerformanceSummary,
    Principal, PrincipalId, QualificationStatus, QualificationSummary, QuantityValueStatus,
    RateMeasurement, ReadContext, ReadError, ReadFuture, ReadQuery, RequestedExecutionTier,
    ResolvedExecutionTier, ResultsSummary, SafeParamValue, ScalarObservation, ScalarQuantityEntry,
    ScriptDiskState, ScriptDivergenceReason, ScriptMetadata, ScriptSceneSyncState,
    ScriptSourceKind, SessionActiveLaneSummary, SessionPin, SessionSourceAvailability,
    SessionSummary, SiParameterValue, SolverStageSummary, StageMetric, StageMetricName,
    StageResultRef, StageStopReasonCode, StageTimingsMs, StepRange, WarningCode,
    OBSERVER_AUDIENCE,
};
use fullmag_mcp::{
    catalog_for, encode_error, encode_result, measure_call_tool_wire_bytes, parse_tool_query,
    validate_against_schema, ListCursorStore, ObserverToolService, RequestId, ToolCallContext,
    ToolDescriptor, ToolService, ToolServiceError, WireError, MAX_RESPONSE_WIRE_BYTES,
    OBSERVER_SCHEMA_VERSION,
};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

const EXPECTED_TOOLS: [&str; 8] = [
    "fm_get_session",
    "fm_get_model",
    "fm_get_script",
    "fm_get_execution",
    "fm_get_solver_status",
    "fm_get_performance",
    "fm_get_diagnostics",
    "fm_get_results",
];

fn full_grant(grant_id: &str, policy_revision: u64) -> GrantView {
    GrantView {
        grant_id: GrantId::parse(grant_id).expect("grant id"),
        principal: Principal::new(
            PrincipalId::parse("operator-local").expect("principal"),
            OBSERVER_AUDIENCE,
        )
        .expect("principal"),
        profile: GrantProfile::ObserverV1,
        policy_revision: DecimalU64::new(policy_revision),
        permissions: ObserverPermission::ALL.into_iter().collect(),
        session_pin: SessionPin {
            api_instance_id: "api-a".into(),
            session_id: "s-12".into(),
            session_epoch: "sci-a".into(),
            request_scope_epoch: "ctx-a:4".into(),
        },
    }
}

fn sample_live_ref() -> LiveRef {
    LiveRef {
        api_instance_id: "api-a".into(),
        session_id: "s-12".into(),
        session_epoch: "sci-a".into(),
        request_scope_epoch: "ctx-a:4".into(),
        scene_revision: Some(DecimalU64::new(27)),
        script_revision: None,
        run_id: Some("r-5".into()),
        attempt_id: Some("a-2".into()),
        ownership_epoch: Some(DecimalU64::new(3)),
    }
}

fn find_tool<'a>(tools: &'a [ToolDescriptor], name: &str) -> &'a ToolDescriptor {
    tools
        .iter()
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("tool {name} missing from catalog"))
}

fn assert_schema_closed_and_self_contained(
    node: &Value,
    defs: Option<&Map<String, Value>>,
    path: &str,
) {
    let Some(obj) = node.as_object() else {
        return;
    };
    if let Some(ref_str) = obj.get("$ref").and_then(Value::as_str) {
        let target = ref_str.strip_prefix("#/$defs/").unwrap_or_else(|| {
            panic!("external or non-local $ref forbidden at {path}: {ref_str}")
        });
        let defs_map = defs.unwrap_or_else(|| panic!("$ref {ref_str} used without $defs at {path}"));
        assert!(
            defs_map.contains_key(target),
            "dangling local $ref {ref_str} at {path}"
        );
    }

    let is_object_schema = match obj.get("type") {
        Some(Value::String(s)) => s == "object",
        Some(Value::Array(arr)) => arr.iter().any(|v| v.as_str() == Some("object")),
        _ => false,
    };
    if is_object_schema {
        assert_eq!(
            obj.get("additionalProperties"),
            Some(&Value::Bool(false)),
            "object schema at {path} must declare additionalProperties: false"
        );
    }

    for (k, v) in obj {
        if k == "$defs" || k == "properties" || k == "patternProperties" {
            if let Some(sub) = v.as_object() {
                for (sk, sv) in sub {
                    assert_schema_closed_and_self_contained(sv, defs, &format!("{path}.{k}.{sk}"));
                }
            }
        } else if matches!(k.as_str(), "oneOf" | "anyOf" | "allOf") {
            if let Some(arr) = v.as_array() {
                for (idx, sv) in arr.iter().enumerate() {
                    assert_schema_closed_and_self_contained(
                        sv,
                        defs,
                        &format!("{path}.{k}[{idx}]"),
                    );
                }
            }
        } else if matches!(k.as_str(), "items" | "not") {
            assert_schema_closed_and_self_contained(v, defs, &format!("{path}.{k}"));
        }
    }
}

fn sample_observation_for_tool(tool_name: &str) -> Observation {
    let ref_pin = sample_live_ref();
    let rev = DecimalU64::new(9_007_199_254_740_993);
    match tool_name {
        "fm_get_session" => Observation {
            ref_pin,
            source: ObservationSource::LiveSession,
            revision: rev,
            availability: Availability::Available,
            data: Some(ObservationData::Session(SessionSummary {
                session_status: "running".into(),
                runtime_status: "active".into(),
                connectivity_status: "connected".into(),
                active_stage_id: Some("relax-1".into()),
                stage_ids: vec!["relax-1".into()],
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
                catalog_version: OBSERVER_SCHEMA_VERSION.into(),
                active_lane: SessionActiveLaneSummary {
                    authored_backend: "fem".into(),
                    requested_backend: "fem".into(),
                    resolved_backend: Some("fem".into()),
                    operations: BTreeMap::from([(
                        "relax".into(),
                        OperationAvailability {
                            available: true,
                            reason_code: None,
                        },
                    )]),
                },
            })),
            warnings: vec![],
            truncated: false,
            next_cursor: None,
        },
        "fm_get_model" => Observation {
            ref_pin,
            source: ObservationSource::SceneDocument,
            revision: rev,
            availability: Availability::Available,
            data: Some(ObservationData::Model(ModelSummary {
                total_objects: DecimalU64::new(1),
                objects: vec![ModelObjectSummary {
                    object_id: "obj-permalloy-1".into(),
                    role: "magnetic_body".into(),
                    geometry_kind: "box".into(),
                    material_ref: Some(ModelMaterialSummary {
                        material_id: "mat-py".into(),
                        material_class: "ferromagnet".into(),
                        si_parameters: BTreeMap::from([
                            (
                                AllowedSiParameter::Ms,
                                SiParameterValue {
                                    value: FiniteF64::new(8.0e5).unwrap(),
                                    unit: "A/m".into(),
                                },
                            ),
                            (
                                AllowedSiParameter::Aex,
                                SiParameterValue {
                                    value: FiniteF64::new(1.3e-11).unwrap(),
                                    unit: "J/m".into(),
                                },
                            ),
                        ]),
                    }),
                    physics_modules: vec!["exchange".into(), "demag".into()],
                }],
            })),
            warnings: vec![],
            truncated: false,
            next_cursor: None,
        },
        "fm_get_script" => Observation {
            ref_pin,
            source: ObservationSource::AppliedScript,
            revision: rev,
            availability: Availability::Available,
            data: Some(ObservationData::Script(ScriptMetadata {
                source_kind: ScriptSourceKind::UserApplied,
                content_sha256: "a".repeat(64),
                script_revision: DecimalU64::new(5),
                linked_scene_revision: DecimalU64::new(26),
                current_scene_revision: Some(DecimalU64::new(27)),
                generated_scene_sha256: Some("b".repeat(64)),
                scene_sync_state: ScriptSceneSyncState::Diverged,
                divergence_reason: Some(ScriptDivergenceReason::SceneRevisionChanged),
                disk_state: ScriptDiskState::Unknown,
            })),
            warnings: vec![],
            truncated: false,
            next_cursor: None,
        },
        "fm_get_execution" => Observation {
            ref_pin,
            source: ObservationSource::ExecutionIdentity,
            revision: rev,
            availability: Availability::Partial,
            data: Some(ObservationData::Execution(ExecutionSummary {
                authored: Some(ExecutionTier {
                    backend: "fdm".into(),
                    discretization: "fdm".into(),
                    device: "auto".into(),
                    precision: "double".into(),
                    mode: "relax".into(),
                    intent_source: Some("scene.study.requested_execution".into()),
                }),
                requested: Some(RequestedExecutionTier {
                    backend: "fdm".into(),
                    discretization: "fdm".into(),
                    device: "gpu".into(),
                    precision: "double".into(),
                    mode: "relax".into(),
                    launcher_override: Some(true),
                }),
                resolved: Some(ResolvedExecutionTier {
                    backend: "fdm".into(),
                    discretization: "fdm".into(),
                    device: "gpu".into(),
                    precision: "double".into(),
                    mode: "relax".into(),
                    runtime_family: Some("cuda".into()),
                    engine_id: Some("fdm-cuda".into()),
                    worker_kind: Some("accepted_worker".into()),
                }),
                executed: Some(ExecutedExecutionTier {
                    backend: "fdm".into(),
                    discretization: "fdm".into(),
                    device: "gpu".into(),
                    precision: "double".into(),
                    mode: "relax".into(),
                    attempt_id: "a-2".into(),
                    device_identity: Some("gpu-0".into()),
                }),
                evidence: ExecutionEvidence {
                    worker_lifecycle_state: "running".into(),
                    solve_started_proof: true,
                    attempt_bound_proof: true,
                    proof_source: Some("accepted_live_observation".into()),
                    missing_evidence: vec![],
                },
                fallback: Some(ExecutionFallbackRecord {
                    occurred: false,
                    original_engine: "fdm-cuda".into(),
                    fallback_engine: "fdm-cuda".into(),
                    reason_code: "none".into(),
                }),
                qualification: QualificationSummary {
                    status: QualificationStatus::Unknown,
                    evidence_ref: None,
                },
            })),
            warnings: vec![WarningCode::ExecutionUnverified],
            truncated: false,
            next_cursor: None,
        },
        "fm_get_solver_status" => Observation {
            ref_pin,
            source: ObservationSource::StageExecution,
            revision: rev,
            availability: Availability::Available,
            data: Some(ObservationData::SolverStatus(SolverStageSummary {
                stage_id: "relax-1".into(),
                stage_kind: None,
                status: "completed".into(),
                step: None,
                solver_time_seconds: None,
                converged: false,
                reason: Some(StageStopReasonCode::MaxSteps),
                metric: Some(StageMetric::new(
                    StageMetricName::MaxTorqueApm,
                    FiniteF64::new(0.0007).unwrap(),
                    Some(FiniteF64::new(0.0001).unwrap()),
                )),
                time_to_tolerance_seconds: None,
                available_stage_ids: vec![],
            })),
            warnings: vec![],
            truncated: false,
            next_cursor: None,
        },
        "fm_get_performance" => Observation {
            ref_pin,
            source: ObservationSource::ProfilerWindow,
            revision: rev,
            availability: Availability::Available,
            data: Some(ObservationData::Performance(PerformanceSummary {
                profiler_enabled: true,
                window_id: Some("win-4".into()),
                window_revision: Some(DecimalU64::new(40)),
                window_step_range: Some(StepRange {
                    start_step: DecimalU64::new(100),
                    end_step: DecimalU64::new(200),
                }),
                solver_rate: Some(RateMeasurement {
                    value: FiniteF64::new(1250.5).unwrap(),
                    unit: "steps/s".into(),
                    source_revision: DecimalU64::new(40),
                    window_step_count: DecimalU64::new(100),
                    window_wall_time_ns: DecimalU64::new(80_000_000),
                    window_scope: "solver_closed_window".into(),
                }),
                end_to_end_rate: Some(RateMeasurement {
                    value: FiniteF64::new(1100.0).unwrap(),
                    unit: "steps/s".into(),
                    source_revision: DecimalU64::new(40),
                    window_step_count: DecimalU64::new(100),
                    window_wall_time_ns: DecimalU64::new(90_909_090),
                    window_scope: "end_to_end_window".into(),
                }),
                publish_rate: Some(RateMeasurement {
                    value: FiniteF64::new(20.0).unwrap(),
                    unit: "steps/s".into(),
                    source_revision: DecimalU64::new(41),
                    window_step_count: DecimalU64::new(2),
                    window_wall_time_ns: DecimalU64::new(100_000_000),
                    window_scope: "publish_window".into(),
                }),
                stage_timings_ms: Some(StageTimingsMs {
                    total_step_ms: Some(FiniteF64::new(0.8).unwrap()),
                    exchange_ms: Some(FiniteF64::new(0.1).unwrap()),
                    demag_ms: Some(FiniteF64::new(0.5).unwrap()),
                    local_fields_ms: Some(FiniteF64::new(0.05).unwrap()),
                    integrator_ms: Some(FiniteF64::new(0.1).unwrap()),
                    publish_ms: Some(FiniteF64::new(0.05).unwrap()),
                }),
            })),
            warnings: vec![],
            truncated: false,
            next_cursor: None,
        },
        "fm_get_diagnostics" => Observation {
            ref_pin,
            source: ObservationSource::SessionDiagnostics,
            revision: rev,
            availability: Availability::Available,
            data: Some(ObservationData::Diagnostics(DiagnosticsPage {
                scanned_records: 12,
                unclassified_count: 1,
                entries: vec![DiagnosticEntry {
                    code: "solver_step_limit_reached".into(),
                    category: "solver".into(),
                    severity: DiagnosticSeverity::Warning,
                    step: Some(DecimalU64::new(5000)),
                    safe_params: BTreeMap::from([(
                        "max_steps".into(),
                        SafeParamValue::Uint(DecimalU64::new(5000)),
                    )]),
                }],
            })),
            warnings: vec![],
            truncated: false,
            next_cursor: None,
        },
        "fm_get_results" => Observation {
            ref_pin,
            source: ObservationSource::ScalarAndStageResults,
            revision: rev,
            availability: Availability::Available,
            data: Some(ObservationData::Results(ResultsSummary {
                stage_id: Some("relax-1".into()),
                latest_scalar: Some(ScalarObservation {
                    run_id: "r-5".into(),
                    attempt_id: Some("a-2".into()),
                    ownership_epoch: Some(DecimalU64::new(3)),
                    step: DecimalU64::new(5000),
                    time_seconds: Some(FiniteF64::new(1.0e-9).unwrap()),
                    scalar_revision: DecimalU64::new(77),
                    quantities: vec![
                        ScalarQuantityEntry {
                            quantity_id: "mx_mean".into(),
                            unit: "1".into(),
                            status: QuantityValueStatus::Verified,
                            value: Some(FiniteF64::new(0.0).unwrap()),
                        },
                        ScalarQuantityEntry {
                            quantity_id: "e_dmi".into(),
                            unit: "J".into(),
                            status: QuantityValueStatus::Missing,
                            value: None,
                        },
                    ],
                }),
                stage_result_refs: vec![StageResultRef {
                    ref_id: "res-stage-1".into(),
                    stage_id: "relax-1".into(),
                    kind: "final_magnetization".into(),
                    content_sha256: Some("c".repeat(64)),
                    availability: Availability::Available,
                }],
            })),
            warnings: vec![],
            truncated: false,
            next_cursor: None,
        },
        other => panic!("unexpected tool {other}"),
    }
}

#[test]
fn observer_catalog_is_exact() {
    let grant = full_grant("grant-full", 1);
    let tools = catalog_for(&grant);
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, EXPECTED_TOOLS, "catalog must expose exact 8 tools in order");

    for tool in &tools {
        assert!(tool.read_only_hint, "{} must set readOnlyHint=true", tool.name);
        assert!(!tool.destructive_hint, "{} must set destructiveHint=false", tool.name);
        assert!(tool.idempotent_hint, "{} must set idempotentHint=true", tool.name);
        assert!(!tool.open_world_hint, "{} must set openWorldHint=false", tool.name);

        let input_val = Value::Object(tool.input_schema.clone());
        let input_defs = tool.input_schema.get("$defs").and_then(Value::as_object);
        assert_schema_closed_and_self_contained(
            &input_val,
            input_defs,
            &format!("{}.inputSchema", tool.name),
        );

        let output_schema = tool
            .output_schema
            .as_ref()
            .unwrap_or_else(|| panic!("{} must define outputSchema", tool.name));
        let output_val = Value::Object(output_schema.clone());
        let output_defs = output_schema.get("$defs").and_then(Value::as_object);
        assert_schema_closed_and_self_contained(
            &output_val,
            output_defs,
            &format!("{}.outputSchema", tool.name),
        );
    }

    // Narrowed grant filters catalog deterministically while keeping order.
    let mut narrow = full_grant("grant-narrow", 1);
    narrow.permissions = BTreeSet::from([
        ObserverPermission::SessionRead,
        ObserverPermission::ExecutionRead,
        ObserverPermission::SolverRead,
    ]);
    let narrow_names: Vec<String> = catalog_for(&narrow)
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(
        narrow_names,
        vec!["fm_get_session", "fm_get_execution", "fm_get_solver_status"]
    );

    // Unknown arguments are rejected before observer dispatch.
    let mut bad_args = Map::new();
    bad_args.insert("unknown_field".into(), json!(true));
    assert!(
        parse_tool_query(&grant, "fm_get_session", &bad_args).is_err(),
        "unknown field on fm_get_session must be rejected"
    );

    // Byte-budgeted deterministic pagination with grant/policy_revision-bound random cursors.
    let store = ListCursorStore::new(Duration::from_secs(60), 32);
    let now = Instant::now();
    let rpc_id = json!("list-1");
    // Force multi-page pagination with a 16 KiB wire budget (larger than any single
    // self-contained tool schema, well below all 8 tools combined).
    let page_budget = 16 * 1024;
    let mut collected_names = Vec::new();
    let mut cursor: Option<String> = None;
    let mut first_cursor_seen: Option<String> = None;
    for _ in 0..16 {
        let (page, next) = store
            .paginate_for_grant(&grant, &rpc_id, cursor.as_deref(), page_budget, now)
            .expect("pagination page must succeed");
        assert!(!page.is_empty(), "pagination must make forward progress");
        collected_names.extend(page.into_iter().map(|t| t.name));
        if first_cursor_seen.is_none() {
            first_cursor_seen = next.clone();
        }
        if let Some(ref c) = next {
            assert!(c.len() <= 128, "cursor must fit in 128 chars");
            assert!(c.is_ascii(), "cursor must be ASCII");
        }
        cursor = next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(collected_names, EXPECTED_TOOLS);
    let issued_cursor = first_cursor_seen.expect("16 KiB budget must paginate 8 schemas");

    // Tiny budget smaller than 1 tool schema must fail with result_too_large (never empty page).
    assert_eq!(
        store.paginate_for_grant(&grant, &rpc_id, None, 1024, now).unwrap_err(),
        ToolServiceError::InvalidParams("result_too_large".into())
    );

    // Production 64 KiB budget paginates cleanly through all 8 tools.
    let mut full_names = Vec::new();
    let mut full_cursor: Option<String> = None;
    for _ in 0..16 {
        let (page, next) = store
            .paginate_for_grant(
                &grant,
                &rpc_id,
                full_cursor.as_deref(),
                MAX_RESPONSE_WIRE_BYTES,
                now,
            )
            .expect("64 KiB catalog pagination must succeed");
        assert!(!page.is_empty());
        full_names.extend(page.into_iter().map(|t| t.name));
        full_cursor = next;
        if full_cursor.is_none() {
            break;
        }
    }
    assert_eq!(full_names, EXPECTED_TOOLS);

    // Foreign grant cannot redeem cursor.
    let foreign = full_grant("grant-other", 1);
    assert!(
        store
            .paginate_for_grant(&foreign, &rpc_id, Some(&issued_cursor), page_budget, now)
            .is_err(),
        "foreign grant must not redeem cursor"
    );

    // Policy revision change invalidates cursor.
    let bumped = full_grant("grant-full", 2);
    assert!(
        store
            .paginate_for_grant(&bumped, &rpc_id, Some(&issued_cursor), page_budget, now)
            .is_err(),
        "policy_revision bump must invalidate cursor"
    );

    // Expired cursor is rejected.
    let after_ttl = now + Duration::from_secs(61);
    assert!(
        store
            .paginate_for_grant(&grant, &rpc_id, Some(&issued_cursor), page_budget, after_ttl)
            .is_err(),
        "expired cursor must be rejected"
    );
}

#[test]
fn decimal_identity_roundtrip() {
    let grant = full_grant("grant-dec", 1);
    let tools = catalog_for(&grant);
    let solver_tool = find_tool(&tools, "fm_get_solver_status");
    let solver_output_schema = solver_tool.output_schema.as_ref().expect("output schema");

    // 1. Validate the exact synthetic spec §6 fixture directly against outputSchema.
    let fixture_raw = include_str!("fixtures/observer-v1/solver_status_max_steps.json");
    let fixture_val: Value = serde_json::from_str(fixture_raw).expect("valid fixture json");
    validate_against_schema(solver_output_schema, &fixture_val)
        .expect("spec §6 synthetic fixture must validate against fm_get_solver_status outputSchema");

    // 2. Encode the matching Observation and verify exact equality with fixture (including 2^53+1).
    let obs = sample_observation_for_tool("fm_get_solver_status");
    let reply = encode_result(RequestId::Number(1), "req-71", obs).expect("encode solver status");
    assert!(!reply.is_error);
    assert_eq!(reply.structured_content, fixture_val);
    let text_parsed: Value =
        serde_json::from_str(&reply.text_json).expect("TextContent must parse as JSON");
    assert_eq!(text_parsed, reply.structured_content);

    // 3. Round-trip u64::MAX and 2^53+1 plus Polish UTF-8 & escaped characters in request_id.
    let mut max_obs = sample_observation_for_tool("fm_get_solver_status");
    max_obs.revision = DecimalU64::MAX;
    max_obs.ref_pin.scene_revision = Some(DecimalU64::new(9_007_199_254_740_993));
    max_obs.ref_pin.ownership_epoch = Some(DecimalU64::MAX);
    let tricky_req_id = "req-żółć-\"quoted\"\\slash";
    let max_reply = encode_result(
        RequestId::String("rpc-żółć-1".into()),
        tricky_req_id,
        max_obs,
    )
    .expect("encode u64::MAX and Polish UTF-8");
    assert_eq!(max_reply.structured_content["revision"], "18446744073709551615");
    assert_eq!(
        max_reply.structured_content["ref"]["scene_revision"],
        "9007199254740993"
    );
    assert_eq!(
        max_reply.structured_content["ref"]["ownership_epoch"],
        "18446744073709551615"
    );
    assert_eq!(max_reply.structured_content["request_id"], tricky_req_id);
    validate_against_schema(solver_output_schema, &max_reply.structured_content)
        .expect("u64::MAX reply must satisfy outputSchema");

    // 4. Reject out-of-range u64, leading zeros, JSON number, unknown fields, oversized IDs.
    for bad_rev in [
        json!("18446744073709551616"),
        json!("-1"),
        json!("01"),
        json!(9_007_199_254_740_993_u64),
    ] {
        let mut args = Map::new();
        args.insert(
            "expected".into(),
            json!({
                "api_instance_id": "api-a",
                "session_id": "s-12",
                "session_epoch": "sci-a",
                "request_scope_epoch": "ctx-a:4",
                "scene_revision": bad_rev,
                "script_revision": null,
                "run_id": null,
                "attempt_id": null,
                "ownership_epoch": null
            }),
        );
        assert!(
            parse_tool_query(&grant, "fm_get_script", &args).is_err(),
            "must reject invalid decimal revision {bad_rev}"
        );
    }

    // Reject unknown field inside LiveRef.
    let mut extra_ref_args = Map::new();
    extra_ref_args.insert(
        "expected".into(),
        json!({
            "api_instance_id": "api-a",
            "session_id": "s-12",
            "session_epoch": "sci-a",
            "request_scope_epoch": "ctx-a:4",
            "scene_revision": "1",
            "script_revision": null,
            "run_id": null,
            "attempt_id": null,
            "ownership_epoch": null,
            "injected": "nope"
        }),
    );
    assert!(parse_tool_query(&grant, "fm_get_script", &extra_ref_args).is_err());

    // Reject oversized RPC string id (>128 bytes) and domain id (>256 bytes).
    let long_rpc_id = RequestId::String("x".repeat(129));
    assert!(matches!(
        encode_result(
            long_rpc_id,
            "req-1",
            sample_observation_for_tool("fm_get_session")
        ),
        Err(WireError::InvalidRequestId(_))
    ));
    let long_req_id = "r".repeat(257);
    assert!(matches!(
        encode_result(
            RequestId::Number(1),
            &long_req_id,
            sample_observation_for_tool("fm_get_session")
        ),
        Err(WireError::InvalidDomainIdentifier(_))
    ));
}

#[test]
fn failed_data_matches_error_schema() {
    let grant = full_grant("grant-err", 1);
    let tools = catalog_for(&grant);
    assert_eq!(tools.len(), 8);

    // 1. Validate ONE valid response and ONE error response for EACH of the 8 tools.
    for tool in &tools {
        let output_schema = tool.output_schema.as_ref().expect("output schema");

        let valid_obs = sample_observation_for_tool(&tool.name);
        let valid_reply =
            encode_result(RequestId::Number(1), "req-valid", valid_obs).expect("valid encode");
        assert!(!valid_reply.is_error);
        validate_against_schema(output_schema, &valid_reply.structured_content).unwrap_or_else(
            |err| panic!("valid reply for {} failed outputSchema: {err}", tool.name),
        );
        let valid_text: Value = serde_json::from_str(&valid_reply.text_json).expect("valid json");
        assert_eq!(valid_text, valid_reply.structured_content);

        let err_reply = encode_error(
            RequestId::Number(2),
            "req-err",
            &ReadError::RevisionConflict,
        )
        .expect("error encode");
        assert!(err_reply.is_error, "domain error must set isError=true");
        validate_against_schema(output_schema, &err_reply.structured_content).unwrap_or_else(
            |err| panic!("error reply for {} failed outputSchema: {err}", tool.name),
        );
        let err_text: Value = serde_json::from_str(&err_reply.text_json).expect("error json");
        assert_eq!(err_text, err_reply.structured_content);
        assert!(
            err_reply.structured_content.get("ref").is_none()
                && err_reply.structured_content.get("data").is_none(),
            "error envelope must carry zero foreign session/data context"
        );
    }

    // 2. Validate ALL 12 spec domain errors against outputSchema.
    let all_errors = [
        ReadError::ScopeStale,
        ReadError::InstanceChanged,
        ReadError::RevisionConflict,
        ReadError::RunChanged,
        ReadError::AttemptChanged,
        ReadError::StageRequired,
        ReadError::InvalidFilter,
        ReadError::InvalidCursor,
        ReadError::ObservationBusy {
            retry_after_ms: Some(250),
        },
        ReadError::AdmissionClosed {
            retry_after_ms: Some(500),
        },
        ReadError::ResultTooLarge,
        ReadError::IntegrityMismatch {
            diagnostic_id: "diag-99".into(),
        },
    ];
    let session_schema = find_tool(&tools, "fm_get_session")
        .output_schema
        .as_ref()
        .unwrap();
    for err in &all_errors {
        let reply = encode_error(RequestId::String("e-1".into()), "req-e", err)
            .expect("all domain errors must encode");
        assert!(reply.is_error);
        validate_against_schema(session_schema, &reply.structured_content)
            .unwrap_or_else(|msg| panic!("error {:?} failed schema: {msg}", err));
        assert_eq!(reply.structured_content["schema"], OBSERVER_SCHEMA_VERSION);
        assert_eq!(reply.structured_content["error"]["code"], err.code());
        assert_eq!(
            reply.structured_content["error"]["retryable"],
            err.retryable()
        );
        assert_eq!(
            reply.structured_content["error"]["next_action"],
            err.next_action()
        );
    }

    // 3. Reject inconsistent Observation availability/data pairs.
    let mut bad_unavailable = sample_observation_for_tool("fm_get_model");
    bad_unavailable.availability = Availability::Unavailable;
    assert!(matches!(
        encode_result(RequestId::Number(1), "req-bad", bad_unavailable),
        Err(WireError::InvalidObservationState(_))
    ));

    let empty_warning_unavailable = Observation::unavailable(
        sample_live_ref(),
        ObservationSource::SceneDocument,
        DecimalU64::new(1),
        vec![],
    );
    assert!(matches!(
        encode_result(RequestId::Number(1), "req-bad", empty_warning_unavailable),
        Err(WireError::InvalidObservationState(_))
    ));

    let good_unavailable = Observation::unavailable(
        sample_live_ref(),
        ObservationSource::SceneDocument,
        DecimalU64::new(1),
        vec![WarningCode::SceneNotLoaded],
    );
    let unavail_reply = encode_result(RequestId::Number(1), "req-unavail", good_unavailable)
        .expect("unavailable with warning must encode");
    assert!(!unavail_reply.is_error);
    assert_eq!(unavail_reply.structured_content["availability"], "unavailable");
    assert!(unavail_reply.structured_content["data"].is_null());
    let model_schema = find_tool(&tools, "fm_get_model")
        .output_schema
        .as_ref()
        .unwrap();
    validate_against_schema(model_schema, &unavail_reply.structured_content)
        .expect("unavailable model reply must satisfy outputSchema");
}

#[tokio::test]
async fn wire_budget_includes_text_copy() {
    // Construct a fm_get_model Observation whose payload size we can tune to the exact
    // byte across 65 535, 65 536, and 65 537 total JSON-RPC UTF-8 wire bytes, including
    // Polish UTF-8 characters and characters requiring JSON string escaping (`"`, `\`).
    fn build_model_obs_with_padding(entry_count: usize, tail_pad: &str) -> Observation {
        let mut objects = Vec::with_capacity(entry_count);
        for i in 0..entry_count {
            let mut modules = vec!["exchange".to_owned(), "demag".to_owned()];
            for m_idx in 0..10 {
                // Multi-byte Polish UTF-8 + escaped quotes/backslashes to verify
                // TextContent double-escaping is counted in the wire byte budget.
                modules.push(format!(
                    "mod-żółć-\"q\"\\{i:02}-{m_idx:02}-{}",
                    "x".repeat(140)
                ));
            }
            if i + 1 == entry_count && !tail_pad.is_empty() {
                modules.push(tail_pad.to_owned());
            }
            objects.push(ModelObjectSummary {
                object_id: format!("obj-{i:04}-{}", "p".repeat(200)),
                role: "magnetic_body".into(),
                geometry_kind: "box".into(),
                material_ref: Some(ModelMaterialSummary {
                    material_id: format!("mat-{i:04}-{}", "m".repeat(200)),
                    material_class: "ferromagnet".into(),
                    si_parameters: BTreeMap::from([
                        (
                            AllowedSiParameter::Ms,
                            SiParameterValue {
                                value: FiniteF64::new(8.0e5).unwrap(),
                                unit: "A/m".into(),
                            },
                        ),
                        (
                            AllowedSiParameter::Aex,
                            SiParameterValue {
                                value: FiniteF64::new(1.3e-11).unwrap(),
                                unit: "J/m".into(),
                            },
                        ),
                        (
                            AllowedSiParameter::Ku1,
                            SiParameterValue {
                                value: FiniteF64::new(5.0e4).unwrap(),
                                unit: "J/m^3".into(),
                            },
                        ),
                        (
                            AllowedSiParameter::Dind,
                            SiParameterValue {
                                value: FiniteF64::new(1.5e-3).unwrap(),
                                unit: "J/m^2".into(),
                            },
                        ),
                    ]),
                }),
                physics_modules: modules,
            });
        }
        Observation {
            ref_pin: sample_live_ref(),
            source: ObservationSource::SceneDocument,
            revision: DecimalU64::new(99),
            availability: Availability::Available,
            data: Some(ObservationData::Model(ModelSummary {
                total_objects: DecimalU64::new(entry_count as u64),
                objects,
            })),
            warnings: vec![],
            truncated: false,
            next_cursor: None,
        }
    }

    // Grow entry_count until the next entry would cross 64 KiB, then fine-tune to exact
    // 65 535, 65 536, and 65 537 bytes using ASCII chars (2 bytes per char across
    // structuredContent + TextContent copy) and an escaped quote `"` (adds 3 bytes vs 2!).
    let base_id = RequestId::String("budget-0".into());
    let mut best_n = 1;
    for n in 1..=25 {
        let obs = build_model_obs_with_padding(n, "");
        match encode_result(base_id.clone(), "req-b", obs) {
            Ok(_) => best_n = n,
            Err(WireError::ResultTooLarge { .. }) => break,
            Err(other) => panic!("unexpected encode error: {other}"),
        }
    }
    assert!(best_n < 25, "expected <= 25 objects to cross 64 KiB wire budget");
    let base_obs = build_model_obs_with_padding(best_n, "a");
    let base_reply = encode_result(base_id.clone(), "req-b", base_obs).expect("base fits");
    // Prove structuredContent alone is well under 64 KiB, while total wire bytes
    // (including escaped TextContent copy + JSON-RPC envelope) approaches 64 KiB.
    assert!(
        base_reply.text_json.len() < MAX_RESPONSE_WIRE_BYTES / 2 + 2048,
        "text_json alone must be roughly half of wire budget"
    );
    assert!(
        base_reply.total_wire_bytes > base_reply.text_json.len() * 2,
        "wire budget must include both structuredContent and escaped TextContent copy"
    );

    // Search exact pad + RPC request_id byte length to hit 65 535, 65 536, and 65 537 bytes!
    // Each ASCII byte added to RequestId::String adds EXACTLY 1 wire byte (since id appears once!).
    // Each ASCII byte added to a module string adds EXACTLY 2 wire bytes (once in structured, once in text).
    let target_gap = MAX_RESPONSE_WIRE_BYTES - base_reply.total_wire_bytes;
    // Grow modules on the last object in 200-byte chunks until within 60 bytes of 65 536.
    let mut extra_modules = Vec::new();
    let mut cur_obs = build_model_obs_with_padding(best_n, "a");
    let mut cur_bytes = base_reply.total_wire_bytes;
    while MAX_RESPONSE_WIRE_BYTES - cur_bytes > 100 {
        let rem = MAX_RESPONSE_WIRE_BYTES - cur_bytes;
        let chunk_len = ((rem / 2).saturating_sub(20)).clamp(1, 200);
        extra_modules.push("z".repeat(chunk_len));
        if let Some(ObservationData::Model(ref mut m)) = cur_obs.data {
            m.objects
                .last_mut()
                .unwrap()
                .physics_modules
                .push(extra_modules.last().unwrap().clone());
        }
        cur_bytes = encode_result(base_id.clone(), "req-b", cur_obs.clone())
            .expect("tuning fits")
            .total_wire_bytes;
    }
    let _ = target_gap;
    let delta = MAX_RESPONSE_WIRE_BYTES - cur_bytes;
    assert!(delta >= 1 && delta <= 100, "unexpected delta {delta}");

    let id_65535 = RequestId::String(format!("budget-0{}", "i".repeat(delta - 1)));
    let id_65536 = RequestId::String(format!("budget-0{}", "i".repeat(delta)));
    let id_65537 = RequestId::String(format!("budget-0{}", "i".repeat(delta + 1)));

    let r_65535 = encode_result(id_65535.clone(), "req-b", cur_obs.clone())
        .expect("65 535 wire bytes must succeed");
    assert_eq!(r_65535.total_wire_bytes, 65_535);
    assert_eq!(
        measure_call_tool_wire_bytes(
            &id_65535,
            &r_65535.text_json,
            &r_65535.structured_content,
            false
        )
        .unwrap(),
        65_535
    );

    let r_65536 = encode_result(id_65536.clone(), "req-b", cur_obs.clone())
        .expect("exact 65 536 wire bytes must succeed");
    assert_eq!(r_65536.total_wire_bytes, 65_536);

    let r_65537 = encode_result(id_65537, "req-b", cur_obs.clone());
    assert_eq!(
        r_65537,
        Err(WireError::ResultTooLarge {
            actual_bytes: 65_537,
            max_bytes: 65_536,
        }),
        "65 537 wire bytes must fail with ResultTooLarge"
    );

    // Single item on a page that exceeds 64 KiB must surface as structured `result_too_large`
    // through ObserverToolService (never truncated JSON, never empty page with same cursor).
    struct OversizedSingleItemObserver;
    impl Observer for OversizedSingleItemObserver {
        fn read<'a>(&'a self, _ctx: ReadContext, _query: ReadQuery) -> ReadFuture<'a> {
            Box::pin(async move {
                let mut huge_modules = Vec::new();
                for idx in 0..200 {
                    huge_modules.push(format!("mod-\"escaped\"-żółć-{idx:03}-{}", "x".repeat(160)));
                }
                Ok(Observation {
                    ref_pin: sample_live_ref(),
                    source: ObservationSource::SceneDocument,
                    revision: DecimalU64::new(27),
                    availability: Availability::Available,
                    data: Some(ObservationData::Model(ModelSummary {
                        total_objects: DecimalU64::new(1),
                        objects: vec![ModelObjectSummary {
                            object_id: "obj-huge".into(),
                            role: "magnetic_body".into(),
                            geometry_kind: "mesh".into(),
                            material_ref: None,
                            physics_modules: huge_modules,
                        }],
                    })),
                    warnings: vec![],
                    truncated: false,
                    next_cursor: Some("cur-must-not-loop".into()),
                })
            })
        }
    }

    let grant = full_grant("grant-oversize", 1);
    let read_ctx = ReadContext {
        request_id: "req-oversize".into(),
        principal: grant.principal.clone(),
        grant_id: grant.grant_id.clone(),
        profile: grant.profile,
        policy_revision: grant.policy_revision,
        permissions: grant.permissions.clone(),
        session_pin: grant.session_pin.clone(),
    };
    let mut ext = http::Extensions::new();
    ext.insert(read_ctx);
    let call_ctx = ToolCallContext {
        protocol_version: "2026-07-28".into(),
        rpc_request_id: json!("huge-1"),
        extensions: Arc::new(ext),
    };
    let mut args = Map::new();
    args.insert(
        "expected".into(),
        serde_json::to_value(sample_live_ref()).expect("live ref"),
    );

    let service = ObserverToolService::new(Arc::new(OversizedSingleItemObserver));
    let reply = service
        .call_tool(call_ctx, "fm_get_model".into(), args)
        .await
        .expect("oversized single item must return structured result_too_large error");
    assert!(reply.is_error);
    assert_eq!(reply.structured_content["error"]["code"], "result_too_large");
    let model_schema = find_tool(&catalog_for(&grant), "fm_get_model")
        .output_schema
        .clone()
        .unwrap();
    validate_against_schema(&model_schema, &reply.structured_content)
        .expect("result_too_large reply must satisfy outputSchema");

    // Verify GrantRevoked fails closed with Unauthorized (zero data).
    struct RevokedObserver;
    impl Observer for RevokedObserver {
        fn read<'a>(&'a self, _ctx: ReadContext, _query: ReadQuery) -> ReadFuture<'a> {
            Box::pin(async move { Err(ReadError::GrantRevoked) })
        }
    }
    let rev_service = ObserverToolService::new(Arc::new(RevokedObserver));
    let mut ext2 = http::Extensions::new();
    ext2.insert(ReadContext {
        request_id: "req-revoked".into(),
        principal: grant.principal.clone(),
        grant_id: grant.grant_id.clone(),
        profile: grant.profile,
        policy_revision: grant.policy_revision,
        permissions: grant.permissions.clone(),
        session_pin: grant.session_pin.clone(),
    });
    let rev_ctx = ToolCallContext {
        protocol_version: "2026-07-28".into(),
        rpc_request_id: json!("rev-1"),
        extensions: Arc::new(ext2),
    };
    let rev_res = rev_service
        .call_tool(rev_ctx, "fm_get_session".into(), Map::new())
        .await;
    assert!(
        matches!(rev_res, Err(ToolServiceError::Unauthorized(_))),
        "GrantRevoked must fail closed as Unauthorized without returning data"
    );
}
