//! Isolated Streamable HTTP MCP transport behind a Tower service boundary.
//!
//! Wraps the pinned official `rmcp` SDK (`=3.17.1`) in a thin `tower_service::Service`
//! adapter (`McpService`) compatible with Axum 0.7 (`http 1.x`, `http-body 1.x`,
//! `tower-service 0.3`) without duplicating the application HTTP stack or migrating Axum.

use bytes::Bytes;
use http::{header, HeaderMap, Method, Request, Response, StatusCode};
use http_body::Body;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorCode, ErrorData,
    Implementation, InitializeRequestParams, InitializeResult, ListToolsResult,
    PaginatedRequestParams, ProtocolVersion, ServerCapabilities, ServerConfig, Tool,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::tower::{
    StreamableHttpServerConfig, StreamableHttpService,
};
use rmcp::RoleServer;
use serde_json::{json, Map, Value};
use std::borrow::Cow;
use std::convert::Infallible;
use std::fmt::Display;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use tower_service::Service;

/// Maximum accepted decoded request body size on the MCP route (32 KiB).
pub const MAX_REQUEST_BODY_BYTES: usize = 32 * 1024;

/// Maximum serialized UTF-8 wire response body size (64 KiB).
pub const MAX_RESPONSE_WIRE_BYTES: usize = 64 * 1024;

/// Maximum UTF-8 byte length of a string JSON-RPC request ID.
pub const MAX_RPC_ID_BYTES: usize = 128;

/// Primary stateless MCP specification revision.
pub const MCP_PROTOCOL_VERSION_2026_07_28: &str = "2026-07-28";

/// Opt-in compatibility MCP specification revision.
pub const MCP_PROTOCOL_VERSION_2025_11_25: &str = "2025-11-25";

/// JSON-RPC protocol error code for HTTP header vs JSON-RPC body mismatch.
pub const JSONRPC_HEADER_MISMATCH_CODE: i32 = -32020;

/// JSON-RPC protocol error code for unsupported MCP protocol versions.
pub const JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE: i32 = -32022;

const HEADER_MCP_PROTOCOL_VERSION: &str = "mcp-protocol-version";
const HEADER_MCP_METHOD: &str = "mcp-method";
const HEADER_MCP_NAME: &str = "mcp-name";
const HEADER_MCP_SESSION_ID: &str = "mcp-session-id";
const META_PROTOCOL_VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";

/// Concrete boxed HTTP response body emitted by `McpService`.
pub type McpBody = BoxBody<Bytes, Infallible>;

/// Wire compatibility profile exposed by `McpService`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WireProfile {
    /// Stateless MCP `2026-07-28` only. Rejects `2025-11-25` and `initialize`.
    Modern2026,
    /// Explicit dual-era compatibility: `2026-07-28` plus opt-in `2025-11-25`
    /// `initialize` / `notifications/initialized` support.
    Dual2026AndLegacy2025,
}

impl WireProfile {
    /// Ordered list of MCP protocol versions supported by this profile.
    pub fn supported_versions(self) -> &'static [ProtocolVersion] {
        match self {
            Self::Modern2026 => &[ProtocolVersion::V_2026_07_28],
            Self::Dual2026AndLegacy2025 => &[
                ProtocolVersion::V_2026_07_28,
                ProtocolVersion::V_2025_11_25,
            ],
        }
    }

    fn supported_version_strings(self) -> Vec<&'static str> {
        match self {
            Self::Modern2026 => vec![MCP_PROTOCOL_VERSION_2026_07_28],
            Self::Dual2026AndLegacy2025 => vec![
                MCP_PROTOCOL_VERSION_2026_07_28,
                MCP_PROTOCOL_VERSION_2025_11_25,
            ],
        }
    }
}

/// Transport-level tool metadata exposed via `tools/list`.
#[derive(Clone, Debug)]
pub struct ToolDescriptor {
    pub name: String,
    pub title: Option<String>,
    pub description: String,
    pub input_schema: Map<String, Value>,
    pub output_schema: Option<Map<String, Value>>,
    pub read_only_hint: bool,
    pub destructive_hint: bool,
    pub idempotent_hint: bool,
    pub open_world_hint: bool,
}

/// Paginated `tools/list` output returned by a `ToolService`.
#[derive(Clone, Debug)]
pub struct ToolListPage {
    pub tools: Vec<ToolDescriptor>,
    pub next_cursor: Option<String>,
}

/// Verified per-request metadata forwarded from HTTP ingress to `ToolService`.
#[derive(Clone, Debug)]
pub struct ToolCallContext {
    pub protocol_version: String,
    pub rpc_request_id: Value,
    pub extensions: Arc<http::Extensions>,
}

/// Structured tool reply produced by `ToolService::call_tool`.
#[derive(Clone, Debug)]
pub struct ToolCallReply {
    pub text_json: String,
    pub structured_content: Value,
    pub is_error: bool,
}

/// Protocol-level dispatch errors emitted by `ToolService`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ToolServiceError {
    InvalidParams(String),
    ToolNotFound(String),
    Unauthorized(String),
    Forbidden(String),
    Internal(String),
}

impl Display for ToolServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidParams(msg) => write!(f, "invalid params: {msg}"),
            Self::ToolNotFound(name) => write!(f, "unknown tool: {name}"),
            Self::Unauthorized(msg) => write!(f, "unauthorized: {msg}"),
            Self::Forbidden(msg) => write!(f, "forbidden: {msg}"),
            Self::Internal(msg) => write!(f, "internal error: {msg}"),
        }
    }
}

impl std::error::Error for ToolServiceError {}

/// Pinned, sendable future type used by `ToolService`.
pub type ToolServiceFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, ToolServiceError>> + Send + 'a>>;

/// Transport-neutral tool backend consumed by `build_transport`.
pub trait ToolService: Send + Sync + 'static {
    fn server_name(&self) -> &str {
        "fullmag-mcp-observer"
    }

    fn server_version(&self) -> &str {
        env!("CARGO_PKG_VERSION")
    }

    fn list_tools<'a>(
        &'a self,
        ctx: ToolCallContext,
        cursor: Option<String>,
    ) -> ToolServiceFuture<'a, ToolListPage>;

    fn call_tool<'a>(
        &'a self,
        ctx: ToolCallContext,
        name: String,
        arguments: Map<String, Value>,
    ) -> ToolServiceFuture<'a, ToolCallReply>;
}

/// Cloneable adapter bridging `Arc<dyn ToolService>` to `rmcp::ServerHandler`.
#[derive(Clone)]
struct RmcpToolAdapter {
    profile: WireProfile,
    service: Arc<dyn ToolService>,
}

impl RmcpToolAdapter {
    fn extract_call_context(&self, context: &RequestContext<RoleServer>) -> ToolCallContext {
        let rpc_request_id = serde_json::to_value(&context.id).unwrap_or(Value::Null);
        let parts = context.extensions.get::<http::request::Parts>();
        let protocol_version = parts
            .and_then(|p| p.headers.get(HEADER_MCP_PROTOCOL_VERSION))
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                let has_legacy_session = parts
                    .and_then(|p| p.headers.get(HEADER_MCP_SESSION_ID))
                    .is_some();
                if self.profile == WireProfile::Dual2026AndLegacy2025 && has_legacy_session {
                    MCP_PROTOCOL_VERSION_2025_11_25.to_owned()
                } else {
                    MCP_PROTOCOL_VERSION_2026_07_28.to_owned()
                }
            });
        let extensions = parts
            .and_then(|p| p.extensions.get::<Arc<http::Extensions>>())
            .cloned()
            .unwrap_or_else(|| Arc::new(http::Extensions::new()));
        ToolCallContext {
            protocol_version,
            rpc_request_id,
            extensions,
        }
    }
}

impl ServerHandler for RmcpToolAdapter {
    fn get_info(&self) -> ServerConfig {
        let capabilities = ServerCapabilities::builder().enable_tools().build();
        ServerConfig::new(capabilities).with_server_info(Implementation::new(
            self.service.server_name().to_owned(),
            self.service.server_version().to_owned(),
        ))
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(self.profile.supported_versions())
    }

    fn initialize(
        &self,
        request: InitializeRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<InitializeResult, ErrorData>> + Send + '_ {
        let profile = self.profile;
        let info = self.get_info();
        async move {
            match profile {
                WireProfile::Modern2026 => Err(ErrorData::new(
                    ErrorCode::UNSUPPORTED_PROTOCOL_VERSION,
                    "initialize handshake is disabled in Modern2026 stateless profile",
                    Some(json!({
                        "requested": request.protocol_version.to_string(),
                        "supported": profile.supported_version_strings(),
                    })),
                )),
                WireProfile::Dual2026AndLegacy2025 => {
                    let requested = request.protocol_version.to_string();
                    if requested == MCP_PROTOCOL_VERSION_2025_11_25 {
                        let mut negotiated = info;
                        negotiated.protocol_version = ProtocolVersion::V_2025_11_25;
                        Ok(negotiated)
                    } else if requested == MCP_PROTOCOL_VERSION_2026_07_28 {
                        let mut negotiated = info;
                        negotiated.protocol_version = ProtocolVersion::V_2026_07_28;
                        Ok(negotiated)
                    } else {
                        Err(ErrorData::new(
                            ErrorCode::UNSUPPORTED_PROTOCOL_VERSION,
                            "Unsupported protocol version",
                            Some(json!({
                                "requested": requested,
                                "supported": profile.supported_version_strings(),
                            })),
                        ))
                    }
                }
            }
        }
    }

    fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + Send + '_ {
        let ctx = self.extract_call_context(&context);
        let ct = context.ct.clone();
        let cursor = request.and_then(|params| params.cursor);
        let service = Arc::clone(&self.service);
        async move {
            let page = tokio::select! {
                biased;
                _ = ct.cancelled() => {
                    return Err(ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        "request cancelled by client disconnect",
                        None,
                    ));
                }
                res = service.list_tools(ctx, cursor) => res.map_err(map_tool_service_error)?,
            };
            let tools: Vec<Tool> = page.tools.into_iter().map(descriptor_to_rmcp_tool).collect();
            let mut result = ListToolsResult::with_all_items(tools);
            result.next_cursor = page.next_cursor;
            Ok(result)
        }
    }

    fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<CallToolResponse, ErrorData>> + Send + '_ {
        let ctx = self.extract_call_context(&context);
        let ct = context.ct.clone();
        let service = Arc::clone(&self.service);
        let name = request.name.into_owned();
        let arguments = request.arguments.unwrap_or_default();
        async move {
            let reply = tokio::select! {
                biased;
                _ = ct.cancelled() => {
                    return Err(ErrorData::new(
                        ErrorCode::INTERNAL_ERROR,
                        "request cancelled by client disconnect",
                        None,
                    ));
                }
                res = service.call_tool(ctx, name, arguments) => res.map_err(map_tool_service_error)?,
            };
            let mut result = if reply.is_error {
                CallToolResult::error(vec![ContentBlock::text(reply.text_json)])
            } else {
                CallToolResult::success(vec![ContentBlock::text(reply.text_json)])
            };
            result.structured_content = Some(reply.structured_content);
            result.is_error = Some(reply.is_error);
            Ok(CallToolResponse::Complete(result))
        }
    }
}

fn descriptor_to_rmcp_tool(desc: ToolDescriptor) -> Tool {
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
}

fn map_tool_service_error(err: ToolServiceError) -> ErrorData {
    match err {
        ToolServiceError::InvalidParams(msg) => ErrorData::new(ErrorCode::INVALID_PARAMS, msg, None),
        ToolServiceError::ToolNotFound(name) => ErrorData::new(
            ErrorCode::INVALID_PARAMS,
            format!("unknown tool: {name}"),
            None,
        ),
        ToolServiceError::Unauthorized(msg) => {
            ErrorData::new(ErrorCode::INVALID_REQUEST, msg, None)
        }
        ToolServiceError::Forbidden(msg) => ErrorData::new(ErrorCode::INVALID_REQUEST, msg, None),
        ToolServiceError::Internal(msg) => ErrorData::new(ErrorCode::INTERNAL_ERROR, msg, None),
    }
}

#[derive(Clone)]
enum InnerStreamable {
    Modern2026(StreamableHttpService<RmcpToolAdapter, NeverSessionManager>),
    Dual(StreamableHttpService<RmcpToolAdapter, LocalSessionManager>),
}

/// Tower service isolating the pinned `rmcp` Streamable HTTP transport.
#[derive(Clone)]
pub struct McpService {
    profile: WireProfile,
    inner: InnerStreamable,
}

/// Construct an isolated Tower service for the configured MCP wire profile.
pub fn build_transport(profile: WireProfile, service: Arc<dyn ToolService>) -> McpService {
    let adapter = RmcpToolAdapter { profile, service };
    let mut config = StreamableHttpServerConfig::default();
    config.json_response = true;
    config.max_request_body_bytes = MAX_REQUEST_BODY_BYTES;
    config.sse_keep_alive = None;
    config.sse_retry = None;
    // Defense-in-depth Host allowlist: loopback plus Docker Compose internal `backend`
    // service hostname. Full Host/Origin/attestation validation also runs in the
    // outer ingress middleware and DEV gateway in P08.
    config.allowed_hosts = vec![
        "localhost".to_owned(),
        "127.0.0.1".to_owned(),
        "::1".to_owned(),
        "backend".to_owned(),
    ];
    config.allowed_origins = Vec::new();

    let inner = match profile {
        WireProfile::Modern2026 => {
            config.legacy_session_mode = false;
            config.stateless_protocol_metadata_required = true;
            let factory_adapter = adapter.clone();
            InnerStreamable::Modern2026(StreamableHttpService::new(
                move || Ok(factory_adapter.clone()),
                Arc::new(NeverSessionManager::default()),
                config,
            ))
        }
        WireProfile::Dual2026AndLegacy2025 => {
            config.legacy_session_mode = true;
            config.stateless_protocol_metadata_required = false;
            let factory_adapter = adapter.clone();
            InnerStreamable::Dual(StreamableHttpService::new(
                move || Ok(factory_adapter.clone()),
                Arc::new(LocalSessionManager::default()),
                config,
            ))
        }
    };

    McpService { profile, inner }
}

impl<RequestBody> Service<Request<RequestBody>> for McpService
where
    RequestBody: Body<Data = Bytes> + Send + 'static,
    RequestBody::Error: Display + Send + Sync + 'static,
{
    type Response = Response<McpBody>;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: Request<RequestBody>) -> Self::Future {
        let profile = self.profile;
        let inner = self.inner.clone();

        Box::pin(async move {
            let (mut parts, body) = req.into_parts();

            // 1. Pilot Streamable HTTP is POST-only; authenticated GET returns 405.
            if parts.method != Method::POST {
                return Ok(method_not_allowed_response());
            }

            // 2. Reject compressed request bodies before decoding.
            if has_unsupported_content_encoding(&parts.headers) {
                return Ok(simple_http_error(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "content encoding is not supported on the MCP endpoint",
                ));
            }

            // 3. Require application/json Content-Type.
            if !has_json_content_type(&parts.headers) {
                return Ok(simple_http_error(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    "Content-Type must be application/json",
                ));
            }

            // 4. Reject declared Content-Length > 32 KiB early.
            if let Some(len) = parsed_content_length(&parts.headers) {
                if len > MAX_REQUEST_BODY_BYTES {
                    return Ok(simple_http_error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "request body exceeds 32 KiB limit",
                    ));
                }
            }

            // 5. Enforce 32 KiB streaming body limit even for unknown-length streams.
            let raw_bytes = match read_bounded_body(body, MAX_REQUEST_BODY_BYTES).await {
                Ok(bytes) => bytes,
                Err(ReadBodyFailure::TooLarge) => {
                    return Ok(simple_http_error(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "request body exceeds 32 KiB limit",
                    ));
                }
                Err(ReadBodyFailure::StreamError(msg)) => {
                    return Ok(jsonrpc_error_response(
                        StatusCode::BAD_REQUEST,
                        Value::Null,
                        -32700,
                        format!("failed to read request body: {msg}"),
                        None,
                    ));
                }
            };

            // 6. Parse single JSON-RPC 2.0 object and validate headers BEFORE dispatch.
            let parsed: Value = match serde_json::from_slice(&raw_bytes) {
                Ok(value) => value,
                Err(_) => {
                    return Ok(jsonrpc_error_response(
                        StatusCode::BAD_REQUEST,
                        Value::Null,
                        -32700,
                        "Parse error: invalid JSON payload",
                        None,
                    ));
                }
            };

            if let Err(rejection) = prevalidate_jsonrpc_and_headers(profile, &parts.headers, &parsed)
            {
                return Ok(rejection);
            }

            // 7. Lift upstream extensions into Arc<http::Extensions> so RmcpToolAdapter
            //    can forward them into ToolCallContext without cloning http::request::Parts.
            let existing_extensions = std::mem::take(&mut parts.extensions);
            parts.extensions.insert(Arc::new(existing_extensions));

            let reconstructed = Request::from_parts(parts, Full::new(raw_bytes));

            let mut response = match inner {
                InnerStreamable::Modern2026(mut svc) => svc
                    .call(reconstructed)
                    .await
                    .expect("StreamableHttpService error is Infallible"),
                InnerStreamable::Dual(mut svc) => svc
                    .call(reconstructed)
                    .await
                    .expect("StreamableHttpService error is Infallible"),
            };

            // Always mark user/grant-dependent MCP responses as non-cacheable.
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("no-store"),
            );

            // In Modern2026 stateless mode, never emit a stateful transport session header.
            if profile == WireProfile::Modern2026 {
                response.headers_mut().remove(HEADER_MCP_SESSION_ID);
            }

            Ok(response)
        })
    }
}

enum ReadBodyFailure {
    TooLarge,
    StreamError(String),
}

async fn read_bounded_body<B>(body: B, limit: usize) -> Result<Bytes, ReadBodyFailure>
where
    B: Body<Data = Bytes> + Send + 'static,
    B::Error: Display,
{
    let mut pinned = Box::pin(body);
    let mut acc = Vec::new();
    while let Some(frame_res) =
        std::future::poll_fn(|cx| pinned.as_mut().poll_frame(cx)).await
    {
        let frame = frame_res.map_err(|err| ReadBodyFailure::StreamError(err.to_string()))?;
        if let Ok(data) = frame.into_data() {
            if acc.len().saturating_add(data.len()) > limit {
                return Err(ReadBodyFailure::TooLarge);
            }
            acc.extend_from_slice(&data);
        }
    }
    Ok(Bytes::from(acc))
}

fn has_unsupported_content_encoding(headers: &HeaderMap) -> bool {
    for value in headers.get_all(header::CONTENT_ENCODING) {
        let Ok(raw) = value.to_str() else {
            return true;
        };
        for token in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if !token.eq_ignore_ascii_case("identity") {
                return true;
            }
        }
    }
    false
}

fn has_json_content_type(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(header::CONTENT_TYPE).iter();
    let Some(first) = values.next() else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    let Ok(raw) = first.to_str() else {
        return false;
    };
    let essence = raw.split(';').next().unwrap_or("").trim();
    essence.eq_ignore_ascii_case("application/json")
}

fn parsed_content_length(headers: &HeaderMap) -> Option<usize> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<usize>().ok())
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

fn prevalidate_jsonrpc_and_headers(
    profile: WireProfile,
    headers: &HeaderMap,
    parsed: &Value,
) -> Result<(), Response<McpBody>> {
    let Some(obj) = parsed.as_object() else {
        return Err(jsonrpc_error_response(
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
            return Err(jsonrpc_error_response(
                StatusCode::BAD_REQUEST,
                Value::Null,
                -32600,
                "Invalid Request: string JSON-RPC id exceeds 128 bytes",
                None,
            ));
        }
    } else if !(rpc_id.is_null() || rpc_id.is_i64() || rpc_id.is_u64()) {
        return Err(jsonrpc_error_response(
            StatusCode::BAD_REQUEST,
            Value::Null,
            -32600,
            "Invalid Request: id must be a string, integer, or null",
            None,
        ));
    }

    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(jsonrpc_error_response(
            StatusCode::BAD_REQUEST,
            rpc_id,
            -32600,
            "Invalid Request: jsonrpc must be \"2.0\"",
            None,
        ));
    }

    let Some(body_method) = obj.get("method").and_then(Value::as_str) else {
        return Err(jsonrpc_error_response(
            StatusCode::BAD_REQUEST,
            rpc_id,
            -32600,
            "Invalid Request: missing string method",
            None,
        ));
    };

    let header_version = extract_single_header(headers, HEADER_MCP_PROTOCOL_VERSION).map_err(
        |msg| {
            jsonrpc_error_response(
                StatusCode::BAD_REQUEST,
                rpc_id.clone(),
                JSONRPC_HEADER_MISMATCH_CODE,
                msg,
                None,
            )
        },
    )?;
    let header_method = extract_single_header(headers, HEADER_MCP_METHOD).map_err(|msg| {
        jsonrpc_error_response(
            StatusCode::BAD_REQUEST,
            rpc_id.clone(),
            JSONRPC_HEADER_MISMATCH_CODE,
            msg,
            None,
        )
    })?;
    let header_name = extract_single_header(headers, HEADER_MCP_NAME).map_err(|msg| {
        jsonrpc_error_response(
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

    // Header vs _meta protocolVersion disagreement is ALWAYS a HeaderMismatch (-32020)
    // and must never silently downgrade to a legacy era.
    if let (Some(hv), Some(mv)) = (header_version, meta_version) {
        if hv != mv {
            return Err(jsonrpc_error_response(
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
                return Err(jsonrpc_error_response(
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
            validate_modern_2026_headers(
                profile,
                &rpc_id,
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
                let requested = obj
                    .get("params")
                    .and_then(Value::as_object)
                    .and_then(|p| p.get("protocolVersion"))
                    .and_then(Value::as_str);
                return match requested {
                    Some(MCP_PROTOCOL_VERSION_2025_11_25) => Ok(()),
                    Some(other) => Err(jsonrpc_error_response(
                        StatusCode::BAD_REQUEST,
                        rpc_id,
                        JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE,
                        "Unsupported protocol version for initialize",
                        Some(json!({
                            "requested": other,
                            "supported": profile.supported_version_strings(),
                        })),
                    )),
                    None => Err(jsonrpc_error_response(
                        StatusCode::BAD_REQUEST,
                        rpc_id,
                        -32602,
                        "Invalid params: initialize requires protocolVersion",
                        None,
                    )),
                };
            }

            let effective_version = header_version.or(meta_version);
            match effective_version {
                Some(MCP_PROTOCOL_VERSION_2025_11_25) => {
                    // Legacy 2025-11-25 requests do not carry 2026 routing headers.
                    Ok(())
                }
                Some(MCP_PROTOCOL_VERSION_2026_07_28) => validate_modern_2026_headers(
                    profile,
                    &rpc_id,
                    body_method,
                    obj,
                    header_version,
                    meta_version,
                    header_method,
                    header_name,
                ),
                Some(other) => Err(jsonrpc_error_response(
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
                    if headers.get(HEADER_MCP_SESSION_ID).is_some() {
                        Ok(())
                    } else {
                        Err(jsonrpc_error_response(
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

#[allow(clippy::too_many_arguments)]
fn validate_modern_2026_headers(
    profile: WireProfile,
    rpc_id: &Value,
    body_method: &str,
    obj: &Map<String, Value>,
    header_version: Option<&str>,
    meta_version: Option<&str>,
    header_method: Option<&str>,
    header_name: Option<&str>,
) -> Result<(), Response<McpBody>> {
    let effective_version = header_version.or(meta_version);
    match effective_version {
        None => {
            return Err(jsonrpc_error_response(
                StatusCode::BAD_REQUEST,
                rpc_id.clone(),
                JSONRPC_HEADER_MISMATCH_CODE,
                "HeaderMismatch: missing MCP-Protocol-Version header",
                None,
            ));
        }
        Some(ver) if ver != MCP_PROTOCOL_VERSION_2026_07_28 => {
            return Err(jsonrpc_error_response(
                StatusCode::BAD_REQUEST,
                rpc_id.clone(),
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
        return Err(jsonrpc_error_response(
            StatusCode::BAD_REQUEST,
            rpc_id.clone(),
            JSONRPC_HEADER_MISMATCH_CODE,
            "HeaderMismatch: MCP-Protocol-Version header is required in 2026-07-28",
            None,
        ));
    }

    if header_method != Some(body_method) {
        return Err(jsonrpc_error_response(
            StatusCode::BAD_REQUEST,
            rpc_id.clone(),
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

    match (body_method, expected_name, header_name) {
        ("tools/call" | "prompts/get" | "resources/read", Some(expected), Some(actual))
            if expected == actual => {}
        ("tools/call" | "prompts/get" | "resources/read", expected, actual) => {
            return Err(jsonrpc_error_response(
                StatusCode::BAD_REQUEST,
                rpc_id.clone(),
                JSONRPC_HEADER_MISMATCH_CODE,
                "HeaderMismatch: Mcp-Name header must match target name",
                Some(json!({
                    "header": actual,
                    "body": expected,
                })),
            ));
        }
        (_, None, Some(unexpected)) => {
            return Err(jsonrpc_error_response(
                StatusCode::BAD_REQUEST,
                rpc_id.clone(),
                JSONRPC_HEADER_MISMATCH_CODE,
                "HeaderMismatch: unexpected Mcp-Name header for unnamed method",
                Some(json!({ "header": unexpected })),
            ));
        }
        _ => {}
    }

    Ok(())
}

fn method_not_allowed_response() -> Response<McpBody> {
    let body = Full::new(Bytes::from_static(
        br#"{"error":"method_not_allowed","allowed":["POST"]}"#,
    ))
    .map_err(|never| match never {})
    .boxed();
    Response::builder()
        .status(StatusCode::METHOD_NOT_ALLOWED)
        .header(header::ALLOW, "POST")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(body)
        .expect("405 response must build")
}

fn simple_http_error(status: StatusCode, message: &str) -> Response<McpBody> {
    let payload = serde_json::to_vec(&json!({ "error": message }))
        .unwrap_or_else(|_| br#"{"error":"request_rejected"}"#.to_vec());
    let body = Full::new(Bytes::from(payload))
        .map_err(|never| match never {})
        .boxed();
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(body)
        .expect("error response must build")
}

fn jsonrpc_error_response(
    status: StatusCode,
    id: Value,
    code: i32,
    message: impl Into<String>,
    data: Option<Value>,
) -> Response<McpBody> {
    let mut err_obj = Map::new();
    err_obj.insert("code".into(), json!(code));
    err_obj.insert("message".into(), json!(message.into()));
    if let Some(d) = data {
        err_obj.insert("data".into(), d);
    }
    let envelope = json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": Value::Object(err_obj),
    });
    let payload = serde_json::to_vec(&envelope).expect("JSON-RPC error serializes");
    let body = Full::new(Bytes::from(payload))
        .map_err(|never| match never {})
        .boxed();
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(body)
        .expect("JSON-RPC error response must build")
}
