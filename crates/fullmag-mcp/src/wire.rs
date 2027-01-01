//! Wire serialization, dual `structuredContent` + `TextContent` encoding,
//! closed JSON Schema 2020-12 validation, and 64 KiB total UTF-8 wire budget.

use crate::errors::{domain_error_envelope, WireError, WireErrorEnvelope};
use crate::limits::{
    MAX_DIAGNOSTICS_SCAN, MAX_PAGE_LIMIT, MAX_RESPONSE_WIRE_BYTES, MAX_RESULT_REFS,
    MAX_RESULT_SCALARS, MAX_RPC_ID_BYTES, MAX_STAGE_IDS, OBSERVER_SCHEMA_VERSION,
};
use fullmag_application::agent_control::{
    validate_cursor_handle, validate_domain_id, validate_sha256_hex, Availability, DecimalU64,
    LiveRef, Observation, ObservationData, ObservationSource, QuantityValueStatus, ReadError,
    WarningCode,
};
use serde::Serialize;
use serde_json::{json, Map, Value};

/// JSON-RPC 2.0 request identifier used for exact wire byte-budget accounting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RequestId {
    Number(i64),
    String(String),
}

impl RequestId {
    pub fn validate(&self) -> Result<(), WireError> {
        if let Self::String(s) = self {
            if s.is_empty() || s.len() > MAX_RPC_ID_BYTES {
                return Err(WireError::InvalidRequestId(format!(
                    "string JSON-RPC id length {} outside 1..={MAX_RPC_ID_BYTES}",
                    s.len()
                )));
            }
        }
        Ok(())
    }

    pub fn to_json_value(&self) -> Value {
        match self {
            Self::Number(n) => Value::from(*n),
            Self::String(s) => Value::from(s.clone()),
        }
    }

    pub fn from_json_value(value: &Value) -> Result<Self, WireError> {
        let id = match value {
            Value::Number(n) => n
                .as_i64()
                .map(Self::Number)
                .ok_or_else(|| WireError::InvalidRequestId("non-i64 numeric request id".into()))?,
            Value::String(s) => Self::String(s.clone()),
            _ => {
                return Err(WireError::InvalidRequestId(
                    "request id must be integer or string".into(),
                ));
            }
        };
        id.validate()?;
        Ok(id)
    }
}

/// Encoded MCP tool call payload verified to fit within the 64 KiB UTF-8 wire budget.
#[derive(Clone, Debug, PartialEq)]
pub struct WireReply {
    pub text_json: String,
    pub structured_content: Value,
    pub is_error: bool,
    pub total_wire_bytes: usize,
}

#[derive(Serialize)]
struct WireSuccessEnvelope<'a> {
    schema: &'static str,
    request_id: &'a str,
    #[serde(rename = "ref")]
    ref_pin: &'a LiveRef,
    source: ObservationSource,
    revision: DecimalU64,
    availability: Availability,
    data: &'a Option<ObservationData>,
    warnings: &'a [WarningCode],
    truncated: bool,
    next_cursor: &'a Option<String>,
}

/// Encode an `Observation` into a bounded `WireReply`, enforcing invariants,
/// non-finite rejection, domain-ID bounds, and the 64 KiB total JSON-RPC UTF-8 budget
/// including the escaped `TextContent` copy and `RequestId`.
pub fn encode_result(
    id: RequestId,
    request_id: &str,
    data: Observation,
) -> Result<WireReply, WireError> {
    id.validate()?;
    validate_domain_id(request_id, "request_id")
        .map_err(|e| WireError::InvalidDomainIdentifier(e.to_string()))?;
    validate_observation(&data)?;

    let envelope = WireSuccessEnvelope {
        schema: OBSERVER_SCHEMA_VERSION,
        request_id,
        ref_pin: &data.ref_pin,
        source: data.source,
        revision: data.revision,
        availability: data.availability,
        data: &data.data,
        warnings: &data.warnings,
        truncated: data.truncated,
        next_cursor: &data.next_cursor,
    };

    let structured_content =
        serde_json::to_value(&envelope).map_err(|e| WireError::SerializationFailed(e.to_string()))?;
    let text_json = serde_json::to_string(&structured_content)
        .map_err(|e| WireError::SerializationFailed(e.to_string()))?;

    let total_wire_bytes =
        measure_call_tool_wire_bytes(&id, &text_json, &structured_content, false)?;
    if total_wire_bytes > MAX_RESPONSE_WIRE_BYTES {
        return Err(WireError::ResultTooLarge {
            actual_bytes: total_wire_bytes,
            max_bytes: MAX_RESPONSE_WIRE_BYTES,
        });
    }

    Ok(WireReply {
        text_json,
        structured_content,
        is_error: false,
        total_wire_bytes,
    })
}

/// Encode a `ReadError` into the closed error schema branch (`isError = true`).
pub fn encode_error(
    id: RequestId,
    request_id: &str,
    error: &ReadError,
) -> Result<WireReply, WireError> {
    id.validate()?;
    let envelope = domain_error_envelope(request_id, error)?;
    let structured_content =
        serde_json::to_value(&envelope).map_err(|e| WireError::SerializationFailed(e.to_string()))?;
    let text_json = serde_json::to_string(&structured_content)
        .map_err(|e| WireError::SerializationFailed(e.to_string()))?;

    let total_wire_bytes =
        measure_call_tool_wire_bytes(&id, &text_json, &structured_content, true)?;
    if total_wire_bytes > MAX_RESPONSE_WIRE_BYTES {
        return Err(WireError::ResultTooLarge {
            actual_bytes: total_wire_bytes,
            max_bytes: MAX_RESPONSE_WIRE_BYTES,
        });
    }

    Ok(WireReply {
        text_json,
        structured_content,
        is_error: true,
        total_wire_bytes,
    })
}

/// Compute the exact serialized UTF-8 byte length of the complete JSON-RPC 2.0
/// `tools/call` response envelope including `id`, `structuredContent`, escaped
/// `TextContent`, `isError`, and `resultType`.
pub fn measure_call_tool_wire_bytes(
    id: &RequestId,
    text_json: &str,
    structured_content: &Value,
    is_error: bool,
) -> Result<usize, WireError> {
    id.validate()?;
    let wire_envelope = json!({
        "jsonrpc": "2.0",
        "id": id.to_json_value(),
        "result": {
            "content": [
                {
                    "type": "text",
                    "text": text_json
                }
            ],
            "structuredContent": structured_content,
            "isError": is_error,
            "resultType": "complete"
        }
    });
    serde_json::to_vec(&wire_envelope)
        .map(|bytes| bytes.len())
        .map_err(|e| WireError::SerializationFailed(e.to_string()))
}

fn validate_observation(obs: &Observation) -> Result<(), WireError> {
    obs.ref_pin
        .validate()
        .map_err(|e| WireError::InvalidDomainIdentifier(e.to_string()))?;
    if let Some(ref cur) = obs.next_cursor {
        validate_cursor_handle(cur)
            .map_err(|e| WireError::InvalidDomainIdentifier(e.to_string()))?;
    }

    match obs.availability {
        Availability::Unavailable => {
            if obs.data.is_some() {
                return Err(WireError::InvalidObservationState(
                    "availability=unavailable requires data=null".into(),
                ));
            }
            if obs.warnings.is_empty() {
                return Err(WireError::InvalidObservationState(
                    "availability=unavailable requires at least one reason warning".into(),
                ));
            }
        }
        Availability::Available | Availability::Partial => {
            if obs.data.is_none() {
                return Err(WireError::InvalidObservationState(
                    "availability=available|partial requires non-null data".into(),
                ));
            }
        }
    }

    if let Some(ref payload) = obs.data {
        validate_observation_data(payload)?;
    }

    Ok(())
}

fn validate_id(val: &str, field: &'static str) -> Result<(), WireError> {
    validate_domain_id(val, field).map_err(|e| WireError::InvalidDomainIdentifier(e.to_string()))
}

fn validate_observation_data(data: &ObservationData) -> Result<(), WireError> {
    match data {
        ObservationData::Session(s) => {
            validate_id(&s.session_status, "session_status")?;
            validate_id(&s.runtime_status, "runtime_status")?;
            validate_id(&s.connectivity_status, "connectivity_status")?;
            if let Some(ref sid) = s.active_stage_id {
                validate_id(sid, "active_stage_id")?;
            }
            if s.stage_ids.len() > MAX_STAGE_IDS {
                return Err(WireError::InvalidObservationState(format!(
                    "stage_ids length {} exceeds {MAX_STAGE_IDS}",
                    s.stage_ids.len()
                )));
            }
            for sid in &s.stage_ids {
                validate_id(sid, "stage_ids[]")?;
            }
            validate_id(&s.api_version, "api_version")?;
            validate_id(&s.catalog_version, "catalog_version")?;
            validate_id(&s.active_lane.authored_backend, "active_lane.authored_backend")?;
            validate_id(
                &s.active_lane.requested_backend,
                "active_lane.requested_backend",
            )?;
            if let Some(ref rb) = s.active_lane.resolved_backend {
                validate_id(rb, "active_lane.resolved_backend")?;
            }
            for (op, avail) in &s.active_lane.operations {
                validate_id(op, "active_lane.operations.key")?;
                if let Some(ref code) = avail.reason_code {
                    validate_id(code, "active_lane.operations.reason_code")?;
                }
            }
        }
        ObservationData::Model(m) => {
            if m.objects.len() > MAX_PAGE_LIMIT as usize {
                return Err(WireError::InvalidObservationState(format!(
                    "model objects length {} exceeds {MAX_PAGE_LIMIT}",
                    m.objects.len()
                )));
            }
            for obj in &m.objects {
                validate_id(&obj.object_id, "object_id")?;
                validate_id(&obj.role, "role")?;
                validate_id(&obj.geometry_kind, "geometry_kind")?;
                if let Some(ref mat) = obj.material_ref {
                    validate_id(&mat.material_id, "material_id")?;
                    validate_id(&mat.material_class, "material_class")?;
                    for param in mat.si_parameters.values() {
                        validate_id(&param.unit, "si_parameter.unit")?;
                    }
                }
                for module in &obj.physics_modules {
                    validate_id(module, "physics_modules[]")?;
                }
            }
        }
        ObservationData::Script(sc) => {
            sc.validate()
                .map_err(|e| WireError::InvalidDomainIdentifier(e.to_string()))?;
        }
        ObservationData::Execution(ex) => {
            if let Some(ref tier) = ex.authored {
                validate_id(&tier.backend, "authored.backend")?;
                validate_id(&tier.discretization, "authored.discretization")?;
                validate_id(&tier.device, "authored.device")?;
                validate_id(&tier.precision, "authored.precision")?;
                validate_id(&tier.mode, "authored.mode")?;
            }
            if let Some(ref tier) = ex.requested {
                validate_id(&tier.backend, "requested.backend")?;
                validate_id(&tier.discretization, "requested.discretization")?;
                validate_id(&tier.device, "requested.device")?;
                validate_id(&tier.precision, "requested.precision")?;
                validate_id(&tier.mode, "requested.mode")?;
            }
            if let Some(ref tier) = ex.resolved {
                validate_id(&tier.backend, "resolved.backend")?;
                validate_id(&tier.discretization, "resolved.discretization")?;
                validate_id(&tier.device, "resolved.device")?;
                validate_id(&tier.precision, "resolved.precision")?;
                validate_id(&tier.mode, "resolved.mode")?;
            }
            if let Some(ref tier) = ex.executed {
                validate_id(&tier.backend, "executed.backend")?;
                validate_id(&tier.discretization, "executed.discretization")?;
                validate_id(&tier.device, "executed.device")?;
                validate_id(&tier.precision, "executed.precision")?;
                validate_id(&tier.mode, "executed.mode")?;
                validate_id(&tier.attempt_id, "executed.attempt_id")?;
            }
            validate_id(&ex.evidence.worker_lifecycle_state, "worker_lifecycle_state")?;
        }
        ObservationData::SolverStatus(st) => {
            validate_id(&st.stage_id, "stage_id")?;
            validate_id(&st.status, "status")?;
            if let Some(ref kind) = st.stage_kind {
                validate_id(kind, "stage_kind")?;
            }
            if let Some(ref metric) = st.metric {
                metric
                    .validate()
                    .map_err(|e| WireError::InvalidObservationState(e.to_string()))?;
            }
            if st.available_stage_ids.len() > MAX_STAGE_IDS {
                return Err(WireError::InvalidObservationState(format!(
                    "available_stage_ids length {} exceeds {MAX_STAGE_IDS}",
                    st.available_stage_ids.len()
                )));
            }
            for sid in &st.available_stage_ids {
                validate_id(sid, "available_stage_ids[]")?;
            }
        }
        ObservationData::Performance(perf) => {
            if let Some(ref wid) = perf.window_id {
                validate_id(wid, "window_id")?;
            }
            for rate in [
                perf.solver_rate.as_ref(),
                perf.end_to_end_rate.as_ref(),
                perf.publish_rate.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                validate_id(&rate.unit, "rate.unit")?;
                validate_id(&rate.window_scope, "rate.window_scope")?;
            }
        }
        ObservationData::Diagnostics(diag) => {
            if diag.scanned_records > MAX_DIAGNOSTICS_SCAN {
                return Err(WireError::InvalidObservationState(format!(
                    "scanned_records {} exceeds {MAX_DIAGNOSTICS_SCAN}",
                    diag.scanned_records
                )));
            }
            if diag.entries.len() > MAX_PAGE_LIMIT as usize {
                return Err(WireError::InvalidObservationState(format!(
                    "diagnostics entries {} exceeds {MAX_PAGE_LIMIT}",
                    diag.entries.len()
                )));
            }
            for entry in &diag.entries {
                validate_id(&entry.code, "diagnostic.code")?;
                validate_id(&entry.category, "diagnostic.category")?;
                for (k, v) in &entry.safe_params {
                    validate_id(k, "diagnostic.safe_params.key")?;
                    if let fullmag_application::agent_control::SafeParamValue::Code(code) = v {
                        validate_id(code, "diagnostic.safe_params.code")?;
                    }
                }
            }
        }
        ObservationData::Results(res) => {
            if let Some(ref sid) = res.stage_id {
                validate_id(sid, "results.stage_id")?;
            }
            if let Some(ref obs) = res.latest_scalar {
                validate_id(&obs.run_id, "latest_scalar.run_id")?;
                if let Some(ref aid) = obs.attempt_id {
                    validate_id(aid, "latest_scalar.attempt_id")?;
                }
                if obs.quantities.len() > MAX_RESULT_SCALARS {
                    return Err(WireError::InvalidObservationState(format!(
                        "latest_scalar quantities {} exceeds {MAX_RESULT_SCALARS}",
                        obs.quantities.len()
                    )));
                }
                for q in &obs.quantities {
                    validate_id(&q.quantity_id, "quantity_id")?;
                    validate_id(&q.unit, "quantity.unit")?;
                    match q.status {
                        QuantityValueStatus::Verified if q.value.is_none() => {
                            return Err(WireError::InvalidObservationState(
                                "verified quantity must carry a finite value".into(),
                            ));
                        }
                        QuantityValueStatus::Missing | QuantityValueStatus::Unlinked
                            if q.value.is_some() =>
                        {
                            return Err(WireError::InvalidObservationState(
                                "missing/unlinked quantity must have value=null".into(),
                            ));
                        }
                        _ => {}
                    }
                }
            }
            if res.stage_result_refs.len() > MAX_RESULT_REFS {
                return Err(WireError::InvalidObservationState(format!(
                    "stage_result_refs {} exceeds {MAX_RESULT_REFS}",
                    res.stage_result_refs.len()
                )));
            }
            for r in &res.stage_result_refs {
                validate_id(&r.ref_id, "stage_result_ref.ref_id")?;
                validate_id(&r.stage_id, "stage_result_ref.stage_id")?;
                validate_id(&r.kind, "stage_result_ref.kind")?;
                if let Some(ref sha) = r.content_sha256 {
                    validate_sha256_hex(sha)
                        .map_err(|e| WireError::InvalidDomainIdentifier(e.to_string()))?;
                }
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Self-Contained JSON Schema 2020-12 Validator
// ---------------------------------------------------------------------------

/// Validate a JSON instance against a self-contained closed JSON Schema 2020-12
/// object produced by [`crate::catalog`].
pub fn validate_against_schema(
    schema: &Map<String, Value>,
    instance: &Value,
) -> Result<(), String> {
    let defs = schema.get("$defs").and_then(Value::as_object);
    validate_node(&Value::Object(schema.clone()), instance, defs, "$")
}

fn validate_node(
    schema: &Value,
    instance: &Value,
    defs: Option<&Map<String, Value>>,
    path: &str,
) -> Result<(), String> {
    let Some(obj) = schema.as_object() else {
        return match schema {
            Value::Bool(true) => Ok(()),
            Value::Bool(false) => Err(format!("{path}: disallowed by false schema")),
            _ => Err(format!("{path}: invalid non-object schema")),
        };
    };

    if let Some(ref_str) = obj.get("$ref").and_then(Value::as_str) {
        let key = ref_str
            .strip_prefix("#/$defs/")
            .ok_or_else(|| format!("{path}: unsupported non-local $ref {ref_str}"))?;
        let target = defs
            .and_then(|d| d.get(key))
            .ok_or_else(|| format!("{path}: unresolved $ref {ref_str}"))?;
        return validate_node(target, instance, defs, path);
    }

    if let Some(expected_const) = obj.get("const") {
        if instance != expected_const {
            return Err(format!("{path}: expected const {expected_const}, got {instance}"));
        }
    }

    if let Some(enum_vals) = obj.get("enum").and_then(Value::as_array) {
        if !enum_vals.iter().any(|v| v == instance) {
            return Err(format!("{path}: value {instance} not in allowed enum"));
        }
    }

    if let Some(type_val) = obj.get("type") {
        if !matches_json_type(type_val, instance) {
            return Err(format!("{path}: expected type {type_val}, got {instance}"));
        }
    }

    if let Some(one_of) = obj.get("oneOf").and_then(Value::as_array) {
        let mut matched = 0usize;
        let mut first_err = None;
        for branch in one_of {
            match validate_node(branch, instance, defs, path) {
                Ok(()) => matched += 1,
                Err(e) if first_err.is_none() => first_err = Some(e),
                Err(_) => {}
            }
        }
        if matched != 1 {
            return Err(format!(
                "{path}: expected exactly 1 oneOf branch to match, got {matched} (first error: {})",
                first_err.unwrap_or_else(|| "multiple branches matched".into())
            ));
        }
    }

    if let Some(any_of) = obj.get("anyOf").and_then(Value::as_array) {
        let mut matched = false;
        let mut first_err = None;
        for branch in any_of {
            match validate_node(branch, instance, defs, path) {
                Ok(()) => {
                    matched = true;
                    break;
                }
                Err(e) if first_err.is_none() => first_err = Some(e),
                Err(_) => {}
            }
        }
        if !matched {
            return Err(format!(
                "{path}: no anyOf branch matched ({})",
                first_err.unwrap_or_default()
            ));
        }
    }

    if let Some(all_of) = obj.get("allOf").and_then(Value::as_array) {
        for branch in all_of {
            validate_node(branch, instance, defs, path)?;
        }
    }

    if let Some(not_schema) = obj.get("not") {
        if validate_node(not_schema, instance, defs, path).is_ok() {
            return Err(format!("{path}: matched forbidden `not` schema"));
        }
    }

    match instance {
        Value::String(s) => {
            if let Some(min_len) = obj.get("minLength").and_then(Value::as_u64) {
                if (s.chars().count() as u64) < min_len {
                    return Err(format!("{path}: string shorter than minLength {min_len}"));
                }
            }
            if let Some(max_len) = obj.get("maxLength").and_then(Value::as_u64) {
                // Enforce both Unicode char count and UTF-8 byte cap for strict wire bounds.
                if (s.len() as u64) > max_len {
                    return Err(format!("{path}: string exceeds maxLength {max_len} bytes"));
                }
            }
            if let Some(pattern) = obj.get("pattern").and_then(Value::as_str) {
                if !matches_known_pattern(pattern, s)? {
                    return Err(format!("{path}: string {s:?} does not match pattern {pattern}"));
                }
            }
        }
        Value::Number(n) => {
            let f = n
                .as_f64()
                .ok_or_else(|| format!("{path}: non-representable JSON number"))?;
            if !f.is_finite() {
                return Err(format!("{path}: non-finite number"));
            }
            if let Some(min_val) = obj.get("minimum").and_then(Value::as_f64) {
                if f < min_val {
                    return Err(format!("{path}: {f} < minimum {min_val}"));
                }
            }
            if let Some(max_val) = obj.get("maximum").and_then(Value::as_f64) {
                if f > max_val {
                    return Err(format!("{path}: {f} > maximum {max_val}"));
                }
            }
        }
        Value::Array(arr) => {
            if let Some(min_items) = obj.get("minItems").and_then(Value::as_u64) {
                if (arr.len() as u64) < min_items {
                    return Err(format!("{path}: array length {} < minItems {min_items}", arr.len()));
                }
            }
            if let Some(max_items) = obj.get("maxItems").and_then(Value::as_u64) {
                if (arr.len() as u64) > max_items {
                    return Err(format!("{path}: array length {} > maxItems {max_items}", arr.len()));
                }
            }
            if let Some(items_schema) = obj.get("items") {
                for (idx, item) in arr.iter().enumerate() {
                    validate_node(items_schema, item, defs, &format!("{path}[{idx}]"))?;
                }
            }
        }
        Value::Object(map) => {
            if let Some(req) = obj.get("required").and_then(Value::as_array) {
                for key_val in req {
                    if let Some(key) = key_val.as_str() {
                        if !map.contains_key(key) {
                            return Err(format!("{path}: missing required key {key:?}"));
                        }
                    }
                }
            }
            let props = obj.get("properties").and_then(Value::as_object);
            let pat_props = obj.get("patternProperties").and_then(Value::as_object);
            let additional = obj.get("additionalProperties");

            for (k, v) in map {
                let mut matched_key = false;
                if let Some(p_schema) = props.and_then(|p| p.get(k)) {
                    matched_key = true;
                    validate_node(p_schema, v, defs, &format!("{path}.{k}"))?;
                }
                if let Some(pats) = pat_props {
                    for (pat, p_schema) in pats {
                        if matches_known_pattern(pat, k)? {
                            matched_key = true;
                            validate_node(p_schema, v, defs, &format!("{path}.{k}"))?;
                        }
                    }
                }
                if !matched_key {
                    if let Some(add_schema) = additional {
                        if add_schema == &Value::Bool(false) {
                            return Err(format!("{path}: unknown property {k:?}"));
                        }
                        validate_node(add_schema, v, defs, &format!("{path}.{k}"))?;
                    }
                }
            }
        }
        Value::Null | Value::Bool(_) => {}
    }

    Ok(())
}

fn matches_json_type(type_val: &Value, instance: &Value) -> bool {
    let check_single = |t: &str| match t {
        "null" => instance.is_null(),
        "boolean" => instance.is_boolean(),
        "string" => instance.is_string(),
        "array" => instance.is_array(),
        "object" => instance.is_object(),
        "number" => instance.is_number(),
        "integer" => instance
            .as_i64()
            .is_some()
            || instance.as_u64().is_some(),
        _ => false,
    };
    match type_val {
        Value::String(s) => check_single(s),
        Value::Array(arr) => arr.iter().any(|v| v.as_str().is_some_and(check_single)),
        _ => false,
    }
}

fn matches_known_pattern(pattern: &str, value: &str) -> Result<bool, String> {
    match pattern {
        "^(0|[1-9][0-9]{0,19})$" => Ok(DecimalU64::parse_canonical(value).is_ok()),
        "^[0-9a-f]{64}$" => Ok(validate_sha256_hex(value).is_ok()),
        "^[A-Za-z0-9._-]{1,128}$" => Ok(validate_cursor_handle(value).is_ok()),
        "^[a-z][a-z0-9_.-]{0,63}$" => {
            let b = value.as_bytes();
            Ok(!b.is_empty()
                && b.len() <= 64
                && b[0].is_ascii_lowercase()
                && b[1..]
                    .iter()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'.' | b'-')))
        }
        other => Err(format!("unregistered schema regex pattern: {other}")),
    }
}

/// Helper to deserialize an error envelope for testing/verification.
pub fn parse_error_envelope(value: &Value) -> Result<WireErrorEnvelope, serde_json::Error> {
    serde_json::from_value(value.clone())
}
