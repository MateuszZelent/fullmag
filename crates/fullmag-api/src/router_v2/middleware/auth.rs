//! Optional Bearer token authentication middleware and remote CSRF/Origin guard
//! for `fullmag-api` deployments.
//!
//! When `FULLMAG_API_AUTH_TOKEN` is set to a non-empty value, all API/WS requests
//! (excluding `OPTIONS` CORS preflight, `/healthz`, and `GET /v2/platform/public-context`)
//! must supply either:
//! - HTTP header `Authorization: Bearer <token>`,
//! - WebSocket subprotocol `fullmag.auth.b64.<base64url-no-pad>` in `Sec-WebSocket-Protocol`, or
//! - WebSocket subprotocol `fullmag.auth.<token>` in `Sec-WebSocket-Protocol` (ASCII-safe fallback).
//!
//! In `server_mode == "remote"` with static UI enabled, non-API static WebUI assets
//! (`/`, `/_next/*`, static files — never `/v1/*`, `/v2/*`, or WebSocket upgrades)
//! bypass Bearer auth so browsers can boot Control Room and present `RemoteAuthGate`.

use std::sync::Arc;

use axum::{
    extract::{Request, State},
    http::{
        header::{AUTHORIZATION, HOST, ORIGIN, REFERER, SEC_WEBSOCKET_PROTOCOL, UPGRADE, WWW_AUTHENTICATE},
        HeaderMap, HeaderValue, Method, StatusCode,
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use sha2::{Digest, Sha256};

use crate::error::ApiError;
use crate::router_v2::middleware::{request_id, version};
use crate::server_mode::ServerDeploymentMode;

pub const API_AUTH_TOKEN_ENV: &str = "FULLMAG_API_AUTH_TOKEN";
pub const API_AUTH_TOKEN_FILE_ENV: &str = "FULLMAG_API_AUTH_TOKEN_FILE";
pub const WS_AUTH_SUBPROTOCOL_PREFIX: &str = "fullmag.auth.";
pub const WS_AUTH_B64_SUBPROTOCOL_PREFIX: &str = "fullmag.auth.b64.";

#[derive(Clone, Debug)]
pub struct BearerAuthState {
    pub expected_token: Option<Arc<str>>,
    pub server_mode: ServerDeploymentMode,
    pub static_ui_enabled: bool,
    pub mcp_auth: Option<crate::agent_control::ingress::McpAuthState>,
}

impl BearerAuthState {
    pub fn from_token(expected_token: Option<Arc<str>>) -> Self {
        Self {
            expected_token,
            server_mode: ServerDeploymentMode::Local,
            static_ui_enabled: true,
            mcp_auth: None,
        }
    }
}

/// Read the configured API Bearer token from `FULLMAG_API_AUTH_TOKEN`, if non-empty.
pub fn api_auth_token_from_environment() -> Option<Arc<str>> {
    std::env::var(API_AUTH_TOKEN_ENV)
        .ok()
        .map(|raw| raw.trim().to_string())
        .filter(|trimmed| !trimmed.is_empty())
        .map(Arc::<str>::from)
}

/// Read the configured API Bearer token from a private `0600` regular file (no symlinks).
pub fn api_auth_token_from_file(path: &std::path::Path) -> Result<Arc<str>, String> {
    let raw = crate::agent_control::config::read_private_file_bounded(path, 256)?;
    validate_api_auth_token_value(&raw, API_AUTH_TOKEN_FILE_ENV)
}

/// Read the configured API Bearer token from `FULLMAG_API_AUTH_TOKEN` and/or
/// `FULLMAG_API_AUTH_TOKEN_FILE`, failing closed if a configured file is unreadable,
/// insecure, malformed, or disagrees with an explicitly set env token.
pub fn api_auth_token_from_environment_or_file() -> Result<Option<Arc<str>>, String> {
    let env_token = match std::env::var(API_AUTH_TOKEN_ENV) {
        Ok(raw) if !raw.trim().is_empty() => {
            Some(validate_api_auth_token_value(&raw, API_AUTH_TOKEN_ENV)?)
        }
        _ => None,
    };
    let file_token = match std::env::var(API_AUTH_TOKEN_FILE_ENV) {
        Ok(raw) if !raw.trim().is_empty() => {
            Some(api_auth_token_from_file(std::path::Path::new(raw.trim()))?)
        }
        _ => None,
    };
    match (env_token, file_token) {
        (Some(env_val), Some(file_val)) => {
            if constant_time_eq_sha256(env_val.as_bytes(), file_val.as_bytes()) {
                Ok(Some(env_val))
            } else {
                Err(format!(
                    "{API_AUTH_TOKEN_ENV} and {API_AUTH_TOKEN_FILE_ENV} disagree"
                ))
            }
        }
        (Some(val), None) | (None, Some(val)) => Ok(Some(val)),
        (None, None) => Ok(None),
    }
}

fn validate_api_auth_token_value(raw: &str, source: &str) -> Result<Arc<str>, String> {
    let trimmed = raw.trim_matches(|c| c == '\n' || c == '\r' || c == ' ' || c == '\t');
    if trimmed.is_empty() {
        return Err(format!("{source} must not be empty"));
    }
    if trimmed.len() > 256
        || trimmed
            .bytes()
            .any(|b| b < 0x21 || b == 0x7f)
    {
        return Err(format!("{source} contains invalid header characters"));
    }
    Ok(Arc::<str>::from(trimmed))
}

fn is_static_ui_asset_request(method: &Method, path: &str, headers: &HeaderMap) -> bool {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return false;
    }
    if headers.contains_key(UPGRADE) || headers.contains_key(SEC_WEBSOCKET_PROTOCOL) {
        return false;
    }
    let is_api_or_ws = path == "/v1"
        || path.starts_with("/v1/")
        || path == "/v2"
        || path.starts_with("/v2/")
        || path == "/ws"
        || path.starts_with("/ws/");
    !is_api_or_ws
}

/// Axum middleware enforcing an optional Bearer token captured at startup (or in tests).
pub async fn bearer_auth_middleware(
    State(auth): State<BearerAuthState>,
    req: Request,
    next: Next,
) -> Response {
    // Exact `/v2/mcp` uses its dedicated scoped observer grant policy and NEVER
    // falls through to REST Bearer auth, OPTIONS bypass, or no-auth bypass.
    if req.uri().path() == crate::agent_control::ingress::MCP_EXACT_PATH {
        return crate::agent_control::ingress::authenticate_mcp_request(
            auth.mcp_auth.as_ref(),
            req,
            next,
        )
        .await;
    }

    let Some(expected) = auth.expected_token.as_deref() else {
        return next.run(req).await;
    };
    if expected.is_empty() {
        return next.run(req).await;
    }

    if *req.method() == Method::OPTIONS {
        return next.run(req).await;
    }

    let path = req.uri().path();
    if path == "/healthz"
        || (matches!(*req.method(), Method::GET | Method::HEAD)
            && path == "/v2/platform/public-context")
    {
        return next.run(req).await;
    }

    if auth.server_mode == ServerDeploymentMode::Remote
        && auth.static_ui_enabled
        && is_static_ui_asset_request(req.method(), path, req.headers())
    {
        return next.run(req).await;
    }

    if is_authorized(req.headers(), expected) {
        return next.run(req).await;
    }

    let mut response = ApiError {
        status: StatusCode::UNAUTHORIZED,
        code: Some("unauthorized".to_string()),
        message: "missing or invalid API bearer token".to_string(),
        diagnostics: Vec::new(),
    }
    .into_response();
    response
        .headers_mut()
        .insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    version::add_contract_headers(&mut response);
    let rid = request_id::resolve_request_id(req.headers());
    if let Ok(value) = HeaderValue::from_str(&rid) {
        response.headers_mut().insert("x-request-id", value);
    }
    response
}

pub fn is_bearer_authorized(headers: &HeaderMap, expected: &str) -> bool {
    is_authorized(headers, expected)
}

/// Strict same-origin / explicit-CORS-origin CSRF guard for script mutations in
/// `remote` mode when `FULLMAG_ALLOW_INSECURE_NO_AUTH=1` (e.g. behind an OAuth proxy).
pub fn verify_remote_csrf_origin(
    headers: &HeaderMap,
    allowed_origins: &[String],
) -> Result<(), ApiError> {
    let origin = headers
        .get(ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty());

    if let Some(origin_value) = origin {
        if origin_value.eq_ignore_ascii_case("null") {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "csrf_origin_rejected",
                "script mutation rejected: null Origin header is not permitted in remote mode",
            ));
        }
        if allowed_origins
            .iter()
            .any(|allowed| allowed.trim().eq_ignore_ascii_case(origin_value))
        {
            return Ok(());
        }
    }

    if let Some(fetch_site) = headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        if !matches!(
            fetch_site.to_ascii_lowercase().as_str(),
            "same-origin" | "none"
        ) {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "csrf_origin_rejected",
                format!(
                    "script mutation rejected: Sec-Fetch-Site '{fetch_site}' is not same-origin"
                ),
            ));
        }
    }

    let expected_hosts = expected_request_hosts(headers);
    if let Some(origin_value) = origin {
        let Some(origin_authority) = extract_url_authority(origin_value) else {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "csrf_origin_rejected",
                "script mutation rejected: malformed Origin header",
            ));
        };
        if !authority_matches_any(&origin_authority, &expected_hosts) {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "csrf_origin_rejected",
                format!(
                    "script mutation rejected: Origin '{origin_value}' does not match request host or FULLMAG_CORS_ALLOW_ORIGINS"
                ),
            ));
        }
        return Ok(());
    }

    if let Some(referer) = headers
        .get(REFERER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let Some(referer_authority) = extract_url_authority(referer) else {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "csrf_origin_rejected",
                "script mutation rejected: malformed Referer header",
            ));
        };
        if !authority_matches_any(&referer_authority, &expected_hosts) {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "csrf_origin_rejected",
                "script mutation rejected: Referer does not match request host",
            ));
        }
    }

    Ok(())
}

fn expected_request_hosts(headers: &HeaderMap) -> Vec<String> {
    let mut hosts = Vec::new();
    for header_name in [
        Some(HOST),
        axum::http::HeaderName::from_bytes(b"x-forwarded-host").ok(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(raw) = headers.get(header_name).and_then(|v| v.to_str().ok()) {
            for candidate in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                hosts.push(candidate.to_ascii_lowercase());
            }
        }
    }
    hosts
}

fn extract_url_authority(url: &str) -> Option<String> {
    let (_scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?.trim();
    if authority.is_empty() {
        return None;
    }
    Some(authority.to_ascii_lowercase())
}

fn authority_matches_any(authority: &str, expected_hosts: &[String]) -> bool {
    if expected_hosts.is_empty() {
        return false;
    }
    let strip_default_port = |value: &str| -> String {
        value
            .strip_suffix(":80")
            .or_else(|| value.strip_suffix(":443"))
            .unwrap_or(value)
            .to_string()
    };
    let norm = strip_default_port(authority);
    expected_hosts
        .iter()
        .any(|host| host == authority || strip_default_port(host) == norm)
}

fn is_authorized(headers: &HeaderMap, expected: &str) -> bool {
    // Reject ambiguous/duplicate Authorization headers fail-closed.
    let mut auth_headers = headers.get_all(AUTHORIZATION).iter();
    if let Some(first) = auth_headers.next() {
        if auth_headers.next().is_some() {
            return false;
        }
        if let Ok(auth_value) = first.to_str() {
            if let Some(token) = auth_value
                .strip_prefix("Bearer ")
                .or_else(|| auth_value.strip_prefix("bearer "))
            {
                let trimmed = token.trim();
                if !trimmed.is_empty()
                    && constant_time_eq_sha256(trimmed.as_bytes(), expected.as_bytes())
                {
                    return true;
                }
            }
        }
        // An explicit Authorization header failed; do not silently accept a WS fallback.
        return false;
    }

    for value in headers.get_all(SEC_WEBSOCKET_PROTOCOL) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for protocol in raw.split(',').map(str::trim) {
            if let Some(b64_token) = protocol.strip_prefix(WS_AUTH_B64_SUBPROTOCOL_PREFIX) {
                if let Ok(decoded) = URL_SAFE_NO_PAD.decode(b64_token) {
                    if constant_time_eq_sha256(&decoded, expected.as_bytes()) {
                        return true;
                    }
                }
            } else if let Some(token) = protocol.strip_prefix(WS_AUTH_SUBPROTOCOL_PREFIX) {
                if constant_time_eq_sha256(token.as_bytes(), expected.as_bytes()) {
                    return true;
                }
            }
        }
    }

    false
}

/// Constant-time comparison over SHA-256 digests so neither token length nor byte
/// prefix timing leaks information.
fn constant_time_eq_sha256(left: &[u8], right: &[u8]) -> bool {
    let left_digest = Sha256::digest(left);
    let right_digest = Sha256::digest(right);
    ring::constant_time::verify_slices_are_equal(left_digest.as_slice(), right_digest.as_slice())
        .is_ok()
}
