//! Optional Bearer token authentication middleware for remote `fullmag-api` deployments.
//!
//! When `FULLMAG_API_AUTH_TOKEN` is set to a non-empty value, all `/v2` and `/v2/*`
//! requests (excluding `OPTIONS` CORS preflight) must supply either:
//! - HTTP header `Authorization: Bearer <token>`, or
//! - WebSocket subprotocol `fullmag.auth.<token>` in `Sec-WebSocket-Protocol`.
//!
//! `/healthz` and static web assets remain accessible so reverse-proxy health checks
//! and the browser shell can load before the user enters a token.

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

use crate::error::ApiError;

pub const API_AUTH_TOKEN_ENV: &str = "FULLMAG_API_AUTH_TOKEN";
pub const WS_AUTH_SUBPROTOCOL_PREFIX: &str = "fullmag.auth.";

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
    if path == "/healthz" || !(path == "/v2" || path.starts_with("/v2/")) {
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
    response
}

fn is_authorized(headers: &HeaderMap, expected: &str) -> bool {
    if let Some(auth_value) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(token) = auth_value
            .strip_prefix("Bearer ")
            .or_else(|| auth_value.strip_prefix("bearer "))
        {
            if constant_time_eq(token.trim().as_bytes(), expected.as_bytes()) {
                return true;
            }
        }
    }

    for value in headers.get_all(SEC_WEBSOCKET_PROTOCOL) {
        let Ok(raw) = value.to_str() else {
            continue;
        };
        for protocol in raw.split(',').map(str::trim) {
            if let Some(token) = protocol.strip_prefix(WS_AUTH_SUBPROTOCOL_PREFIX) {
                if constant_time_eq(token.as_bytes(), expected.as_bytes()) {
                    return true;
                }
            }
        }
    }

    false
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}
