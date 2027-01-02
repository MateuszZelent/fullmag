//! HTTP ingress, exact `/v2/mcp` route mounting, dedicated auth policy, and
//! outer Host/Origin/attestation guard for Fullmag MCP Observer v1 (P08).
//!
//! Security boundary:
//! - Mounted outside `router_v2::build_v2_router()` and `openapi_v2::ApiDoc`
//!   (zero diff to the generated browser Control Room client).
//! - Outer guard runs OUTSIDE `CorsLayer` on BOTH normal and cold-diagnostic
//!   router branches, enforcing fail-closed `Host`, `x-forwarded-host`,
//!   `Origin`, WebSocket rejection, `OPTIONS` rejection, constant-time
//!   `x-fullmag-dev-gateway-attestation`, and `off`-mode JSON `404` before
//!   `Local` CORS `AllowOrigin::Any` or static HTML fallback can ever fire.
//! - Dedicated `/v2/mcp` Bearer policy runs in `bearer_auth_middleware` BEFORE
//!   request forwarding, strictly isolating REST tokens from MCP grants.
//! - All 8 tools execute through `McpService` -> `ObserverToolService` ->
//!   `ApiObserver` against ONE shared `AppState`, `GrantStore`, `AuditRing`,
//!   `ModelCursorStore`, and `ListCursorStore`, with revocation callbacks
//!   immediately purging all cursors and post-serialization grant liveness
//!   checks returning HTTP `401` with zero domain data.

use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Instant;

use axum::{
    body::{to_bytes, Body},
    extract::{Request, State},
    http::{
        header::{
            self, ALLOW, CACHE_CONTROL, CONNECTION, HOST, ORIGIN, RETRY_AFTER, SEC_WEBSOCKET_KEY,
            SEC_WEBSOCKET_PROTOCOL, SEC_WEBSOCKET_VERSION, UPGRADE, WWW_AUTHENTICATE,
        },
        HeaderMap, HeaderName, HeaderValue, Method, StatusCode,
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
use fullmag_application::agent_control::ReadContext;
use fullmag_mcp::{
    build_transport_with_config, GrantLivenessCheck, ListCursorStore, McpService,
    McpTransportConfig, ObserverToolService, WireProfile, MAX_RESPONSE_WIRE_BYTES,
};
use tower::{Service, ServiceExt};

use crate::agent_control::audit::AuditRing;
use crate::agent_control::auth::{AuthError, GrantStore, DEFAULT_POLICY_REVISION};
use crate::agent_control::model::ModelCursorStore;
use crate::agent_control::observer::ApiObserver;
use crate::error::ApiError;
use crate::router_v2::middleware::{request_id, version};
use crate::types::AppState;

/// Exact HTTP path of the MCP Observer v1 Streamable HTTP endpoint.
pub(crate) const MCP_EXACT_PATH: &str = "/v2/mcp";

const FORWARDED_HOST_HEADER: &str = "x-forwarded-host";
const CONTENT_TYPE_OPTIONS_HEADER: &str = "x-content-type-options";
const MCP_WWW_AUTHENTICATE: &str = "Bearer realm=\"fullmag-mcp-observer\"";

/// Dedicated MCP authentication handle wired into `BearerAuthState`.
#[derive(Clone, Debug)]
pub struct McpAuthState {
    pub(crate) grants: Arc<GrantStore>,
    pub(crate) audit: Arc<AuditRing>,
}

/// Shared process-local MCP Observer v1 ingress runtime.
pub(crate) struct McpIngressRuntime {
    #[allow(dead_code)]
    pub(crate) state: Arc<AppState>,
    pub(crate) grants: Arc<GrantStore>,
    pub(crate) audit: Arc<AuditRing>,
    #[allow(dead_code)]
    pub(crate) model_cursors: Arc<ModelCursorStore>,
    #[allow(dead_code)]
    pub(crate) list_cursors: Arc<ListCursorStore>,
    mcp_service: McpService,
    #[cfg(test)]
    pub(crate) observer: Arc<ApiObserver>,
    pub(crate) public_port: u16,
    pub(crate) runtime_diagnostic_only: bool,
}

impl McpIngressRuntime {
    #[allow(dead_code)]
    pub(crate) fn new(
        state: Arc<AppState>,
        grants: Arc<GrantStore>,
        audit: Arc<AuditRing>,
        public_port: u16,
        runtime_diagnostic_only: bool,
    ) -> Arc<Self> {
        Self::new_with_wire_profile(
            state,
            grants,
            audit,
            public_port,
            runtime_diagnostic_only,
            WireProfile::Modern2026,
        )
    }

    pub(crate) fn new_with_wire_profile(
        state: Arc<AppState>,
        grants: Arc<GrantStore>,
        audit: Arc<AuditRing>,
        public_port: u16,
        runtime_diagnostic_only: bool,
        wire_profile: WireProfile,
    ) -> Arc<Self> {
        let model_cursors = Arc::new(ModelCursorStore::new());
        model_cursors.attach_to_grant_store(&grants);

        let observer = Arc::new(ApiObserver::new(
            Arc::clone(&state),
            Arc::clone(&grants),
            Arc::clone(&model_cursors),
        ));
        let tool_service = Arc::new(ObserverToolService::new(observer.clone()));
        let list_cursors = tool_service.cursor_store();

        // Register immediate tools/list cursor purge alongside model cursor purge
        // on the single shared GrantStore.
        let weak_list_cursors = Arc::downgrade(&list_cursors);
        grants.register_revocation_callback(Arc::new(move |grant_id| {
            if let Some(cursors) = weak_list_cursors.upgrade() {
                cursors.purge_grant(grant_id);
            }
        }));

        // Wire synchronous grant-liveness re-check into McpService so both
        // pre-dispatch AND post-serialization checks fail closed with HTTP 401
        // and zero payload across tools/call, tools/list, and server/discover.
        let grants_for_liveness = Arc::clone(&grants);
        let liveness: GrantLivenessCheck = Arc::new(move |grant_id| {
            grants_for_liveness
                .check_active(grant_id, Instant::now())
                .is_ok()
        });
        let transport_config = McpTransportConfig {
            grant_liveness: Some(liveness),
            ..McpTransportConfig::default()
        };
        let mcp_service = build_transport_with_config(wire_profile, tool_service, transport_config);

        Arc::new(Self {
            state,
            grants,
            audit,
            model_cursors,
            list_cursors,
            mcp_service,
            #[cfg(test)]
            observer,
            public_port,
            runtime_diagnostic_only,
        })
    }
}

/// Active MCP ingress mode attached to the full Axum router.
#[derive(Clone)]
pub(crate) enum McpIngress {
    Off,
    ObserverV1(Arc<McpIngressRuntime>),
}

impl McpIngress {
    pub(crate) fn auth_state(&self) -> Option<McpAuthState> {
        match self {
            Self::Off => None,
            Self::ObserverV1(runtime) => Some(McpAuthState {
                grants: Arc::clone(&runtime.grants),
                audit: Arc::clone(&runtime.audit),
            }),
        }
    }
}

fn attach_mcp_security_headers(response: &mut Response, request_id_value: &str) {
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        HeaderName::from_static(CONTENT_TYPE_OPTIONS_HEADER),
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(val) = HeaderValue::from_str(request_id_value) {
        headers.insert("x-request-id", val);
    }
    version::add_contract_headers(response);
}

fn strip_cors_headers(response: &mut Response) {
    let headers = response.headers_mut();
    let to_remove: Vec<HeaderName> = headers
        .keys()
        .filter(|name| {
            let lower = name.as_str();
            lower.starts_with("access-control-") || lower == "vary"
        })
        .cloned()
        .collect();
    for name in to_remove {
        headers.remove(name);
    }
}

fn mcp_json_error(
    status: StatusCode,
    code: &'static str,
    message: &'static str,
    request_id_value: &str,
) -> Response {
    let mut response = ApiError::with_status_and_code(status, code, message).into_response();
    attach_mcp_security_headers(&mut response, request_id_value);
    response
}

fn has_websocket_upgrade_headers(headers: &HeaderMap) -> bool {
    if headers.contains_key(UPGRADE)
        || headers.contains_key(SEC_WEBSOCKET_KEY)
        || headers.contains_key(SEC_WEBSOCKET_VERSION)
        || headers.contains_key(SEC_WEBSOCKET_PROTOCOL)
    {
        return true;
    }
    for value in headers.get_all(CONNECTION) {
        let Ok(raw) = value.to_str() else {
            return true;
        };
        if raw
            .split(',')
            .map(str::trim)
            .any(|token| token.eq_ignore_ascii_case("upgrade"))
        {
            return true;
        }
    }
    false
}

fn validate_internal_host(headers: &HeaderMap, public_port: u16) -> bool {
    let mut values = headers.get_all(HOST).iter();
    let Some(first) = values.next() else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    let Ok(raw) = first.to_str() else {
        return false;
    };
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized.is_empty()
        || normalized.bytes().any(|b| b <= 0x20 || b == 0x7f)
        || normalized.contains(',')
        || normalized.contains('@')
        || normalized.contains('/')
    {
        return false;
    }
    matches!(
        normalized.as_str(),
        "backend" | "backend:8081" | "127.0.0.1" | "127.0.0.1:8081" | "localhost" | "localhost:8081"
    ) || normalized == format!("127.0.0.1:{public_port}")
        || normalized == format!("localhost:{public_port}")
}

fn validate_forwarded_host(headers: &HeaderMap, public_port: u16) -> bool {
    let mut values = headers.get_all(FORWARDED_HOST_HEADER).iter();
    let Some(first) = values.next() else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    let Ok(raw) = first.to_str() else {
        return false;
    };
    let normalized = raw.trim().to_ascii_lowercase();
    normalized == format!("127.0.0.1:{public_port}")
        || normalized == format!("localhost:{public_port}")
}

fn validate_origin(headers: &HeaderMap, public_port: u16) -> bool {
    let mut values = headers.get_all(ORIGIN).iter();
    let Some(first) = values.next() else {
        // Absent Origin is allowed for native CLI clients (full Bearer auth still required).
        return true;
    };
    if values.next().is_some() {
        return false;
    }
    let Ok(raw) = first.to_str() else {
        return false;
    };
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized.is_empty() || normalized == "null" {
        return false;
    }
    normalized == format!("http://127.0.0.1:{public_port}")
        || normalized == format!("http://localhost:{public_port}")
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn response_content_length(headers: &HeaderMap) -> u64 {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

fn safe_audit_action(method: &Method, headers: &HeaderMap) -> String {
    if *method != Method::POST {
        return format!("mcp.http.{}", method.as_str().to_ascii_lowercase());
    }
    let rpc_method = headers
        .get("mcp-method")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    let tool_name = headers
        .get("mcp-name")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    match (rpc_method, tool_name) {
        ("tools/call", name) if !name.is_empty() => format!("mcp.call.{name}"),
        (m, _) if !m.is_empty() => format!("mcp.rpc.{m}"),
        _ => "mcp.rpc.post".to_string(),
    }
}

fn is_safe_audit_error_code(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 40
        && raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn parse_mcp_response_json(headers: &HeaderMap, body: &[u8]) -> Option<serde_json::Value> {
    if body.is_empty() {
        return None;
    }
    let is_sse = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));
    if is_sse {
        let text = std::str::from_utf8(body).ok()?;
        let mut data_lines = Vec::new();
        for line in text.lines() {
            if let Some(payload) = line.strip_prefix("data:") {
                let trimmed = payload.trim();
                if !trimmed.is_empty() && trimmed != "[DONE]" {
                    data_lines.push(trimmed);
                }
            }
        }
        if data_lines.is_empty() {
            return None;
        }
        serde_json::from_str::<serde_json::Value>(&data_lines.join("\n")).ok()
    } else {
        serde_json::from_slice::<serde_json::Value>(body).ok()
    }
}

fn extract_safe_tool_error_code(rpc_value: &serde_json::Value) -> Option<String> {
    if let Some(code) = rpc_value
        .pointer("/result/structuredContent/error/code")
        .or_else(|| rpc_value.pointer("/result/structuredContent/code"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|c| is_safe_audit_error_code(c))
    {
        return Some(code.to_owned());
    }
    let text = rpc_value
        .pointer("/result/content/0/text")
        .and_then(serde_json::Value::as_str)?;
    let parsed: serde_json::Value = serde_json::from_str(text).ok()?;
    parsed
        .pointer("/error/code")
        .or_else(|| parsed.get("code"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|c| is_safe_audit_error_code(c))
        .map(str::to_owned)
}

/// Classify the audit outcome strictly separating HTTP status from JSON-RPC /
/// MCP tool errors (R19). Never logs payload text or secrets.
fn classify_mcp_audit_outcome(status: StatusCode, headers: &HeaderMap, body: &[u8]) -> String {
    if !status.is_success() {
        return format!("http_{}", status.as_u16());
    }
    if status == StatusCode::ACCEPTED && body.is_empty() {
        return "ok".to_string();
    }
    let Some(rpc_value) = parse_mcp_response_json(headers, body) else {
        return format!("http_{}_unclassified", status.as_u16());
    };
    if rpc_value.get("error").is_some_and(|e| !e.is_null()) {
        if let Some(code) = rpc_value
            .pointer("/error/code")
            .and_then(serde_json::Value::as_i64)
        {
            return format!("http_{}_rpc_error_{code}", status.as_u16());
        }
        return format!("http_{}_rpc_error", status.as_u16());
    }
    if rpc_value
        .pointer("/result/isError")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        if let Some(code) = extract_safe_tool_error_code(&rpc_value) {
            return format!("http_{}_tool_error:{code}", status.as_u16());
        }
        return format!("http_{}_tool_error", status.as_u16());
    }
    if rpc_value.get("result").is_some() {
        return "ok".to_string();
    }
    format!("http_{}_unclassified", status.as_u16())
}

/// Outer ingress guard mounted OUTSIDE `CorsLayer` on BOTH normal and
/// `runtime_diagnostic_only` router branches.
///
/// Handles ONLY exact `/v2/mcp`; every other path passes straight through with
/// zero overhead or behavioral change.
pub(crate) async fn mcp_outer_ingress_guard_middleware(
    State(ingress): State<McpIngress>,
    mut req: Request,
    next: Next,
) -> Response {
    if req.uri().path() != MCP_EXACT_PATH {
        return next.run(req).await;
    }

    let started = Instant::now();
    let rid = request_id::resolve_request_id(req.headers());
    // Persist the single resolved request ID into request headers BEFORE
    // entering inner `request_id_middleware`, auth, and transport so HTTP
    // headers, JSON responses, `ReadContext.request_id`, and `AuditRing` all
    // share the exact same correlation ID (R19).
    if let Ok(value) = HeaderValue::from_str(&rid) {
        req.headers_mut()
            .insert(HeaderName::from_static("x-request-id"), value);
    }

    let runtime = match &ingress {
        McpIngress::Off => {
            return mcp_json_error(
                StatusCode::NOT_FOUND,
                "mcp_disabled",
                "MCP observer endpoint is disabled",
                &rid,
            );
        }
        McpIngress::ObserverV1(runtime) => runtime,
    };

    // Exact path only: reject any query string on /v2/mcp fail-closed.
    if req.uri().query().is_some() {
        runtime.audit.record(
            &rid,
            None,
            "mcp.ingress",
            DEFAULT_POLICY_REVISION,
            "http_404_query_rejected",
            None,
            elapsed_ms(started),
            0,
        );
        return mcp_json_error(
            StatusCode::NOT_FOUND,
            "mcp_route_exact",
            "MCP endpoint requires exact path /v2/mcp without query parameters",
            &rid,
        );
    }

    // Never allow WebSocket upgrades on /v2/mcp.
    if has_websocket_upgrade_headers(req.headers()) {
        runtime.audit.record(
            &rid,
            None,
            "mcp.ingress",
            DEFAULT_POLICY_REVISION,
            "http_403_websocket_forbidden",
            None,
            elapsed_ms(started),
            0,
        );
        return mcp_json_error(
            StatusCode::FORBIDDEN,
            "mcp_websocket_forbidden",
            "WebSocket upgrades are forbidden on /v2/mcp",
            &rid,
        );
    }

    // Verify constant-time DEV gateway attestation BEFORE CORS or auth.
    if !runtime.grants.verify_gateway_attestation(req.headers()) {
        runtime.audit.record(
            &rid,
            None,
            "mcp.ingress",
            DEFAULT_POLICY_REVISION,
            "http_403_attestation_invalid",
            None,
            elapsed_ms(started),
            0,
        );
        return mcp_json_error(
            StatusCode::FORBIDDEN,
            "mcp_gateway_attestation_invalid",
            "missing or invalid development gateway attestation",
            &rid,
        );
    }

    // Verify unique allowed internal Host header.
    if !validate_internal_host(req.headers(), runtime.public_port) {
        runtime.audit.record(
            &rid,
            None,
            "mcp.ingress",
            DEFAULT_POLICY_REVISION,
            "http_403_host_rejected",
            None,
            elapsed_ms(started),
            0,
        );
        return mcp_json_error(
            StatusCode::FORBIDDEN,
            "mcp_host_rejected",
            "disallowed or duplicate Host header on /v2/mcp",
            &rid,
        );
    }

    // Verify unique loopback x-forwarded-host asserted by the DEV gateway.
    if !validate_forwarded_host(req.headers(), runtime.public_port) {
        runtime.audit.record(
            &rid,
            None,
            "mcp.ingress",
            DEFAULT_POLICY_REVISION,
            "http_403_forwarded_host_rejected",
            None,
            elapsed_ms(started),
            0,
        );
        return mcp_json_error(
            StatusCode::FORBIDDEN,
            "mcp_forwarded_host_rejected",
            "missing or invalid x-forwarded-host on /v2/mcp",
            &rid,
        );
    }

    // Verify Origin strictly before Local CorsLayer can emit AllowOrigin::Any.
    if !validate_origin(req.headers(), runtime.public_port) {
        runtime.audit.record(
            &rid,
            None,
            "mcp.ingress",
            DEFAULT_POLICY_REVISION,
            "http_403_origin_rejected",
            None,
            elapsed_ms(started),
            0,
        );
        return mcp_json_error(
            StatusCode::FORBIDDEN,
            "mcp_origin_rejected",
            "disallowed Origin header on /v2/mcp",
            &rid,
        );
    }

    // Reject OPTIONS fail-closed without CORS preflight headers.
    if *req.method() == Method::OPTIONS {
        runtime.audit.record(
            &rid,
            None,
            "mcp.http.options",
            DEFAULT_POLICY_REVISION,
            "http_405_method_not_allowed",
            None,
            elapsed_ms(started),
            0,
        );
        let mut resp = mcp_json_error(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            "OPTIONS is not supported on /v2/mcp",
            &rid,
        );
        resp.headers_mut()
            .insert(ALLOW, HeaderValue::from_static("POST"));
        return resp;
    }

    // Origin has been strictly validated above; strip it before entering Local
    // CorsLayer and rmcp so wildcard CORS never fires and validated same-origin
    // requests pass cleanly through rmcp's empty allowed_origins default.
    req.headers_mut().remove(ORIGIN);

    let mut response = next.run(req).await;
    strip_cors_headers(&mut response);
    attach_mcp_security_headers(&mut response, &rid);
    response
}

/// Dedicated `/v2/mcp` Bearer auth handler invoked from `bearer_auth_middleware`
/// ONLY when `req.uri().path() == "/v2/mcp"`.
///
/// Strictly separates MCP grants from REST tokens: REST tokens always return
/// HTTP `401`, duplicate `Authorization` headers always return HTTP `401`, and
/// rate-limit exceedances return HTTP `429` + `Retry-After` (rounded up).
pub(crate) async fn authenticate_mcp_request(
    mcp_auth: Option<&McpAuthState>,
    mut req: Request,
    next: Next,
) -> Response {
    let started = Instant::now();
    let rid = request_id::resolve_request_id(req.headers());
    let Some(auth) = mcp_auth else {
        return mcp_json_error(
            StatusCode::NOT_FOUND,
            "mcp_disabled",
            "MCP observer endpoint is disabled",
            &rid,
        );
    };

    match auth
        .grants
        .authorize_headers(req.headers(), rid.clone(), Instant::now())
    {
        Ok(read_ctx) => {
            req.extensions_mut().insert(read_ctx);
            next.run(req).await
        }
        Err(AuthError::RateLimited { retry_after_secs }) => {
            auth.audit.record(
                &rid,
                None,
                "mcp.auth",
                DEFAULT_POLICY_REVISION,
                "http_429_rate_limited",
                None,
                elapsed_ms(started),
                0,
            );
            let mut resp = mcp_json_error(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "MCP observer grant rate limit exceeded",
                &rid,
            );
            if let Ok(val) = HeaderValue::from_str(&retry_after_secs.max(1).to_string()) {
                resp.headers_mut().insert(RETRY_AFTER, val);
            }
            resp
        }
        Err(AuthError::WrongInstance) => {
            auth.audit.record(
                &rid,
                None,
                "mcp.auth",
                DEFAULT_POLICY_REVISION,
                "http_409_instance_changed",
                None,
                elapsed_ms(started),
                0,
            );
            mcp_json_error(
                StatusCode::CONFLICT,
                "instance_changed",
                "x-fullmag-api-instance does not match the active observer grant",
                &rid,
            )
        }
        Err(AuthError::InvalidScope) => {
            auth.audit.record(
                &rid,
                None,
                "mcp.auth",
                DEFAULT_POLICY_REVISION,
                "http_409_scope_stale",
                None,
                elapsed_ms(started),
                0,
            );
            mcp_json_error(
                StatusCode::CONFLICT,
                "scope_stale",
                "x-fullmag-session-scope does not match the active observer grant",
                &rid,
            )
        }
        Err(AuthError::Disabled) => mcp_json_error(
            StatusCode::NOT_FOUND,
            "mcp_disabled",
            "MCP observer endpoint is disabled",
            &rid,
        ),
        Err(other) => {
            let outcome = match other {
                AuthError::Revoked => "http_401_revoked",
                AuthError::Expired => "http_401_expired",
                AuthError::WrongAudience => "http_401_wrong_audience",
                AuthError::DuplicateHeader => "http_401_duplicate_header",
                _ => "http_401_unauthorized",
            };
            auth.audit.record(
                &rid,
                None,
                "mcp.auth",
                DEFAULT_POLICY_REVISION,
                outcome,
                None,
                elapsed_ms(started),
                0,
            );
            let mut resp = mcp_json_error(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "missing, invalid, expired, or revoked MCP observer bearer grant",
                &rid,
            );
            resp.headers_mut().insert(
                WWW_AUTHENTICATE,
                HeaderValue::from_static(MCP_WWW_AUTHENTICATE),
            );
            resp
        }
    }
}

/// Fail-closed JSON `404` handler for `/v2/mcp/` and `/v2/mcp/*rest` so
/// trailing slashes or subpaths NEVER fall through to static web HTML.
pub(crate) async fn mcp_subpath_not_found() -> Response {
    let mut response = ApiError::not_found_with_code(
        "not_found",
        "MCP observer endpoint is mounted exclusively at exact path /v2/mcp",
    )
    .into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        HeaderName::from_static(CONTENT_TYPE_OPTIONS_HEADER),
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// Tower `Service` mounted at exact `/v2/mcp` via `Router::route_service`
/// (outside `router_v2::build_v2_router()` and `openapi_v2::ApiDoc`, inside
/// `mutation_admission_middleware`).
#[derive(Clone)]
pub(crate) struct McpRouteService {
    ingress: McpIngress,
}

impl McpRouteService {
    pub(crate) fn new(ingress: McpIngress) -> Self {
        Self { ingress }
    }
}

impl Service<Request<Body>> for McpRouteService {
    type Response = Response;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: Request<Body>) -> Self::Future {
        let ingress = self.ingress.clone();
        Box::pin(async move {
            let started = Instant::now();
            let rid = request_id::resolve_request_id(req.headers());
            let runtime = match ingress {
                McpIngress::Off => {
                    return Ok(mcp_json_error(
                        StatusCode::NOT_FOUND,
                        "mcp_disabled",
                        "MCP observer endpoint is disabled",
                        &rid,
                    ));
                }
                McpIngress::ObserverV1(runtime) => runtime,
            };

            // Defense-in-depth: never serve session data in cold diagnostic-only mode.
            if runtime.runtime_diagnostic_only {
                runtime.audit.record(
                    &rid,
                    None,
                    "mcp.ingress",
                    DEFAULT_POLICY_REVISION,
                    "http_503_diagnostic_only",
                    None,
                    elapsed_ms(started),
                    0,
                );
                return Ok(mcp_json_error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "runtime_unavailable",
                    "Runtime startup failed; MCP observer is disabled in diagnostic-only mode.",
                    &rid,
                ));
            }

            let Some(read_ctx) = req.extensions().get::<ReadContext>().cloned() else {
                let mut resp = mcp_json_error(
                    StatusCode::UNAUTHORIZED,
                    "unauthorized",
                    "missing verified MCP observer read context",
                    &rid,
                );
                resp.headers_mut().insert(
                    WWW_AUTHENTICATE,
                    HeaderValue::from_static(MCP_WWW_AUTHENTICATE),
                );
                return Ok(resp);
            };

            // Re-check grant liveness before entering transport.
            if runtime
                .grants
                .check_active(&read_ctx.grant_id, Instant::now())
                .is_err()
            {
                runtime.audit.record(
                    &read_ctx.request_id,
                    Some(read_ctx.grant_id.as_str()),
                    "mcp.ingress",
                    read_ctx.policy_revision.value(),
                    "http_401_revoked",
                    None,
                    elapsed_ms(started),
                    0,
                );
                let mut resp = mcp_json_error(
                    StatusCode::UNAUTHORIZED,
                    "unauthorized",
                    "observer grant is revoked or expired",
                    &read_ctx.request_id,
                );
                resp.headers_mut().insert(
                    WWW_AUTHENTICATE,
                    HeaderValue::from_static(MCP_WWW_AUTHENTICATE),
                );
                return Ok(resp);
            }

            let action = safe_audit_action(req.method(), req.headers());
            let scope_material = format!(
                "{}|{}|{}",
                read_ctx.session_pin.session_id,
                read_ctx.session_pin.session_epoch,
                read_ctx.session_pin.request_scope_epoch
            );

            let mcp_resp = runtime
                .mcp_service
                .clone()
                .oneshot(req)
                .await
                .expect("McpService error is Infallible");
            let status = mcp_resp.status();
            let (parts, body) = mcp_resp.into_parts();
            let body_bytes = to_bytes(
                Body::new(body),
                MAX_RESPONSE_WIRE_BYTES.saturating_add(4096),
            )
            .await
            .unwrap_or_default();
            let resp_bytes = body_bytes.len() as u64;
            let outcome = classify_mcp_audit_outcome(status, &parts.headers, &body_bytes);

            runtime.audit.record(
                &read_ctx.request_id,
                Some(read_ctx.grant_id.as_str()),
                &action,
                read_ctx.policy_revision.value(),
                &outcome,
                Some(&scope_material),
                elapsed_ms(started),
                resp_bytes,
            );

            let mut response = Response::from_parts(parts, Body::from(body_bytes));
            attach_mcp_security_headers(&mut response, &read_ctx.request_id);
            Ok(response)
        })
    }
}
