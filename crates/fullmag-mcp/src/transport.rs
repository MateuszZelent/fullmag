//! Isolated Streamable HTTP MCP transport behind a Tower service boundary.
//!
//! Wraps the pinned official `rmcp` SDK (`=3.17.1`) in a thin `tower_service::Service`
//! adapter (`McpService`) compatible with Axum 0.7 (`http 1.x`, `http-body 1.x`,
//! `tower-service 0.3`) without duplicating the application HTTP stack or migrating Axum.
//!
//! Enforces:
//! - 32 KiB streaming request body limit (no compression) before parsing;
//! - Pre-dispatch protocol/header validation via [`crate::protocol`];
//! - HTTP `401 Unauthorized` / `403 Forbidden` mapping for `ToolServiceError::{Unauthorized,Forbidden}`;
//! - Hard 64 KiB (`65 536 B`) UTF-8 output limit on the ACTUAL HTTP response body
//!   emitted by `rmcp 3.17.1` before releasing the first byte to the client (B05).

use crate::limits::{
    MAX_CONCURRENT_RPCS_PER_GRANT, MAX_CONCURRENT_RPCS_PER_PROCESS, MAX_REQUEST_TIMEOUT_SECS,
};
use crate::pagination::build_rmcp_list_tools_result;
use crate::protocol::{
    validate_request, ProtocolRejection, ValidatedRequest, HEADER_MCP_NAME,
    HEADER_MCP_PROTOCOL_VERSION, HEADER_MCP_SESSION_ID,
};
use crate::wire::{
    build_rmcp_call_tool_response, encode_error, serialize_rmcp_call_tool_jsonrpc, RequestId,
};
use bytes::Bytes;
use fullmag_application::agent_control::{GrantId, ReadContext, ReadError};
use http::{header, HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode};
use http_body::Body;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, ErrorCode, ErrorData, Implementation,
    InitializeRequestParams, InitializeResult, ListToolsResult, PaginatedRequestParams,
    ProtocolVersion, ServerCapabilities, ServerConfig,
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
use std::collections::HashMap;
use std::convert::Infallible;
use std::fmt::Display;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tower_service::Service;

/// Maximum accepted decoded request body size on the MCP route (32 KiB).
pub const MAX_REQUEST_BODY_BYTES: usize = 32 * 1024;

/// Maximum serialized UTF-8 wire response body size (64 KiB).
pub const MAX_RESPONSE_WIRE_BYTES: usize = 64 * 1024;

/// Maximum UTF-8 byte length of a string JSON-RPC request ID.
pub const MAX_RPC_ID_BYTES: usize = 128;

/// Primary stateless MCP specification revision.
pub const MCP_PROTOCOL_VERSION_2026_07_28: &str = "2026-07-28";

/// Opt-in compatibility MCP specification revision (`2025-11-25`).
pub const MCP_PROTOCOL_VERSION_2025_11_25: &str = "2025-11-25";

/// Opt-in compatibility MCP specification revision (`2025-06-18`, used by `codex-cli 0.180.0`).
pub const MCP_PROTOCOL_VERSION_2025_06_18: &str = "2025-06-18";

/// JSON-RPC protocol error code for HTTP header vs JSON-RPC body mismatch.
pub const JSONRPC_HEADER_MISMATCH_CODE: i32 = -32020;

/// JSON-RPC protocol error code for unsupported MCP protocol versions.
pub const JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE: i32 = -32022;

/// Concrete boxed HTTP response body emitted by `McpService`.
pub type McpBody = BoxBody<Bytes, Infallible>;

/// Synchronous, fail-closed grant-liveness re-check invoked by [`McpService`]
/// both before dispatch and again AFTER `rmcp` response serialization
/// (immediately before emitting the first HTTP byte across `tools/call`,
/// `tools/list`, `server/discover`, and `initialize`). Returning `false`
/// discards all serialized bytes and returns HTTP `401 Unauthorized` with zero
/// domain payload.
pub type GrantLivenessCheck = Arc<dyn Fn(&GrantId) -> bool + Send + Sync>;

/// Runtime enforcement configuration for [`McpService`] (per-grant and
/// per-process concurrency caps, end-to-end request + serialization timeout,
/// and optional post-serialization grant liveness re-check).
#[derive(Clone)]
pub struct McpTransportConfig {
    pub max_concurrent_per_grant: usize,
    pub max_concurrent_per_process: usize,
    pub request_timeout: Duration,
    pub grant_liveness: Option<GrantLivenessCheck>,
}

impl std::fmt::Debug for McpTransportConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpTransportConfig")
            .field("max_concurrent_per_grant", &self.max_concurrent_per_grant)
            .field("max_concurrent_per_process", &self.max_concurrent_per_process)
            .field("request_timeout", &self.request_timeout)
            .field("has_grant_liveness", &self.grant_liveness.is_some())
            .finish()
    }
}

impl Default for McpTransportConfig {
    fn default() -> Self {
        Self {
            max_concurrent_per_grant: MAX_CONCURRENT_RPCS_PER_GRANT,
            max_concurrent_per_process: MAX_CONCURRENT_RPCS_PER_PROCESS,
            request_timeout: Duration::from_secs(MAX_REQUEST_TIMEOUT_SECS),
            grant_liveness: None,
        }
    }
}

/// Wire compatibility profile exposed by `McpService`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WireProfile {
    /// Stateless MCP `2026-07-28` only. Rejects `2025-11-25`, `2025-06-18`, and `initialize`.
    Modern2026,
    /// Explicit dual-era compatibility: `2026-07-28` plus opt-in `2025-11-25` and
    /// `2025-06-18` `initialize` / `notifications/initialized` support.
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
                ProtocolVersion::V_2025_06_18,
            ],
        }
    }

    pub(crate) fn supported_version_strings(self) -> Vec<&'static str> {
        match self {
            Self::Modern2026 => vec![MCP_PROTOCOL_VERSION_2026_07_28],
            Self::Dual2026AndLegacy2025 => vec![
                MCP_PROTOCOL_VERSION_2026_07_28,
                MCP_PROTOCOL_VERSION_2025_11_25,
                MCP_PROTOCOL_VERSION_2025_06_18,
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

/// Per-request sideband slot allowing `RmcpToolAdapter` to surface HTTP
/// `401 Unauthorized` and `403 Forbidden` rejections cleanly across `rmcp`'s
/// `ServerHandler` boundary without leaking data or JSON-RPC 200 status codes.
#[derive(Clone, Debug)]
enum HttpRejection {
    Unauthorized,
    Forbidden,
}

#[derive(Clone, Default)]
struct HttpRejectionSlot(Arc<Mutex<Option<HttpRejection>>>);

impl HttpRejectionSlot {
    fn record(&self, rejection: HttpRejection) {
        let mut guard = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some(rejection);
    }

    fn take(&self) -> Option<HttpRejection> {
        let mut guard = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.take()
    }
}

/// Cloneable adapter bridging `Arc<dyn ToolService>` to `rmcp::ServerHandler`.
#[derive(Clone)]
struct RmcpToolAdapter {
    profile: WireProfile,
    service: Arc<dyn ToolService>,
}

impl RmcpToolAdapter {
    fn extract_call_context(
        &self,
        context: &RequestContext<RoleServer>,
    ) -> (ToolCallContext, Option<HttpRejectionSlot>) {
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
        let rejection_slot = parts
            .and_then(|p| p.extensions.get::<HttpRejectionSlot>())
            .cloned();
        (
            ToolCallContext {
                protocol_version,
                rpc_request_id,
                extensions,
            },
            rejection_slot,
        )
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
                    } else if requested == MCP_PROTOCOL_VERSION_2025_06_18 {
                        let mut negotiated = info;
                        negotiated.protocol_version = ProtocolVersion::V_2025_06_18;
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
        let (ctx, rejection_slot) = self.extract_call_context(&context);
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
                res = service.list_tools(ctx, cursor) => {
                    res.map_err(|err| map_tool_service_error(err, rejection_slot.as_ref()))?
                }
            };
            Ok(build_rmcp_list_tools_result(page.tools, page.next_cursor))
        }
    }

    fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<CallToolResponse, ErrorData>> + Send + '_ {
        let (ctx, rejection_slot) = self.extract_call_context(&context);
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
                res = service.call_tool(ctx, name, arguments) => {
                    res.map_err(|err| map_tool_service_error(err, rejection_slot.as_ref()))?
                }
            };
            Ok(build_rmcp_call_tool_response(
                reply.text_json,
                reply.structured_content,
                reply.is_error,
            ))
        }
    }
}

fn map_tool_service_error(
    err: ToolServiceError,
    rejection_slot: Option<&HttpRejectionSlot>,
) -> ErrorData {
    match err {
        ToolServiceError::InvalidParams(msg) => ErrorData::new(ErrorCode::INVALID_PARAMS, msg, None),
        ToolServiceError::ToolNotFound(name) => ErrorData::new(
            ErrorCode::INVALID_PARAMS,
            format!("unknown tool: {name}"),
            None,
        ),
        ToolServiceError::Unauthorized(msg) => {
            if let Some(slot) = rejection_slot {
                slot.record(HttpRejection::Unauthorized);
            }
            ErrorData::new(ErrorCode::INVALID_REQUEST, msg, None)
        }
        ToolServiceError::Forbidden(msg) => {
            if let Some(slot) = rejection_slot {
                slot.record(HttpRejection::Forbidden);
            }
            ErrorData::new(ErrorCode::INVALID_REQUEST, msg, None)
        }
        ToolServiceError::Internal(msg) => ErrorData::new(ErrorCode::INTERNAL_ERROR, msg, None),
    }
}

#[derive(Default)]
struct ConcurrencyState {
    in_flight_total: usize,
    in_flight_per_grant: HashMap<GrantId, usize>,
}

struct ConcurrencyLimiter {
    max_per_grant: usize,
    max_per_process: usize,
    state: Mutex<ConcurrencyState>,
}

impl ConcurrencyLimiter {
    fn new(max_per_grant: usize, max_per_process: usize) -> Self {
        Self {
            max_per_grant: max_per_grant.max(1),
            max_per_process: max_per_process.max(1),
            state: Mutex::new(ConcurrencyState::default()),
        }
    }

    fn try_acquire(self: &Arc<Self>, grant_id: Option<GrantId>) -> Result<ConcurrencyPermit, ()> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.in_flight_total >= self.max_per_process {
            return Err(());
        }
        if let Some(ref gid) = grant_id {
            let current = guard.in_flight_per_grant.get(gid).copied().unwrap_or(0);
            if current >= self.max_per_grant {
                return Err(());
            }
            guard.in_flight_per_grant.insert(gid.clone(), current + 1);
        }
        guard.in_flight_total += 1;
        Ok(ConcurrencyPermit {
            limiter: Arc::clone(self),
            grant_id,
        })
    }
}

struct ConcurrencyPermit {
    limiter: Arc<ConcurrencyLimiter>,
    grant_id: Option<GrantId>,
}

impl Drop for ConcurrencyPermit {
    fn drop(&mut self) {
        let mut guard = self
            .limiter
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.in_flight_total = guard.in_flight_total.saturating_sub(1);
        if let Some(ref gid) = self.grant_id {
            if let Some(count) = guard.in_flight_per_grant.get_mut(gid) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    guard.in_flight_per_grant.remove(gid);
                }
            }
        }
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
    limiter: Arc<ConcurrencyLimiter>,
    request_timeout: Duration,
    grant_liveness: Option<GrantLivenessCheck>,
}

impl McpService {
    /// Attach a synchronous grant-liveness re-check invoked before dispatch and
    /// immediately before releasing ANY serialized HTTP response.
    pub fn with_grant_liveness_check(mut self, check: GrantLivenessCheck) -> Self {
        self.grant_liveness = Some(check);
        self
    }

    /// Override the end-to-end observer request + serialization timeout (default `2 s`).
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    /// Override per-grant and per-process concurrency caps (defaults: `2` and `8`).
    pub fn with_concurrency_limits(
        mut self,
        max_per_grant: usize,
        max_per_process: usize,
    ) -> Self {
        self.limiter = Arc::new(ConcurrencyLimiter::new(max_per_grant, max_per_process));
        self
    }
}

/// Construct an isolated Tower service for the configured MCP wire profile using
/// default pilot limits (`2/grant`, `8/process`, `2 s` timeout).
pub fn build_transport(profile: WireProfile, service: Arc<dyn ToolService>) -> McpService {
    build_transport_with_config(profile, service, McpTransportConfig::default())
}

/// Construct an isolated Tower service with explicit runtime enforcement options.
pub fn build_transport_with_config(
    profile: WireProfile,
    service: Arc<dyn ToolService>,
    transport_config: McpTransportConfig,
) -> McpService {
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

    McpService {
        profile,
        inner,
        limiter: Arc::new(ConcurrencyLimiter::new(
            transport_config.max_concurrent_per_grant,
            transport_config.max_concurrent_per_process,
        )),
        request_timeout: transport_config.request_timeout,
        grant_liveness: transport_config.grant_liveness,
    }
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
        let limiter = Arc::clone(&self.limiter);
        let request_timeout = self.request_timeout;
        let grant_liveness = self.grant_liveness.clone();

        Box::pin(async move {
            let (mut parts, body) = req.into_parts();

            // 0. Pre-dispatch grant liveness check when configured: fail closed
            //    with HTTP 401 before touching permits or parsing the body.
            let grant_id = parts
                .extensions
                .get::<ReadContext>()
                .map(|ctx| ctx.grant_id.clone());
            let request_id_for_timeout = parts
                .extensions
                .get::<ReadContext>()
                .map(|ctx| ctx.request_id.clone());
            if let Some(ref check) = grant_liveness {
                let Some(ref gid) = grant_id else {
                    return Ok(unauthorized_http_response());
                };
                if !check(gid) {
                    return Ok(unauthorized_http_response());
                }
            }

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

            // 5. Acquire per-grant (2) and per-process (8) concurrency permits held
            //    across the ENTIRE request lifetime (cleanly released on return,
            //    timeout, or future drop/cancel).
            let _permit = match limiter.try_acquire(grant_id.clone()) {
                Ok(permit) => permit,
                Err(()) => return Ok(too_many_requests_response()),
            };

            let validated_slot: Arc<Mutex<Option<(String, Value)>>> = Arc::new(Mutex::new(None));
            let validated_slot_inner = Arc::clone(&validated_slot);

            // 6. Execute bounded body read, protocol validation, rmcp dispatch, and
            //    bounded 64 KiB response serialization under the 2s observer timeout.
            let work = async move {
                let raw_bytes = match read_bounded_body(body, MAX_REQUEST_BODY_BYTES).await {
                    Ok(bytes) => bytes,
                    Err(ReadBodyFailure::TooLarge) => {
                        return simple_http_error(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            "request body exceeds 32 KiB limit",
                        );
                    }
                    Err(ReadBodyFailure::StreamError(msg)) => {
                        return jsonrpc_error_response(
                            StatusCode::BAD_REQUEST,
                            Value::Null,
                            -32700,
                            format!("failed to read request body: {msg}"),
                            None,
                        );
                    }
                };

                let parsed: Value = match serde_json::from_slice(&raw_bytes) {
                    Ok(value) => value,
                    Err(_) => {
                        return jsonrpc_error_response(
                            StatusCode::BAD_REQUEST,
                            Value::Null,
                            -32700,
                            "Parse error: invalid JSON payload",
                            None,
                        );
                    }
                };

                let validated = match validate_request(profile, &parts.headers, &parsed) {
                    Ok(valid) => valid,
                    Err(rejection) => return protocol_rejection_response(rejection),
                };

                {
                    let mut slot = validated_slot_inner
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    *slot = Some((validated.method.clone(), validated.rpc_id.clone()));
                }

                // If Mcp-Name matched via strict percent-decoding of a plain ASCII name,
                // forward the validated canonical ASCII value so rmcp's internal header
                // check agrees cleanly with our pre-dispatch validator.
                if let Some(ref canonical_name) = validated.normalized_ascii_mcp_name {
                    if let Ok(header_val) = HeaderValue::from_str(canonical_name) {
                        parts
                            .headers
                            .insert(HeaderName::from_static(HEADER_MCP_NAME), header_val);
                    }
                }

                // Lift upstream extensions into Arc<http::Extensions> + attach per-request
                // HTTP rejection slot so ToolServiceError::{Unauthorized,Forbidden} surface
                // as HTTP 401/403 with zero data.
                let upstream_extensions = Arc::new(std::mem::take(&mut parts.extensions));
                let rejection_slot = HttpRejectionSlot::default();
                parts.extensions.insert(Arc::clone(&upstream_extensions));
                parts.extensions.insert(rejection_slot.clone());

                let reconstructed = Request::from_parts(parts, Full::new(raw_bytes));

                let response = match inner {
                    InnerStreamable::Modern2026(mut svc) => svc
                        .call(reconstructed)
                        .await
                        .expect("StreamableHttpService error is Infallible"),
                    InnerStreamable::Dual(mut svc) => svc
                        .call(reconstructed)
                        .await
                        .expect("StreamableHttpService error is Infallible"),
                };

                // Surface explicit HTTP 401/403 rejections from ToolService fail-closed
                // with zero body data (never downgrading to a 200 JSON-RPC error).
                if let Some(http_rej) = rejection_slot.take() {
                    return match http_rej {
                        HttpRejection::Unauthorized => unauthorized_http_response(),
                        HttpRejection::Forbidden => forbidden_http_response(),
                    };
                }

                // Hard 64 KiB (65 536 B) UTF-8 wire-budget enforcement on the ACTUAL
                // serialized HTTP response body emitted by rmcp BEFORE sending the first byte.
                let (mut resp_parts, resp_body) = response.into_parts();
                resp_parts.headers.insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("no-store"),
                );
                if profile == WireProfile::Modern2026 {
                    resp_parts.headers.remove(HEADER_MCP_SESSION_ID);
                }

                match read_bounded_body(resp_body, MAX_RESPONSE_WIRE_BYTES).await {
                    Ok(wire_bytes) => {
                        resp_parts.headers.remove(header::TRANSFER_ENCODING);
                        if let Ok(len_header) = HeaderValue::from_str(&wire_bytes.len().to_string()) {
                            resp_parts.headers.insert(header::CONTENT_LENGTH, len_header);
                        }
                        let boxed = Full::new(wire_bytes).map_err(|never| match never {}).boxed();
                        Response::from_parts(resp_parts, boxed)
                    }
                    Err(ReadBodyFailure::TooLarge) => {
                        response_wire_overflow_response(&validated, &upstream_extensions)
                    }
                    Err(ReadBodyFailure::StreamError(msg)) => jsonrpc_error_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        validated.rpc_id,
                        -32603,
                        format!("failed to serialize MCP response: {msg}"),
                        None,
                    ),
                }
            };

            let response = match tokio::time::timeout(request_timeout, work).await {
                Ok(resp) => resp,
                Err(_elapsed) => {
                    let meta = validated_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .take();
                    timeout_response(meta, request_id_for_timeout.as_deref())
                }
            };

            // 7. Final post-serialization grant-liveness re-check right before
            //    releasing ANY HTTP response (covers tools/call, tools/list,
            //    server/discover, initialize, overflow, and timeout).
            if let (Some(ref check), Some(ref gid)) = (&grant_liveness, &grant_id) {
                if !check(gid) {
                    return Ok(unauthorized_http_response());
                }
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

fn protocol_rejection_response(rejection: ProtocolRejection) -> Response<McpBody> {
    jsonrpc_error_response(
        rejection.status,
        rejection.id,
        rejection.code,
        rejection.message,
        rejection.data,
    )
}

fn response_wire_overflow_response(
    validated: &ValidatedRequest,
    upstream_extensions: &http::Extensions,
) -> Response<McpBody> {
    // For observer tools/call, emit the schema-valid closed `result_too_large`
    // error envelope (`isError: true`) inside an actual `rmcp` CallToolResponse.
    if validated.method == "tools/call" {
        if let Some(read_ctx) = upstream_extensions.get::<ReadContext>() {
            if let Ok(rpc_id) = RequestId::from_json_value(&validated.rpc_id) {
                if let Ok(err_wire) =
                    encode_error(rpc_id.clone(), &read_ctx.request_id, &ReadError::ResultTooLarge)
                {
                    if let Ok(payload) = serialize_rmcp_call_tool_jsonrpc(
                        &rpc_id,
                        err_wire.text_json,
                        err_wire.structured_content,
                        true,
                    ) {
                        if payload.len() <= MAX_RESPONSE_WIRE_BYTES {
                            let len = payload.len();
                            let body = Full::new(Bytes::from(payload))
                                .map_err(|never| match never {})
                                .boxed();
                            return Response::builder()
                                .status(StatusCode::OK)
                                .header(header::CONTENT_TYPE, "application/json")
                                .header(header::CACHE_CONTROL, "no-store")
                                .header(header::CONTENT_LENGTH, len.to_string())
                                .body(body)
                                .expect("bounded overflow response must build");
                        }
                    }
                }
            }
        }
    }

    // For tools/list, server/discover, or generic ToolService overflows, emit a
    // valid, bounded JSON-RPC error response (never truncated JSON).
    jsonrpc_error_response(
        StatusCode::OK,
        validated.rpc_id.clone(),
        -32603,
        "result_too_large: serialized response exceeds 65536 byte UTF-8 limit",
        Some(json!({
            "code": "result_too_large",
            "max_bytes": MAX_RESPONSE_WIRE_BYTES,
        })),
    )
}

fn too_many_requests_response() -> Response<McpBody> {
    let payload = Bytes::from_static(br#"{"error":"too_many_requests","retry_after_seconds":1}"#);
    let len = payload.len();
    let body = Full::new(payload).map_err(|never| match never {}).boxed();
    Response::builder()
        .status(StatusCode::TOO_MANY_REQUESTS)
        .header(header::RETRY_AFTER, "1")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_LENGTH, len.to_string())
        .body(body)
        .expect("429 response must build")
}

fn timeout_response(
    validated_meta: Option<(String, Value)>,
    request_id: Option<&str>,
) -> Response<McpBody> {
    if let Some((method, rpc_id)) = validated_meta {
        if method == "tools/call" {
            if let Some(req_id) = request_id {
                if let Ok(parsed_id) = RequestId::from_json_value(&rpc_id) {
                    let err = ReadError::ObservationBusy {
                        retry_after_ms: Some(1_000),
                    };
                    if let Ok(err_wire) = encode_error(parsed_id.clone(), req_id, &err) {
                        if let Ok(payload) = serialize_rmcp_call_tool_jsonrpc(
                            &parsed_id,
                            err_wire.text_json,
                            err_wire.structured_content,
                            true,
                        ) {
                            if payload.len() <= MAX_RESPONSE_WIRE_BYTES {
                                let len = payload.len();
                                let body = Full::new(Bytes::from(payload))
                                    .map_err(|never| match never {})
                                    .boxed();
                                return Response::builder()
                                    .status(StatusCode::OK)
                                    .header(header::CONTENT_TYPE, "application/json")
                                    .header(header::CACHE_CONTROL, "no-store")
                                    .header(header::CONTENT_LENGTH, len.to_string())
                                    .body(body)
                                    .expect("bounded timeout response must build");
                            }
                        }
                    }
                }
            }
        }
        let mut resp = jsonrpc_error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            rpc_id,
            -32603,
            "observation_busy: observer request exceeded timeout",
            Some(json!({
                "code": "observation_busy",
                "retry_after_ms": 1_000,
            })),
        );
        resp.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
        return resp;
    }

    simple_http_error(
        StatusCode::REQUEST_TIMEOUT,
        "observer request body exceeded timeout",
    )
}

fn unauthorized_http_response() -> Response<McpBody> {
    let payload = Bytes::from_static(br#"{"error":"unauthorized"}"#);
    let len = payload.len();
    let body = Full::new(payload).map_err(|never| match never {}).boxed();
    Response::builder()
        .status(StatusCode::UNAUTHORIZED)
        .header(
            header::WWW_AUTHENTICATE,
            "Bearer realm=\"fullmag-mcp-observer\"",
        )
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_LENGTH, len.to_string())
        .body(body)
        .expect("401 response must build")
}

fn forbidden_http_response() -> Response<McpBody> {
    let payload = Bytes::from_static(br#"{"error":"forbidden"}"#);
    let len = payload.len();
    let body = Full::new(payload).map_err(|never| match never {}).boxed();
    Response::builder()
        .status(StatusCode::FORBIDDEN)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_LENGTH, len.to_string())
        .body(body)
        .expect("403 response must build")
}

fn method_not_allowed_response() -> Response<McpBody> {
    let payload = Bytes::from_static(br#"{"error":"method_not_allowed","allowed":["POST"]}"#);
    let len = payload.len();
    let body = Full::new(payload).map_err(|never| match never {}).boxed();
    Response::builder()
        .status(StatusCode::METHOD_NOT_ALLOWED)
        .header(header::ALLOW, "POST")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_LENGTH, len.to_string())
        .body(body)
        .expect("405 response must build")
}

fn simple_http_error(status: StatusCode, message: &str) -> Response<McpBody> {
    let payload = serde_json::to_vec(&json!({ "error": message }))
        .unwrap_or_else(|_| br#"{"error":"request_rejected"}"#.to_vec());
    let len = payload.len();
    let body = Full::new(Bytes::from(payload))
        .map_err(|never| match never {})
        .boxed();
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_LENGTH, len.to_string())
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
    debug_assert!(payload.len() <= MAX_RESPONSE_WIRE_BYTES);
    let len = payload.len();
    let body = Full::new(Bytes::from(payload))
        .map_err(|never| match never {})
        .boxed();
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_LENGTH, len.to_string())
        .body(body)
        .expect("JSON-RPC error response must build")
}
