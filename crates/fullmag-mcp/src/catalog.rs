//! Single-source-of-truth tool registry, self-contained JSON Schema 2020-12
//! definitions (`additionalProperties: false`), argument decoding/dispatch, and
//! grant/version-bound byte-budgeted `tools/list` pagination.

use crate::limits::{
    MAX_CURSOR_HANDLE_CHARS, MAX_DIAGNOSTICS_SCAN, MAX_DOMAIN_ID_BYTES, MAX_PAGE_LIMIT,
    MAX_RESULT_REFS, MAX_RESULT_SCALARS, MAX_STAGE_IDS, OBSERVER_SCHEMA_VERSION,
};
use crate::transport::{ToolDescriptor, ToolServiceError};
use crate::wire::validate_against_schema;
use fullmag_application::agent_control::{
    DiagnosticsQuery, ExecutionQuery, GrantView, ModelQuery, ObserverPermission, PerformanceQuery,
    ReadQuery, ResultsQuery, ScriptQuery, SolverStatusQuery,
};
use rmcp::model::{Tool, ToolAnnotations};
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const JSON_SCHEMA_2020_12: &str = "https://json-schema.org/draft/2020-12/schema";
const DECIMAL_U64_PATTERN: &str = "^(0|[1-9][0-9]{0,19})$";
const SHA256_HEX_PATTERN: &str = "^[0-9a-f]{64}$";
const CURSOR_HANDLE_PATTERN: &str = "^[A-Za-z0-9._-]{1,128}$";
const SAFE_KEY_PATTERN: &str = "^[a-z][a-z0-9_.-]{0,63}$";

struct ToolSpecEntry {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    permission: ObserverPermission,
    input_schema: fn() -> Map<String, Value>,
    output_schema: fn() -> Map<String, Value>,
}

const OBSERVER_REGISTRY: [ToolSpecEntry; 8] = [
    ToolSpecEntry {
        name: "fm_get_session",
        title: "Get Session Reference & Status",
        description: "Return the pinned LiveRef, session/runtime status, up to 25 stage IDs, source availability, API/catalog versions, and active_lane operation readiness without side effects.",
        permission: ObserverPermission::SessionRead,
        input_schema: session_input_schema,
        output_schema: session_output_schema,
    },
    ToolSpecEntry {
        name: "fm_get_model",
        title: "Get Model Object Summary",
        description: "Return a bounded page of scene objects keyed by stable object_id with role, geometry kind, allowlisted SI material parameters, and explicitly enabled physics modules.",
        permission: ObserverPermission::ModelSummary,
        input_schema: model_input_schema,
        output_schema: model_output_schema,
    },
    ToolSpecEntry {
        name: "fm_get_script",
        title: "Get Applied Script Metadata",
        description: "Return in-memory metadata of the applied script (SHA-256, revision, scene sync state) without reading disk or exposing source code or host paths.",
        permission: ObserverPermission::ScriptMetadata,
        input_schema: expected_only_input_schema,
        output_schema: script_output_schema,
    },
    ToolSpecEntry {
        name: "fm_get_execution",
        title: "Get Execution Evidence & Tiers",
        description: "Return separated authored, requested, resolved, executed, evidence, fallback, and qualification tiers without inferring execution from planner resolution or device detection.",
        permission: ObserverPermission::ExecutionRead,
        input_schema: expected_only_input_schema,
        output_schema: execution_output_schema,
    },
    ToolSpecEntry {
        name: "fm_get_solver_status",
        title: "Get Solver Stage Status",
        description: "Return completion reason, convergence flag, step, solver time, and exact SI metric/threshold for the requested or unambiguous active stage.",
        permission: ObserverPermission::SolverRead,
        input_schema: solver_status_input_schema,
        output_schema: solver_status_output_schema,
    },
    ToolSpecEntry {
        name: "fm_get_performance",
        title: "Get Closed Profiler Window",
        description: "Return the latest closed profiler window and separated solver, end-to-end, and publish rates for the pinned attempt without enabling profiler collection.",
        permission: ObserverPermission::PerformanceRead,
        input_schema: expected_only_input_schema,
        output_schema: performance_output_schema,
    },
    ToolSpecEntry {
        name: "fm_get_diagnostics",
        title: "Get Classified Diagnostics",
        description: "Return bounded classified diagnostic codes and safe numeric/enum parameters from in-memory session state without raw log payloads or SQLite mutations.",
        permission: ObserverPermission::DiagnosticsSummary,
        input_schema: diagnostics_input_schema,
        output_schema: diagnostics_output_schema,
    },
    ToolSpecEntry {
        name: "fm_get_results",
        title: "Get Latest Scalar & Stage Result Refs",
        description: "Return the latest verified single-lineage physical scalar observation (up to 8 catalog quantities) and up to 25 opaque stage result references.",
        permission: ObserverPermission::ResultsSummary,
        input_schema: results_input_schema,
        output_schema: results_output_schema,
    },
];

fn entry_to_descriptor(entry: &ToolSpecEntry) -> ToolDescriptor {
    ToolDescriptor {
        name: entry.name.to_owned(),
        title: Some(entry.title.to_owned()),
        description: entry.description.to_owned(),
        input_schema: (entry.input_schema)(),
        output_schema: Some((entry.output_schema)()),
        read_only_hint: true,
        destructive_hint: false,
        idempotent_hint: true,
        open_world_hint: false,
    }
}

/// Return the deterministically ordered `observer.v1` tool descriptors allowed
/// for `grant`.
pub fn catalog_for(grant: &GrantView) -> Vec<ToolDescriptor> {
    OBSERVER_REGISTRY
        .iter()
        .filter(|entry| grant.has_permission(entry.permission))
        .map(entry_to_descriptor)
        .collect()
}

/// Return the `rmcp::model::Tool` catalog entries allowed for `grant`.
pub fn rmcp_catalog_for(grant: &GrantView) -> Vec<Tool> {
    catalog_for(grant)
        .into_iter()
        .map(|desc| {
            let mut tool = Tool::new(desc.name, desc.description, Arc::new(desc.input_schema));
            tool.title = desc.title;
            tool.output_schema = desc.output_schema.map(Arc::new);
            tool.annotations = Some(ToolAnnotations::from_raw(
                None,
                Some(desc.read_only_hint),
                Some(desc.destructive_hint),
                Some(desc.idempotent_hint),
                Some(desc.open_world_hint),
            ));
            tool
        })
        .collect()
}

/// Parse and validate tool input arguments against the single-source-of-truth
/// registry before dispatching to `Observer::read`.
pub fn parse_tool_query(
    grant: &GrantView,
    name: &str,
    arguments: &Map<String, Value>,
) -> Result<ReadQuery, ToolServiceError> {
    let entry = OBSERVER_REGISTRY
        .iter()
        .find(|e| e.name == name)
        .ok_or_else(|| ToolServiceError::ToolNotFound(name.to_owned()))?;

    if !grant.has_permission(entry.permission) {
        return Err(ToolServiceError::Forbidden(format!(
            "grant lacks required permission '{}' for tool '{}'",
            entry.permission.as_str(),
            entry.name
        )));
    }

    let input_schema = (entry.input_schema)();
    let args_value = Value::Object(arguments.clone());
    validate_against_schema(&input_schema, &args_value)
        .map_err(|err| ToolServiceError::InvalidParams(format!("schema validation failed: {err}")))?;

    let query = match entry.name {
        "fm_get_session" => ReadQuery::GetSession,
        "fm_get_model" => {
            let q: ModelQuery = serde_json::from_value(args_value)
                .map_err(|e| ToolServiceError::InvalidParams(e.to_string()))?;
            ReadQuery::GetModel(q)
        }
        "fm_get_script" => {
            let q: ScriptQuery = serde_json::from_value(args_value)
                .map_err(|e| ToolServiceError::InvalidParams(e.to_string()))?;
            ReadQuery::GetScript(q)
        }
        "fm_get_execution" => {
            let q: ExecutionQuery = serde_json::from_value(args_value)
                .map_err(|e| ToolServiceError::InvalidParams(e.to_string()))?;
            ReadQuery::GetExecution(q)
        }
        "fm_get_solver_status" => {
            let q: SolverStatusQuery = serde_json::from_value(args_value)
                .map_err(|e| ToolServiceError::InvalidParams(e.to_string()))?;
            ReadQuery::GetSolverStatus(q)
        }
        "fm_get_performance" => {
            let q: PerformanceQuery = serde_json::from_value(args_value)
                .map_err(|e| ToolServiceError::InvalidParams(e.to_string()))?;
            ReadQuery::GetPerformance(q)
        }
        "fm_get_diagnostics" => {
            let q: DiagnosticsQuery = serde_json::from_value(args_value)
                .map_err(|e| ToolServiceError::InvalidParams(e.to_string()))?;
            ReadQuery::GetDiagnostics(q)
        }
        "fm_get_results" => {
            let q: ResultsQuery = serde_json::from_value(args_value)
                .map_err(|e| ToolServiceError::InvalidParams(e.to_string()))?;
            ReadQuery::GetResults(q)
        }
        other => return Err(ToolServiceError::ToolNotFound(other.to_owned())),
    };

    query
        .validate()
        .map_err(|err| ToolServiceError::InvalidParams(err.code().to_owned()))?;
    Ok(query)
}

// ---------------------------------------------------------------------------
// Grant/Version-Bound Byte-Budgeted `tools/list` Cursor Store
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Eq, PartialEq)]
struct CursorBinding {
    grant_id: String,
    policy_revision: u64,
    profile: &'static str,
    catalog_version: &'static str,
    permissions: BTreeSet<ObserverPermission>,
}

impl CursorBinding {
    fn from_grant(grant: &GrantView) -> Self {
        Self {
            grant_id: grant.grant_id.as_str().to_owned(),
            policy_revision: grant.policy_revision.value(),
            profile: grant.profile.as_str(),
            catalog_version: OBSERVER_SCHEMA_VERSION,
            permissions: grant.permissions.clone(),
        }
    }
}

struct CursorEntry {
    binding: CursorBinding,
    offset: usize,
    expires_at: Instant,
}

#[derive(Default)]
struct CursorStoreState {
    entries: HashMap<String, CursorEntry>,
    per_grant_order: HashMap<String, VecDeque<String>>,
}

/// In-memory opaque cursor store for deterministic, byte-budgeted `tools/list`
/// pagination. Cursors are random handles bound to `(grant_id, policy_revision,
/// profile, catalog_version, permissions)` with bounded TTL and per-grant cap.
pub struct ListCursorStore {
    ttl: Duration,
    max_per_grant: usize,
    state: Mutex<CursorStoreState>,
}

impl Default for ListCursorStore {
    fn default() -> Self {
        Self::new(
            Duration::from_secs(crate::limits::CURSOR_TTL_SECS),
            crate::limits::MAX_CURSORS_PER_GRANT,
        )
    }
}

impl ListCursorStore {
    pub fn new(ttl: Duration, max_per_grant: usize) -> Self {
        Self {
            ttl,
            max_per_grant: max_per_grant.max(1),
            state: Mutex::new(CursorStoreState::default()),
        }
    }

    pub fn paginate_for_grant(
        &self,
        grant: &GrantView,
        rpc_id: &Value,
        cursor: Option<&str>,
        max_wire_bytes: usize,
        now: Instant,
    ) -> Result<(Vec<ToolDescriptor>, Option<String>), ToolServiceError> {
        let all_tools = catalog_for(grant);
        let binding = CursorBinding::from_grant(grant);

        let start_offset = if let Some(handle) = cursor {
            if handle.is_empty() || handle.len() > MAX_CURSOR_HANDLE_CHARS {
                return Err(ToolServiceError::InvalidParams("invalid_cursor".into()));
            }
            let mut guard = self.state.lock().expect("cursor store mutex poisoned");
            prune_expired(&mut guard, now);
            let Some(entry) = guard.entries.get(handle) else {
                return Err(ToolServiceError::InvalidParams("invalid_cursor".into()));
            };
            if entry.binding != binding || now > entry.expires_at {
                return Err(ToolServiceError::InvalidParams("invalid_cursor".into()));
            }
            entry.offset
        } else {
            0
        };

        if start_offset >= all_tools.len() {
            return Ok((Vec::new(), None));
        }

        // Pack as many tools as fit in `max_wire_bytes` including JSON-RPC envelope,
        // `rpc_id`, `resultType`, and a worst-case opaque `nextCursor` when truncated.
        let mut page = Vec::new();
        for idx in start_offset..all_tools.len() {
            let candidate = &all_tools[idx];
            page.push(candidate.clone());
            let has_more = idx + 1 < all_tools.len();
            let placeholder_cursor = if has_more {
                Some("cur-00000000000000000000000000000000")
            } else {
                None
            };
            let wire_len = measure_list_tools_wire_bytes(rpc_id, &page, placeholder_cursor);
            if wire_len > max_wire_bytes {
                page.pop();
                if page.is_empty() {
                    return Err(ToolServiceError::InvalidParams("result_too_large".into()));
                }
                break;
            }
        }

        let next_offset = start_offset + page.len();
        if next_offset < all_tools.len() {
            let handle = format!("cur-{}", uuid::Uuid::new_v4().simple());
            let mut guard = self.state.lock().expect("cursor store mutex poisoned");
            let state = &mut *guard;
            prune_expired(state, now);
            let queue = state
                .per_grant_order
                .entry(binding.grant_id.clone())
                .or_default();
            while queue.len() >= self.max_per_grant {
                if let Some(oldest) = queue.pop_front() {
                    state.entries.remove(&oldest);
                }
            }
            queue.push_back(handle.clone());
            state.entries.insert(
                handle.clone(),
                CursorEntry {
                    binding,
                    offset: next_offset,
                    expires_at: now + self.ttl,
                },
            );
            Ok((page, Some(handle)))
        } else {
            Ok((page, None))
        }
    }

    pub fn revoke_grant(&self, grant_id: &str) {
        let mut guard = self.state.lock().expect("cursor store mutex poisoned");
        if let Some(queue) = guard.per_grant_order.remove(grant_id) {
            for handle in queue {
                guard.entries.remove(&handle);
            }
        }
    }
}

fn prune_expired(state: &mut CursorStoreState, now: Instant) {
    state.entries.retain(|_, entry| now <= entry.expires_at);
    for queue in state.per_grant_order.values_mut() {
        queue.retain(|handle| state.entries.contains_key(handle));
    }
    state.per_grant_order.retain(|_, queue| !queue.is_empty());
}

fn measure_list_tools_wire_bytes(
    rpc_id: &Value,
    tools: &[ToolDescriptor],
    next_cursor: Option<&str>,
) -> usize {
    let serialized_tools: Vec<Value> = tools
        .iter()
        .map(|t| {
            let mut obj = Map::new();
            obj.insert("name".into(), Value::String(t.name.clone()));
            if let Some(ref title) = t.title {
                obj.insert("title".into(), Value::String(title.clone()));
            }
            obj.insert("description".into(), Value::String(t.description.clone()));
            obj.insert("inputSchema".into(), Value::Object(t.input_schema.clone()));
            if let Some(ref out) = t.output_schema {
                obj.insert("outputSchema".into(), Value::Object(out.clone()));
            }
            obj.insert(
                "annotations".into(),
                json!({
                    "readOnlyHint": t.read_only_hint,
                    "destructiveHint": t.destructive_hint,
                    "idempotentHint": t.idempotent_hint,
                    "openWorldHint": t.open_world_hint,
                }),
            );
            Value::Object(obj)
        })
        .collect();

    let mut result = Map::new();
    result.insert("tools".into(), Value::Array(serialized_tools));
    if let Some(cur) = next_cursor {
        result.insert("nextCursor".into(), Value::String(cur.to_owned()));
    }
    result.insert("resultType".into(), Value::String("complete".into()));

    let envelope = json!({
        "jsonrpc": "2.0",
        "id": rpc_id,
        "result": Value::Object(result),
    });
    serde_json::to_vec(&envelope).map(|v| v.len()).unwrap_or(usize::MAX)
}

// ---------------------------------------------------------------------------
// Shared JSON Schema 2020-12 `$defs` Builders (strictly closed objects)
// ---------------------------------------------------------------------------

fn domain_id_schema() -> Value {
    json!({
        "type": "string",
        "minLength": 1,
        "maxLength": MAX_DOMAIN_ID_BYTES
    })
}

fn decimal_u64_schema() -> Value {
    json!({
        "type": "string",
        "pattern": DECIMAL_U64_PATTERN,
        "minLength": 1,
        "maxLength": 20
    })
}

fn nullable_ref(def_name: &str) -> Value {
    json!({
        "oneOf": [
            { "$ref": format!("#/$defs/{def_name}") },
            { "type": "null" }
        ]
    })
}

fn common_defs() -> Map<String, Value> {
    let mut defs = Map::new();
    defs.insert("DomainId".into(), domain_id_schema());
    defs.insert("DecimalU64".into(), decimal_u64_schema());
    defs.insert(
        "Sha256Hex".into(),
        json!({
            "type": "string",
            "pattern": SHA256_HEX_PATTERN,
            "minLength": 64,
            "maxLength": 64
        }),
    );
    defs.insert(
        "CursorHandle".into(),
        json!({
            "type": "string",
            "pattern": CURSOR_HANDLE_PATTERN,
            "minLength": 1,
            "maxLength": MAX_CURSOR_HANDLE_CHARS
        }),
    );
    defs.insert(
        "LiveRef".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": [
                "api_instance_id",
                "session_id",
                "session_epoch",
                "request_scope_epoch",
                "scene_revision",
                "script_revision",
                "run_id",
                "attempt_id",
                "ownership_epoch"
            ],
            "properties": {
                "api_instance_id": { "$ref": "#/$defs/DomainId" },
                "session_id": { "$ref": "#/$defs/DomainId" },
                "session_epoch": { "$ref": "#/$defs/DomainId" },
                "request_scope_epoch": { "$ref": "#/$defs/DomainId" },
                "scene_revision": nullable_ref("DecimalU64"),
                "script_revision": nullable_ref("DecimalU64"),
                "run_id": nullable_ref("DomainId"),
                "attempt_id": nullable_ref("DomainId"),
                "ownership_epoch": nullable_ref("DecimalU64")
            }
        }),
    );
    defs.insert(
        "ObservationSource".into(),
        json!({
            "type": "string",
            "enum": [
                "live_session",
                "scene_document",
                "applied_script",
                "execution_identity",
                "stage_execution",
                "profiler_window",
                "session_diagnostics",
                "scalar_and_stage_results"
            ]
        }),
    );
    defs.insert(
        "Availability".into(),
        json!({
            "type": "string",
            "enum": ["available", "partial", "unavailable"]
        }),
    );
    defs.insert(
        "WarningCode".into(),
        json!({
            "type": "string",
            "enum": [
                "scene_not_loaded",
                "no_applied_script",
                "no_run",
                "no_stage_execution",
                "profile_disabled",
                "no_closed_window",
                "source_unverified",
                "execution_unverified",
                "resolution_incomplete",
                "worker_started_solve_unconfirmed",
                "stage_list_truncated",
                "diagnostics_scan_truncated",
                "results_refs_truncated",
                "scalar_lineage_mismatch",
                "quantity_unavailable",
                "script_scene_drift_unknown",
                "object_not_found"
            ]
        }),
    );
    defs.insert(
        "ErrorEnvelope".into(),
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["schema", "request_id", "error"],
            "properties": {
                "schema": { "const": OBSERVER_SCHEMA_VERSION },
                "request_id": { "$ref": "#/$defs/DomainId" },
                "error": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["code", "retryable", "next_action"],
                    "properties": {
                        "code": {
                            "type": "string",
                            "enum": [
                                "scope_stale",
                                "instance_changed",
                                "revision_conflict",
                                "run_changed",
                                "attempt_changed",
                                "stage_required",
                                "invalid_filter",
                                "invalid_cursor",
                                "observation_busy",
                                "admission_closed",
                                "result_too_large",
                                "integrity_mismatch"
                            ]
                        },
                        "retryable": { "type": "boolean" },
                        "next_action": {
                            "type": "string",
                            "minLength": 1,
                            "maxLength": 128
                        },
                        "retry_after_ms": {
                            "type": "integer",
                            "minimum": 0
                        },
                        "diagnostic_id": { "$ref": "#/$defs/DomainId" }
                    }
                }
            }
        }),
    );
    defs
}

fn input_defs() -> Map<String, Value> {
    let mut defs = Map::new();
    defs.insert("DomainId".into(), domain_id_schema());
    defs.insert("DecimalU64".into(), decimal_u64_schema());
    defs.insert(
        "CursorHandle".into(),
        json!({
            "type": "string",
            "pattern": CURSOR_HANDLE_PATTERN,
            "minLength": 1,
            "maxLength": MAX_CURSOR_HANDLE_CHARS
        }),
    );
    defs.insert("LiveRef".into(), common_defs().remove("LiveRef").unwrap());
    defs
}

fn build_output_envelope_schema(
    data_def_name: &str,
    extra_defs: Vec<(&'static str, Value)>,
) -> Map<String, Value> {
    let mut defs = common_defs();
    for (k, v) in extra_defs {
        defs.insert(k.to_owned(), v);
    }

    let success_branch = json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
            "schema",
            "request_id",
            "ref",
            "source",
            "revision",
            "availability",
            "data",
            "warnings",
            "truncated",
            "next_cursor"
        ],
        "properties": {
            "schema": { "const": OBSERVER_SCHEMA_VERSION },
            "request_id": { "$ref": "#/$defs/DomainId" },
            "ref": { "$ref": "#/$defs/LiveRef" },
            "source": { "$ref": "#/$defs/ObservationSource" },
            "revision": { "$ref": "#/$defs/DecimalU64" },
            "availability": { "$ref": "#/$defs/Availability" },
            "data": nullable_ref(data_def_name),
            "warnings": {
                "type": "array",
                "items": { "$ref": "#/$defs/WarningCode" }
            },
            "truncated": { "type": "boolean" },
            "next_cursor": nullable_ref("CursorHandle")
        }
    });

    let mut root = Map::new();
    root.insert("$schema".into(), Value::String(JSON_SCHEMA_2020_12.into()));
    root.insert("$defs".into(), Value::Object(defs));
    root.insert(
        "oneOf".into(),
        json!([success_branch, { "$ref": "#/$defs/ErrorEnvelope" }]),
    );
    root
}

// ---------------------------------------------------------------------------
// Input Schemas (8 tools)
// ---------------------------------------------------------------------------

fn session_input_schema() -> Map<String, Value> {
    let mut root = Map::new();
    root.insert("$schema".into(), Value::String(JSON_SCHEMA_2020_12.into()));
    root.insert("type".into(), json!("object"));
    root.insert("properties".into(), json!({}));
    root.insert("additionalProperties".into(), json!(false));
    root
}

fn expected_only_input_schema() -> Map<String, Value> {
    let mut root = Map::new();
    root.insert("$schema".into(), Value::String(JSON_SCHEMA_2020_12.into()));
    root.insert("$defs".into(), Value::Object(input_defs()));
    root.insert("type".into(), json!("object"));
    root.insert("required".into(), json!(["expected"]));
    root.insert(
        "properties".into(),
        json!({
            "expected": { "$ref": "#/$defs/LiveRef" }
        }),
    );
    root.insert("additionalProperties".into(), json!(false));
    root
}

fn model_input_schema() -> Map<String, Value> {
    let mut root = Map::new();
    root.insert("$schema".into(), Value::String(JSON_SCHEMA_2020_12.into()));
    root.insert("$defs".into(), Value::Object(input_defs()));
    root.insert("type".into(), json!("object"));
    root.insert("required".into(), json!(["expected"]));
    root.insert(
        "properties".into(),
        json!({
            "expected": { "$ref": "#/$defs/LiveRef" },
            "object_id": { "$ref": "#/$defs/DomainId" },
            "cursor": { "$ref": "#/$defs/CursorHandle" },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "maximum": MAX_PAGE_LIMIT
            }
        }),
    );
    root.insert("not".into(), json!({ "required": ["object_id", "cursor"] }));
    root.insert("additionalProperties".into(), json!(false));
    root
}

fn solver_status_input_schema() -> Map<String, Value> {
    let mut root = Map::new();
    root.insert("$schema".into(), Value::String(JSON_SCHEMA_2020_12.into()));
    root.insert("$defs".into(), Value::Object(input_defs()));
    root.insert("type".into(), json!("object"));
    root.insert("required".into(), json!(["expected"]));
    root.insert(
        "properties".into(),
        json!({
            "expected": { "$ref": "#/$defs/LiveRef" },
            "stage_id": { "$ref": "#/$defs/DomainId" }
        }),
    );
    root.insert("additionalProperties".into(), json!(false));
    root
}

fn diagnostics_input_schema() -> Map<String, Value> {
    let mut root = Map::new();
    root.insert("$schema".into(), Value::String(JSON_SCHEMA_2020_12.into()));
    root.insert("$defs".into(), Value::Object(input_defs()));
    root.insert("type".into(), json!("object"));
    root.insert("required".into(), json!(["expected"]));
    root.insert(
        "properties".into(),
        json!({
            "expected": { "$ref": "#/$defs/LiveRef" },
            "severity": {
                "type": "string",
                "enum": ["warning", "error", "all"]
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "maximum": MAX_PAGE_LIMIT
            }
        }),
    );
    root.insert("additionalProperties".into(), json!(false));
    root
}

fn results_input_schema() -> Map<String, Value> {
    let mut root = Map::new();
    root.insert("$schema".into(), Value::String(JSON_SCHEMA_2020_12.into()));
    root.insert("$defs".into(), Value::Object(input_defs()));
    root.insert("type".into(), json!("object"));
    root.insert("required".into(), json!(["expected"]));
    root.insert(
        "properties".into(),
        json!({
            "expected": { "$ref": "#/$defs/LiveRef" },
            "stage_id": { "$ref": "#/$defs/DomainId" },
            "quantity_ids": {
                "type": "array",
                "minItems": 1,
                "maxItems": MAX_RESULT_SCALARS,
                "items": { "$ref": "#/$defs/DomainId" }
            }
        }),
    );
    root.insert("additionalProperties".into(), json!(false));
    root
}

// ---------------------------------------------------------------------------
// Output Schemas (8 tools)
// ---------------------------------------------------------------------------

fn session_output_schema() -> Map<String, Value> {
    build_output_envelope_schema(
        "SessionSummary",
        vec![
            (
                "SessionSourceAvailability",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "scene_loaded",
                        "script_applied",
                        "run_present",
                        "stage_execution_present",
                        "solver_profile_present",
                        "scalars_present"
                    ],
                    "properties": {
                        "scene_loaded": { "type": "boolean" },
                        "script_applied": { "type": "boolean" },
                        "run_present": { "type": "boolean" },
                        "stage_execution_present": { "type": "boolean" },
                        "solver_profile_present": { "type": "boolean" },
                        "scalars_present": { "type": "boolean" }
                    }
                }),
            ),
            (
                "OperationAvailability",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["available"],
                    "properties": {
                        "available": { "type": "boolean" },
                        "reason_code": { "$ref": "#/$defs/DomainId" }
                    }
                }),
            ),
            (
                "SessionActiveLaneSummary",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "authored_backend",
                        "requested_backend",
                        "resolved_backend",
                        "operations"
                    ],
                    "properties": {
                        "authored_backend": { "$ref": "#/$defs/DomainId" },
                        "requested_backend": { "$ref": "#/$defs/DomainId" },
                        "resolved_backend": nullable_ref("DomainId"),
                        "operations": {
                            "type": "object",
                            "additionalProperties": false,
                            "patternProperties": {
                                SAFE_KEY_PATTERN: { "$ref": "#/$defs/OperationAvailability" }
                            }
                        }
                    }
                }),
            ),
            (
                "SessionSummary",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "session_status",
                        "runtime_status",
                        "connectivity_status",
                        "active_stage_id",
                        "stage_ids",
                        "stage_ids_truncated",
                        "sources",
                        "api_version",
                        "catalog_version",
                        "active_lane"
                    ],
                    "properties": {
                        "session_status": { "$ref": "#/$defs/DomainId" },
                        "runtime_status": { "$ref": "#/$defs/DomainId" },
                        "connectivity_status": { "$ref": "#/$defs/DomainId" },
                        "active_stage_id": nullable_ref("DomainId"),
                        "stage_ids": {
                            "type": "array",
                            "maxItems": MAX_STAGE_IDS,
                            "items": { "$ref": "#/$defs/DomainId" }
                        },
                        "stage_ids_truncated": { "type": "boolean" },
                        "sources": { "$ref": "#/$defs/SessionSourceAvailability" },
                        "api_version": { "$ref": "#/$defs/DomainId" },
                        "catalog_version": { "$ref": "#/$defs/DomainId" },
                        "active_lane": { "$ref": "#/$defs/SessionActiveLaneSummary" }
                    }
                }),
            ),
        ],
    )
}

fn model_output_schema() -> Map<String, Value> {
    let si_param_ref = json!({ "$ref": "#/$defs/SiParameterValue" });
    build_output_envelope_schema(
        "ModelSummary",
        vec![
            (
                "SiParameterValue",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["value", "unit"],
                    "properties": {
                        "value": { "type": "number" },
                        "unit": { "$ref": "#/$defs/DomainId" }
                    }
                }),
            ),
            (
                "ModelMaterialSummary",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["material_id", "material_class", "si_parameters"],
                    "properties": {
                        "material_id": { "$ref": "#/$defs/DomainId" },
                        "material_class": { "$ref": "#/$defs/DomainId" },
                        "si_parameters": {
                            "type": "object",
                            "additionalProperties": false,
                            "properties": {
                                "Ms": si_param_ref,
                                "Aex": si_param_ref,
                                "A_perp": si_param_ref,
                                "alpha": si_param_ref,
                                "Ku1": si_param_ref,
                                "Ku2": si_param_ref,
                                "Kc1": si_param_ref,
                                "Kc2": si_param_ref,
                                "Kc3": si_param_ref,
                                "Dind": si_param_ref,
                                "Dbulk": si_param_ref,
                                "Tc": si_param_ref,
                                "density_kg_m3": si_param_ref,
                                "youngs_modulus_pa": si_param_ref,
                                "poissons_ratio": si_param_ref
                            }
                        }
                    }
                }),
            ),
            (
                "ModelObjectSummary",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["object_id", "role", "geometry_kind", "material_ref", "physics_modules"],
                    "properties": {
                        "object_id": { "$ref": "#/$defs/DomainId" },
                        "role": { "$ref": "#/$defs/DomainId" },
                        "geometry_kind": { "$ref": "#/$defs/DomainId" },
                        "material_ref": nullable_ref("ModelMaterialSummary"),
                        "physics_modules": {
                            "type": "array",
                            "items": { "$ref": "#/$defs/DomainId" }
                        }
                    }
                }),
            ),
            (
                "ModelSummary",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["total_objects", "objects"],
                    "properties": {
                        "total_objects": { "$ref": "#/$defs/DecimalU64" },
                        "objects": {
                            "type": "array",
                            "maxItems": MAX_PAGE_LIMIT,
                            "items": { "$ref": "#/$defs/ModelObjectSummary" }
                        }
                    }
                }),
            ),
        ],
    )
}

fn script_output_schema() -> Map<String, Value> {
    build_output_envelope_schema(
        "ScriptMetadata",
        vec![(
            "ScriptMetadata",
            json!({
                "type": "object",
                "additionalProperties": false,
                "required": [
                    "source_kind",
                    "content_sha256",
                    "script_revision",
                    "linked_scene_revision",
                    "current_scene_revision",
                    "scene_sync_state",
                    "disk_state"
                ],
                "properties": {
                    "source_kind": {
                        "type": "string",
                        "enum": ["generated_canonical", "user_applied"]
                    },
                    "content_sha256": { "$ref": "#/$defs/Sha256Hex" },
                    "script_revision": { "$ref": "#/$defs/DecimalU64" },
                    "linked_scene_revision": { "$ref": "#/$defs/DecimalU64" },
                    "current_scene_revision": nullable_ref("DecimalU64"),
                    "generated_scene_sha256": { "$ref": "#/$defs/Sha256Hex" },
                    "scene_sync_state": {
                        "type": "string",
                        "enum": ["aligned", "diverged", "unknown"]
                    },
                    "divergence_reason": {
                        "type": "string",
                        "enum": [
                            "scene_revision_changed",
                            "unpatched_scene_drift",
                            "missing_scene",
                            "unknown"
                        ]
                    },
                    "disk_state": {
                        "type": "string",
                        "enum": ["unknown"]
                    }
                }
            }),
        )],
    )
}

fn execution_output_schema() -> Map<String, Value> {
    build_output_envelope_schema(
        "ExecutionSummary",
        vec![
            (
                "ExecutionTier",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["backend", "discretization", "device", "precision", "mode"],
                    "properties": {
                        "backend": { "$ref": "#/$defs/DomainId" },
                        "discretization": { "$ref": "#/$defs/DomainId" },
                        "device": { "$ref": "#/$defs/DomainId" },
                        "precision": { "$ref": "#/$defs/DomainId" },
                        "mode": { "$ref": "#/$defs/DomainId" },
                        "intent_source": { "$ref": "#/$defs/DomainId" }
                    }
                }),
            ),
            (
                "RequestedExecutionTier",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["backend", "discretization", "device", "precision", "mode"],
                    "properties": {
                        "backend": { "$ref": "#/$defs/DomainId" },
                        "discretization": { "$ref": "#/$defs/DomainId" },
                        "device": { "$ref": "#/$defs/DomainId" },
                        "precision": { "$ref": "#/$defs/DomainId" },
                        "mode": { "$ref": "#/$defs/DomainId" },
                        "launcher_override": { "type": "boolean" }
                    }
                }),
            ),
            (
                "ResolvedExecutionTier",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["backend", "discretization", "device", "precision", "mode"],
                    "properties": {
                        "backend": { "$ref": "#/$defs/DomainId" },
                        "discretization": { "$ref": "#/$defs/DomainId" },
                        "device": { "$ref": "#/$defs/DomainId" },
                        "precision": { "$ref": "#/$defs/DomainId" },
                        "mode": { "$ref": "#/$defs/DomainId" },
                        "runtime_family": { "$ref": "#/$defs/DomainId" },
                        "engine_id": { "$ref": "#/$defs/DomainId" },
                        "worker_kind": { "$ref": "#/$defs/DomainId" }
                    }
                }),
            ),
            (
                "ExecutedExecutionTier",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "backend",
                        "discretization",
                        "device",
                        "precision",
                        "mode",
                        "attempt_id"
                    ],
                    "properties": {
                        "backend": { "$ref": "#/$defs/DomainId" },
                        "discretization": { "$ref": "#/$defs/DomainId" },
                        "device": { "$ref": "#/$defs/DomainId" },
                        "precision": { "$ref": "#/$defs/DomainId" },
                        "mode": { "$ref": "#/$defs/DomainId" },
                        "attempt_id": { "$ref": "#/$defs/DomainId" },
                        "device_identity": { "$ref": "#/$defs/DomainId" }
                    }
                }),
            ),
            (
                "ExecutionEvidence",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "worker_lifecycle_state",
                        "solve_started_proof",
                        "attempt_bound_proof",
                        "missing_evidence"
                    ],
                    "properties": {
                        "worker_lifecycle_state": { "$ref": "#/$defs/DomainId" },
                        "solve_started_proof": { "type": "boolean" },
                        "attempt_bound_proof": { "type": "boolean" },
                        "proof_source": { "$ref": "#/$defs/DomainId" },
                        "missing_evidence": {
                            "type": "array",
                            "items": { "$ref": "#/$defs/WarningCode" }
                        }
                    }
                }),
            ),
            (
                "ExecutionFallbackRecord",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["occurred", "original_engine", "fallback_engine", "reason_code"],
                    "properties": {
                        "occurred": { "type": "boolean" },
                        "original_engine": { "$ref": "#/$defs/DomainId" },
                        "fallback_engine": { "$ref": "#/$defs/DomainId" },
                        "reason_code": { "$ref": "#/$defs/DomainId" }
                    }
                }),
            ),
            (
                "QualificationSummary",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["status"],
                    "properties": {
                        "status": {
                            "type": "string",
                            "enum": [
                                "supported",
                                "semantic_only",
                                "deferred",
                                "unsupported",
                                "stale",
                                "unknown"
                            ]
                        },
                        "evidence_ref": { "$ref": "#/$defs/DomainId" }
                    }
                }),
            ),
            (
                "ExecutionSummary",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "authored",
                        "requested",
                        "resolved",
                        "executed",
                        "evidence",
                        "fallback",
                        "qualification"
                    ],
                    "properties": {
                        "authored": nullable_ref("ExecutionTier"),
                        "requested": nullable_ref("RequestedExecutionTier"),
                        "resolved": nullable_ref("ResolvedExecutionTier"),
                        "executed": nullable_ref("ExecutedExecutionTier"),
                        "evidence": { "$ref": "#/$defs/ExecutionEvidence" },
                        "fallback": nullable_ref("ExecutionFallbackRecord"),
                        "qualification": { "$ref": "#/$defs/QualificationSummary" }
                    }
                }),
            ),
        ],
    )
}

fn solver_status_output_schema() -> Map<String, Value> {
    build_output_envelope_schema(
        "SolverStageSummary",
        vec![
            (
                "StageMetric",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["name", "value", "unit"],
                    "properties": {
                        "name": {
                            "type": "string",
                            "enum": [
                                "max_torque_Apm",
                                "max_torque_T",
                                "max_rhs_norm_per_s",
                                "total_energy_plateau_range_J",
                                "relaxation_time_s",
                                "steps",
                                "numerical_stagnation"
                            ]
                        },
                        "value": { "type": "number" },
                        "unit": {
                            "type": "string",
                            "enum": ["A/m", "T", "1/s", "J", "s", "1"]
                        },
                        "threshold": { "type": "number" }
                    }
                }),
            ),
            (
                "SolverStageSummary",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["stage_id", "status", "converged"],
                    "properties": {
                        "stage_id": { "$ref": "#/$defs/DomainId" },
                        "stage_kind": { "$ref": "#/$defs/DomainId" },
                        "status": { "$ref": "#/$defs/DomainId" },
                        "step": { "$ref": "#/$defs/DecimalU64" },
                        "solver_time_seconds": { "type": "number" },
                        "converged": { "type": "boolean" },
                        "reason": {
                            "type": "string",
                            "enum": [
                                "torque",
                                "energy",
                                "max_steps",
                                "max_pseudotime",
                                "max_physical_time",
                                "user_cancelled",
                                "backend_error",
                                "gradient"
                            ]
                        },
                        "metric": { "$ref": "#/$defs/StageMetric" },
                        "time_to_tolerance_seconds": { "type": "number" },
                        "available_stage_ids": {
                            "type": "array",
                            "maxItems": MAX_STAGE_IDS,
                            "items": { "$ref": "#/$defs/DomainId" }
                        }
                    }
                }),
            ),
        ],
    )
}

fn performance_output_schema() -> Map<String, Value> {
    build_output_envelope_schema(
        "PerformanceSummary",
        vec![
            (
                "StepRange",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["start_step", "end_step"],
                    "properties": {
                        "start_step": { "$ref": "#/$defs/DecimalU64" },
                        "end_step": { "$ref": "#/$defs/DecimalU64" }
                    }
                }),
            ),
            (
                "RateMeasurement",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "value",
                        "unit",
                        "source_revision",
                        "window_step_count",
                        "window_wall_time_ns",
                        "window_scope"
                    ],
                    "properties": {
                        "value": { "type": "number" },
                        "unit": { "$ref": "#/$defs/DomainId" },
                        "source_revision": { "$ref": "#/$defs/DecimalU64" },
                        "window_step_count": { "$ref": "#/$defs/DecimalU64" },
                        "window_wall_time_ns": { "$ref": "#/$defs/DecimalU64" },
                        "window_scope": { "$ref": "#/$defs/DomainId" }
                    }
                }),
            ),
            (
                "StageTimingsMs",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "properties": {
                        "total_step_ms": { "type": "number" },
                        "exchange_ms": { "type": "number" },
                        "demag_ms": { "type": "number" },
                        "local_fields_ms": { "type": "number" },
                        "integrator_ms": { "type": "number" },
                        "publish_ms": { "type": "number" }
                    }
                }),
            ),
            (
                "PerformanceSummary",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["profiler_enabled"],
                    "properties": {
                        "profiler_enabled": { "type": "boolean" },
                        "window_id": { "$ref": "#/$defs/DomainId" },
                        "window_revision": { "$ref": "#/$defs/DecimalU64" },
                        "window_step_range": { "$ref": "#/$defs/StepRange" },
                        "solver_rate": { "$ref": "#/$defs/RateMeasurement" },
                        "end_to_end_rate": { "$ref": "#/$defs/RateMeasurement" },
                        "publish_rate": { "$ref": "#/$defs/RateMeasurement" },
                        "stage_timings_ms": { "$ref": "#/$defs/StageTimingsMs" }
                    }
                }),
            ),
        ],
    )
}

fn diagnostics_output_schema() -> Map<String, Value> {
    build_output_envelope_schema(
        "DiagnosticsPage",
        vec![
            (
                "SafeParamValue",
                json!({
                    "oneOf": [
                        {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["kind", "value"],
                            "properties": {
                                "kind": { "const": "bool" },
                                "value": { "type": "boolean" }
                            }
                        },
                        {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["kind", "value"],
                            "properties": {
                                "kind": { "const": "int" },
                                "value": { "type": "integer" }
                            }
                        },
                        {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["kind", "value"],
                            "properties": {
                                "kind": { "const": "uint" },
                                "value": { "$ref": "#/$defs/DecimalU64" }
                            }
                        },
                        {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["kind", "value"],
                            "properties": {
                                "kind": { "const": "float" },
                                "value": { "type": "number" }
                            }
                        },
                        {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["kind", "value"],
                            "properties": {
                                "kind": { "const": "code" },
                                "value": { "$ref": "#/$defs/DomainId" }
                            }
                        }
                    ]
                }),
            ),
            (
                "DiagnosticEntry",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["code", "category", "severity", "safe_params"],
                    "properties": {
                        "code": { "$ref": "#/$defs/DomainId" },
                        "category": { "$ref": "#/$defs/DomainId" },
                        "severity": {
                            "type": "string",
                            "enum": ["warning", "error"]
                        },
                        "step": { "$ref": "#/$defs/DecimalU64" },
                        "safe_params": {
                            "type": "object",
                            "additionalProperties": false,
                            "patternProperties": {
                                SAFE_KEY_PATTERN: { "$ref": "#/$defs/SafeParamValue" }
                            }
                        }
                    }
                }),
            ),
            (
                "DiagnosticsPage",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["scanned_records", "unclassified_count", "entries"],
                    "properties": {
                        "scanned_records": {
                            "type": "integer",
                            "minimum": 0,
                            "maximum": MAX_DIAGNOSTICS_SCAN
                        },
                        "unclassified_count": {
                            "type": "integer",
                            "minimum": 0
                        },
                        "entries": {
                            "type": "array",
                            "maxItems": MAX_PAGE_LIMIT,
                            "items": { "$ref": "#/$defs/DiagnosticEntry" }
                        }
                    }
                }),
            ),
        ],
    )
}

fn results_output_schema() -> Map<String, Value> {
    build_output_envelope_schema(
        "ResultsSummary",
        vec![
            (
                "ScalarQuantityEntry",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["quantity_id", "unit", "status", "value"],
                    "properties": {
                        "quantity_id": { "$ref": "#/$defs/DomainId" },
                        "unit": { "$ref": "#/$defs/DomainId" },
                        "status": {
                            "type": "string",
                            "enum": ["verified", "missing", "unlinked"]
                        },
                        "value": {
                            "oneOf": [
                                { "type": "number" },
                                { "type": "null" }
                            ]
                        }
                    }
                }),
            ),
            (
                "ScalarObservation",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": [
                        "run_id",
                        "attempt_id",
                        "ownership_epoch",
                        "step",
                        "time_seconds",
                        "scalar_revision",
                        "quantities"
                    ],
                    "properties": {
                        "run_id": { "$ref": "#/$defs/DomainId" },
                        "attempt_id": nullable_ref("DomainId"),
                        "ownership_epoch": nullable_ref("DecimalU64"),
                        "step": { "$ref": "#/$defs/DecimalU64" },
                        "time_seconds": {
                            "oneOf": [
                                { "type": "number" },
                                { "type": "null" }
                            ]
                        },
                        "scalar_revision": { "$ref": "#/$defs/DecimalU64" },
                        "quantities": {
                            "type": "array",
                            "maxItems": MAX_RESULT_SCALARS,
                            "items": { "$ref": "#/$defs/ScalarQuantityEntry" }
                        }
                    }
                }),
            ),
            (
                "StageResultRef",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["ref_id", "stage_id", "kind", "availability"],
                    "properties": {
                        "ref_id": { "$ref": "#/$defs/DomainId" },
                        "stage_id": { "$ref": "#/$defs/DomainId" },
                        "kind": { "$ref": "#/$defs/DomainId" },
                        "content_sha256": { "$ref": "#/$defs/Sha256Hex" },
                        "availability": { "$ref": "#/$defs/Availability" }
                    }
                }),
            ),
            (
                "ResultsSummary",
                json!({
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["stage_id", "latest_scalar", "stage_result_refs"],
                    "properties": {
                        "stage_id": nullable_ref("DomainId"),
                        "latest_scalar": nullable_ref("ScalarObservation"),
                        "stage_result_refs": {
                            "type": "array",
                            "maxItems": MAX_RESULT_REFS,
                            "items": { "$ref": "#/$defs/StageResultRef" }
                        }
                    }
                }),
            ),
        ],
    )
}
