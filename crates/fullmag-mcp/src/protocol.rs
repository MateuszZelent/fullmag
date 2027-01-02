//! Pure pre-dispatch Streamable HTTP / JSON-RPC 2.0 protocol profile validator
//! for MCP `2026-07-28` (default stateless) and opt-in `2025-11-25` / `2025-06-18` (legacy).
//!
//! All header, version, batch, and request-ID checks run strictly BEFORE any
//! `ToolService` or `Observer` method is dispatched.

use crate::limits::MAX_RPC_ID_BYTES;
use crate::transport::{
    WireProfile, JSONRPC_HEADER_MISMATCH_CODE, JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE,
    MCP_PROTOCOL_VERSION_2025_06_18, MCP_PROTOCOL_VERSION_2025_11_25,
    MCP_PROTOCOL_VERSION_2026_07_28,
};
use http::{HeaderMap, StatusCode};
use serde_json::{json, Map, Value};

pub(crate) const HEADER_MCP_PROTOCOL_VERSION: &str = "mcp-protocol-version";
pub(crate) const HEADER_MCP_METHOD: &str = "mcp-method";
pub(crate) const HEADER_MCP_NAME: &str = "mcp-name";
pub(crate) const HEADER_MCP_SESSION_ID: &str = "mcp-session-id";
pub(crate) const META_PROTOCOL_VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";

/// Verified pre-dispatch JSON-RPC request metadata passed to the transport layer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedRequest {
    pub rpc_id: Value,
    pub method: String,
    pub protocol_version: String,
    /// When `Mcp-Name` matched via percent-decoding and the decoded name is
    /// plain visible ASCII, holds the canonical ASCII header value for SDK forwarding.
    pub normalized_ascii_mcp_name: Option<String>,
}

/// Structured pre-dispatch protocol rejection converted to an HTTP JSON-RPC error.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProtocolRejection {
    pub status: StatusCode,
    pub id: Value,
    pub code: i32,
    pub message: String,
    pub data: Option<Value>,
}

impl ProtocolRejection {
    fn new(
        status: StatusCode,
        id: Value,
        code: i32,
        message: impl Into<String>,
        data: Option<Value>,
    ) -> Self {
        Self {
            status,
            id,
            code,
            message: message.into(),
            data,
        }
    }
}

/// Decode strict RFC 3986 percent-encoding (`%XX` -> UTF-8 bytes) for `Mcp-Name`.
/// Rejects truncated or non-hex `%` sequences and invalid UTF-8 sequences.
pub fn decode_percent_utf8(raw: &str) -> Result<String, &'static str> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("truncated percent-encoding escape in Mcp-Name");
            }
            let hi = hex_nibble(bytes[i + 1]).ok_or("invalid hex escape in Mcp-Name")?;
            let lo = hex_nibble(bytes[i + 2]).ok_or("invalid hex escape in Mcp-Name")?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "percent-decoded Mcp-Name is not valid UTF-8")
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn is_plain_ascii_header_token(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

fn match_mcp_name(header_val: &str, body_val: &str) -> Result<Option<String>, &'static str> {
    if header_val == body_val {
        return Ok(None);
    }
    if header_val.contains('%') {
        let decoded = decode_percent_utf8(header_val)?;
        if decoded == body_val {
            let normalized = if is_plain_ascii_header_token(&decoded) {
                Some(decoded)
            } else {
                None
            };
            return Ok(normalized);
        }
    }
    Err("Mcp-Name header does not match target name")
}

fn extract_single_header<'a>(
    headers: &'a HeaderMap,
    name: &'static str,
) -> Result<Option<&'a str>, String> {
    let mut iter = headers.get_all(name).iter();
    let Some(first) = iter.next() else {
        return Ok(None);
    };
    if iter.next().is_some() {
        return Err(format!("duplicate {name} header"));
    }
    let value = first
        .to_str()
        .map_err(|_| format!("non-ASCII {name} header"))?
        .trim();
    if value.is_empty() {
        return Err(format!("empty {name} header"));
    }
    Ok(Some(value))
}

/// Validate a parsed JSON-RPC payload and HTTP headers against `profile`
/// strictly before dispatching into `rmcp` or `ToolService`.
pub fn validate_request(
    profile: WireProfile,
    headers: &HeaderMap,
    parsed: &Value,
) -> Result<ValidatedRequest, ProtocolRejection> {
    let Some(obj) = parsed.as_object() else {
        return Err(ProtocolRejection::new(
            StatusCode::BAD_REQUEST,
            Value::Null,
            -32600,
            "Invalid Request: expected a single JSON-RPC object (batch requests are unsupported)",
            None,
        ));
    };

    let rpc_id = obj.get("id").cloned().unwrap_or(Value::Null);
    if let Some(id_str) = rpc_id.as_str() {
        if id_str.len() > MAX_RPC_ID_BYTES {
            return Err(ProtocolRejection::new(
                StatusCode::BAD_REQUEST,
                Value::Null,
                -32600,
                "Invalid Request: string JSON-RPC id exceeds 128 UTF-8 bytes",
                None,
            ));
        }
    } else if !(rpc_id.is_null() || rpc_id.is_i64() || rpc_id.is_u64()) {
        return Err(ProtocolRejection::new(
            StatusCode::BAD_REQUEST,
            Value::Null,
            -32600,
            "Invalid Request: id must be a string, integer, or null",
            None,
        ));
    }

    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(ProtocolRejection::new(
            StatusCode::BAD_REQUEST,
            rpc_id,
            -32600,
            "Invalid Request: jsonrpc must be \"2.0\"",
            None,
        ));
    }

    let Some(body_method) = obj.get("method").and_then(Value::as_str) else {
        return Err(ProtocolRejection::new(
            StatusCode::BAD_REQUEST,
            rpc_id,
            -32600,
            "Invalid Request: missing string method",
            None,
        ));
    };

    let header_version = extract_single_header(headers, HEADER_MCP_PROTOCOL_VERSION).map_err(
        |msg| {
            ProtocolRejection::new(
                StatusCode::BAD_REQUEST,
                rpc_id.clone(),
                JSONRPC_HEADER_MISMATCH_CODE,
                msg,
                None,
            )
        },
    )?;
    let header_method = extract_single_header(headers, HEADER_MCP_METHOD).map_err(|msg| {
        ProtocolRejection::new(
            StatusCode::BAD_REQUEST,
            rpc_id.clone(),
            JSONRPC_HEADER_MISMATCH_CODE,
            msg,
            None,
        )
    })?;
    let header_name = extract_single_header(headers, HEADER_MCP_NAME).map_err(|msg| {
        ProtocolRejection::new(
            StatusCode::BAD_REQUEST,
            rpc_id.clone(),
            JSONRPC_HEADER_MISMATCH_CODE,
            msg,
            None,
        )
    })?;
    let header_session_id =
        extract_single_header(headers, HEADER_MCP_SESSION_ID).map_err(|msg| {
            ProtocolRejection::new(
                StatusCode::BAD_REQUEST,
                rpc_id.clone(),
                JSONRPC_HEADER_MISMATCH_CODE,
                msg,
                None,
            )
        })?;

    let meta_version = obj
        .get("params")
        .and_then(Value::as_object)
        .and_then(|p| p.get("_meta"))
        .and_then(Value::as_object)
        .and_then(|m| m.get(META_PROTOCOL_VERSION_KEY))
        .and_then(Value::as_str);

    // Header vs _meta protocolVersion disagreement is ALWAYS HeaderMismatch (-32020)
    // and must never silently downgrade to a legacy era.
    if let (Some(hv), Some(mv)) = (header_version, meta_version) {
        if hv != mv {
            return Err(ProtocolRejection::new(
                StatusCode::BAD_REQUEST,
                rpc_id,
                JSONRPC_HEADER_MISMATCH_CODE,
                "HeaderMismatch: MCP-Protocol-Version header disagrees with _meta protocolVersion",
                Some(json!({ "header": hv, "meta": mv })),
            ));
        }
    }

    match profile {
        WireProfile::Modern2026 => {
            if body_method == "initialize" || body_method == "notifications/initialized" {
                let requested = obj
                    .get("params")
                    .and_then(Value::as_object)
                    .and_then(|p| p.get("protocolVersion"))
                    .and_then(Value::as_str)
                    .or(header_version)
                    .or(meta_version)
                    .unwrap_or("legacy-initialize");
                return Err(ProtocolRejection::new(
                    StatusCode::BAD_REQUEST,
                    rpc_id,
                    JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE,
                    "Unsupported protocol version: legacy initialize handshake is disabled",
                    Some(json!({
                        "requested": requested,
                        "supported": profile.supported_version_strings(),
                    })),
                ));
            }
            validate_modern_2026_request(
                profile,
                rpc_id,
                body_method,
                obj,
                header_version,
                meta_version,
                header_method,
                header_name,
            )
        }
        WireProfile::Dual2026AndLegacy2025 => {
            if body_method == "initialize" {
                return validate_dual_initialize(
                    profile,
                    rpc_id,
                    obj,
                    header_version,
                    meta_version,
                    header_method,
                    header_name,
                );
            }

            let effective_version = header_version.or(meta_version);
            match effective_version {
                Some(v)
                    if v == MCP_PROTOCOL_VERSION_2025_11_25
                        || v == MCP_PROTOCOL_VERSION_2025_06_18 =>
                {
                    Ok(ValidatedRequest {
                        rpc_id,
                        method: body_method.to_owned(),
                        protocol_version: v.to_owned(),
                        normalized_ascii_mcp_name: None,
                    })
                }
                Some(MCP_PROTOCOL_VERSION_2026_07_28) => validate_modern_2026_request(
                    profile,
                    rpc_id,
                    body_method,
                    obj,
                    header_version,
                    meta_version,
                    header_method,
                    header_name,
                ),
                Some(other) => Err(ProtocolRejection::new(
                    StatusCode::BAD_REQUEST,
                    rpc_id,
                    JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE,
                    "Unsupported protocol version",
                    Some(json!({
                        "requested": other,
                        "supported": profile.supported_version_strings(),
                    })),
                )),
                None => {
                    if header_session_id.is_some() {
                        Ok(ValidatedRequest {
                            rpc_id,
                            method: body_method.to_owned(),
                            protocol_version: MCP_PROTOCOL_VERSION_2025_11_25.to_owned(),
                            normalized_ascii_mcp_name: None,
                        })
                    } else {
                        Err(ProtocolRejection::new(
                            StatusCode::BAD_REQUEST,
                            rpc_id,
                            JSONRPC_HEADER_MISMATCH_CODE,
                            "HeaderMismatch: missing MCP-Protocol-Version header",
                            None,
                        ))
                    }
                }
            }
        }
    }
}

fn validate_dual_initialize(
    profile: WireProfile,
    rpc_id: Value,
    obj: &Map<String, Value>,
    header_version: Option<&str>,
    meta_version: Option<&str>,
    header_method: Option<&str>,
    header_name: Option<&str>,
) -> Result<ValidatedRequest, ProtocolRejection> {
    let Some(requested) = obj
        .get("params")
        .and_then(Value::as_object)
        .and_then(|p| p.get("protocolVersion"))
        .and_then(Value::as_str)
    else {
        return Err(ProtocolRejection::new(
            StatusCode::BAD_REQUEST,
            rpc_id,
            -32602,
            "Invalid params: initialize requires string protocolVersion",
            None,
        ));
    };

    // Any conflict between declared versions across HTTP header, _meta, and
    // params.protocolVersion fails closed with exact HeaderMismatch (-32020).
    if let Some(hv) = header_version {
        if hv != requested {
            return Err(ProtocolRejection::new(
                StatusCode::BAD_REQUEST,
                rpc_id,
                JSONRPC_HEADER_MISMATCH_CODE,
                "HeaderMismatch: MCP-Protocol-Version header conflicts with initialize params.protocolVersion",
                Some(json!({ "header": hv, "body": requested })),
            ));
        }
    }
    if let Some(mv) = meta_version {
        if mv != requested {
            return Err(ProtocolRejection::new(
                StatusCode::BAD_REQUEST,
                rpc_id,
                JSONRPC_HEADER_MISMATCH_CODE,
                "HeaderMismatch: _meta protocolVersion conflicts with initialize params.protocolVersion",
                Some(json!({ "meta": mv, "body": requested })),
            ));
        }
    }
    if let Some(hm) = header_method {
        if hm != "initialize" {
            return Err(ProtocolRejection::new(
                StatusCode::BAD_REQUEST,
                rpc_id,
                JSONRPC_HEADER_MISMATCH_CODE,
                "HeaderMismatch: Mcp-Method header conflicts with initialize method",
                Some(json!({ "header": hm, "body": "initialize" })),
            ));
        }
    }
    if let Some(unexpected_name) = header_name {
        return Err(ProtocolRejection::new(
            StatusCode::BAD_REQUEST,
            rpc_id,
            JSONRPC_HEADER_MISMATCH_CODE,
            "HeaderMismatch: unexpected Mcp-Name header on initialize",
            Some(json!({ "header": unexpected_name })),
        ));
    }

    if requested == MCP_PROTOCOL_VERSION_2025_11_25 || requested == MCP_PROTOCOL_VERSION_2025_06_18 {
        Ok(ValidatedRequest {
            rpc_id,
            method: "initialize".to_owned(),
            protocol_version: requested.to_owned(),
            normalized_ascii_mcp_name: None,
        })
    } else {
        Err(ProtocolRejection::new(
            StatusCode::BAD_REQUEST,
            rpc_id,
            JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE,
            "Unsupported protocol version for initialize",
            Some(json!({
                "requested": requested,
                "supported": profile.supported_version_strings(),
            })),
        ))
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_modern_2026_request(
    profile: WireProfile,
    rpc_id: Value,
    body_method: &str,
    obj: &Map<String, Value>,
    header_version: Option<&str>,
    meta_version: Option<&str>,
    header_method: Option<&str>,
    header_name: Option<&str>,
) -> Result<ValidatedRequest, ProtocolRejection> {
    let effective_version = header_version.or(meta_version);
    match effective_version {
        None => {
            return Err(ProtocolRejection::new(
                StatusCode::BAD_REQUEST,
                rpc_id,
                JSONRPC_HEADER_MISMATCH_CODE,
                "HeaderMismatch: missing MCP-Protocol-Version header",
                None,
            ));
        }
        Some(ver) if ver != MCP_PROTOCOL_VERSION_2026_07_28 => {
            return Err(ProtocolRejection::new(
                StatusCode::BAD_REQUEST,
                rpc_id,
                JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE,
                "Unsupported protocol version",
                Some(json!({
                    "requested": ver,
                    "supported": profile.supported_version_strings(),
                })),
            ));
        }
        Some(_) => {}
    }

    if header_version != Some(MCP_PROTOCOL_VERSION_2026_07_28) {
        return Err(ProtocolRejection::new(
            StatusCode::BAD_REQUEST,
            rpc_id,
            JSONRPC_HEADER_MISMATCH_CODE,
            "HeaderMismatch: MCP-Protocol-Version header is required in 2026-07-28",
            None,
        ));
    }

    // Strict 2026-07-28 self-describing metadata requires _meta["io.modelcontextprotocol/protocolVersion"].
    if meta_version != Some(MCP_PROTOCOL_VERSION_2026_07_28) {
        return Err(ProtocolRejection::new(
            StatusCode::BAD_REQUEST,
            rpc_id,
            JSONRPC_HEADER_MISMATCH_CODE,
            "HeaderMismatch: params._meta[\"io.modelcontextprotocol/protocolVersion\"] is required in 2026-07-28",
            Some(json!({
                "header": header_version,
                "meta": meta_version,
            })),
        ));
    }

    if header_method != Some(body_method) {
        return Err(ProtocolRejection::new(
            StatusCode::BAD_REQUEST,
            rpc_id,
            JSONRPC_HEADER_MISMATCH_CODE,
            "HeaderMismatch: Mcp-Method header must match JSON-RPC method",
            Some(json!({
                "header": header_method,
                "body": body_method,
            })),
        ));
    }

    let expected_name: Option<&str> = match body_method {
        "tools/call" | "prompts/get" => obj
            .get("params")
            .and_then(Value::as_object)
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str),
        "resources/read" => obj
            .get("params")
            .and_then(Value::as_object)
            .and_then(|p| p.get("uri"))
            .and_then(Value::as_str),
        _ => None,
    };

    let normalized_ascii_mcp_name = match (body_method, expected_name, header_name) {
        ("tools/call" | "prompts/get" | "resources/read", Some(expected), Some(actual)) => {
            match match_mcp_name(actual, expected) {
                Ok(normalized) => normalized,
                Err(reason) => {
                    return Err(ProtocolRejection::new(
                        StatusCode::BAD_REQUEST,
                        rpc_id,
                        JSONRPC_HEADER_MISMATCH_CODE,
                        format!("HeaderMismatch: {reason}"),
                        Some(json!({
                            "header": actual,
                            "body": expected,
                        })),
                    ));
                }
            }
        }
        ("tools/call" | "prompts/get" | "resources/read", expected, actual) => {
            return Err(ProtocolRejection::new(
                StatusCode::BAD_REQUEST,
                rpc_id,
                JSONRPC_HEADER_MISMATCH_CODE,
                "HeaderMismatch: Mcp-Name header must match target name",
                Some(json!({
                    "header": actual,
                    "body": expected,
                })),
            ));
        }
        (_, None, Some(unexpected)) => {
            return Err(ProtocolRejection::new(
                StatusCode::BAD_REQUEST,
                rpc_id,
                JSONRPC_HEADER_MISMATCH_CODE,
                "HeaderMismatch: unexpected Mcp-Name header for unnamed method",
                Some(json!({ "header": unexpected })),
            ));
        }
        _ => None,
    };

    Ok(ValidatedRequest {
        rpc_id,
        method: body_method.to_owned(),
        protocol_version: MCP_PROTOCOL_VERSION_2026_07_28.to_owned(),
        normalized_ascii_mcp_name,
    })
}
