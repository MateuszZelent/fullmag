//! Optional Bearer token authentication middleware for remote `fullmag-api` deployments.
//!
//! When `FULLMAG_API_AUTH_TOKEN` is set to a non-empty value, all requests on the
//! listener (excluding `OPTIONS` CORS preflight and `/healthz`) must supply either:
//! - HTTP header `Authorization: Bearer <token>`,
//! - WebSocket subprotocol `fullmag.auth.b64.<base64url-no-pad>` in `Sec-WebSocket-Protocol`, or
//! - WebSocket subprotocol `fullmag.auth.<token>` in `Sec-WebSocket-Protocol` (ASCII-safe fallback).

use std::sync::Arc;

use axum::{
    extract::{Request, State},
    http::{
        header::{AUTHORIZATION, SEC_WEBSOCKET_PROTOCOL, WWW_AUTHENTICATE},
        HeaderMap, HeaderValue, Method, StatusCode,
    },
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use sha2::{Digest, Sha256};

use crate::error::ApiError;
use crate::router_v2::middleware::{request_id, version};

pub const API_AUTH_TOKEN_ENV: &str = "FULLMAG_API_AUTH_TOKEN";
pub const WS_AUTH_SUBPROTOCOL_PREFIX: &str = "fullmag.auth.";
pub const WS_AUTH_B64_SUBPROTOCOL_PREFIX: &str = "fullmag.auth.b64.";

/// Read the configured API Bearer token from `FULLMAG_API_AUTH_TOKEN`, if non-empty.
pub fn api_auth_token_from_environment() -> Option<Arc<str>> {
    std::env::var(API_AUTH_TOKEN_ENV)
        .ok()
        .map(|raw| raw.trim().to_string())
        .filter(|trimmed| !trimmed.is_empty())
        .map(Arc::<str>::from)
}

/// Axum middleware enforcing an optional Bearer token captured at startup (or in tests).
pub async fn bearer_auth_middleware(
    State(expected_token): State<Option<Arc<str>>>,
    req: Request,
    next: Next,
) -> Response {
    let Some(expected) = expected_token.as_deref() else {
        return next.run(req).await;
    };
    if expected.is_empty() {
        return next.run(req).await;
    }

    if *req.method() == Method::OPTIONS {
        return next.run(req).await;
    }

    let path = req.uri().path();
    if path == "/healthz" {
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

fn is_authorized(headers: &HeaderMap, expected: &str) -> bool {
    if let Some(auth_value) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(token) = auth_value
            .strip_prefix("Bearer ")
            .or_else(|| auth_value.strip_prefix("bearer "))
        {
            if constant_time_eq_sha256(token.trim().as_bytes(), expected.as_bytes()) {
                return true;
            }
        }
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
    let mut diff = 0u8;
    for (a, b) in left_digest.iter().zip(right_digest.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}
