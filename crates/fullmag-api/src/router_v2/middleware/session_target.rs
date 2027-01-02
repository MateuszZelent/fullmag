//! Pre-routing session target resolution and URI-prefix rewriting for
//! multi-session live backends (`/v2/sessions/{session_id}/...`).
//!
//! Instead of duplicating 267 Axum routes and 243 `Path(...)` extractors, this
//! dispatcher runs before route matching:
//! - `/v2/sessions/current...` resolves the current default `LiveSessionContext`
//!   and sets task-local `RequestedSessionTarget::Current`.
//! - `/v2/sessions/<id>...` (where `<id>` is neither `"current"` nor `"previews"`)
//!   percent-decodes `<id>`, resolves its `LiveSessionContext` (returning
//!   `404 session_not_found` if absent), rewrites the URI prefix to
//!   `/v2/sessions/current...` (preserving any query string), and dispatches to
//!   a cached `Router` bound to that session's `AppState`.
//! - `DELETE /v2/sessions/<id>` (with no subpath) is forwarded directly to the
//!   root router so it matches the explicit session deletion handler.

use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{HeaderValue, Method, Request, Uri},
    response::{IntoResponse, Response},
    Router,
};
use tower::ServiceExt;

use crate::error::ApiError;
use crate::router_v2::middleware::{request_id, version};
use crate::types::{AppState, LiveSessionContext};

fn attach_early_contract_headers(req_headers: &axum::http::HeaderMap, response: &mut Response) {
    version::add_contract_headers(response);
    let rid = request_id::resolve_request_id(req_headers);
    if let Ok(val) = HeaderValue::from_str(&rid) {
        response.headers_mut().insert("x-request-id", val);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RequestedSessionTarget {
    Current,
    Explicit(String),
}

tokio::task_local! {
    static REQUESTED_SESSION_TARGET: RequestedSessionTarget;
}

/// Returns the session target resolved for the current request task, if any.
pub(crate) fn current_requested_session_target() -> Option<RequestedSessionTarget> {
    REQUESTED_SESSION_TARGET
        .try_with(Clone::clone)
        .ok()
}

/// Tokio task locals do not propagate to spawned futures automatically.
pub(crate) fn bind_current_session_target<F: std::future::Future>(
    future: F,
) -> impl std::future::Future<Output = F::Output> {
    let target = current_requested_session_target();
    async move {
        match target {
            Some(target) => REQUESTED_SESSION_TARGET.scope(target, future).await,
            None => future.await,
        }
    }
}

#[cfg(test)]
pub(crate) async fn with_explicit_session_target_for_test<F: std::future::Future>(
    session_id: String,
    fut: F,
) -> F::Output {
    REQUESTED_SESSION_TARGET
        .scope(RequestedSessionTarget::Explicit(session_id), fut)
        .await
}

struct SessionTargetDispatcher {
    root_state: Arc<AppState>,
    router_template: Router<Arc<AppState>>,
    root_router: Router,
    cache_enabled: bool,
}

impl SessionTargetDispatcher {
    fn new(router_template: Router<Arc<AppState>>, root_state: Arc<AppState>, cache_enabled: bool) -> Self {
        let root_router = router_template.clone().with_state(root_state.clone());
        Self {
            root_state,
            router_template,
            root_router,
            cache_enabled,
        }
    }

    fn router_for_context(
        &self,
        session_id: Option<&str>,
        ctx: &Arc<LiveSessionContext>,
    ) -> Router {
        if Arc::ptr_eq(ctx, &self.root_state.bound_session) {
            return self.root_router.clone();
        }
        // Different route templates must never share the public session cache.
        if !self.cache_enabled {
            return self.router_template.clone().with_state(self.root_state.with_live_session(ctx.clone()));
        }
        let ctx_id = ctx.context_id;
        if let Some(id) = session_id {
            if let Some((cached_ctx_id, router)) = self
                .root_state
                .session_router_cache
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(id)
            {
                if *cached_ctx_id == ctx_id {
                    return router.clone();
                }
            }
            let session_state = self.root_state.with_live_session(ctx.clone());
            let built = self.router_template.clone().with_state(session_state);
            // Canonical lock order: `live_sessions` -> `session_router_cache`.
            // Re-verify under lock that `live_sessions.get(id)` STILL points to
            // the exact same `context_id` before caching, preventing a racing
            // `DELETE` or replacement from having a deleted `Arc` re-inserted.
            let active = self
                .root_state
                .live_sessions
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut cache = self
                .root_state
                .session_router_cache
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            cache.retain(|cached_id, (cached_ctx_id, _)| {
                active
                    .get(cached_id)
                    .is_some_and(|live_ctx| live_ctx.context_id == *cached_ctx_id)
            });
            if active
                .get(id)
                .is_some_and(|live_ctx| live_ctx.context_id == ctx_id)
            {
                cache.insert(id.to_string(), (ctx_id, built.clone()));
            }
            return built;
        }
        let session_state = self.root_state.with_live_session(ctx.clone());
        self.router_template.clone().with_state(session_state)
    }
}

/// Wrap an un-stated `Router<Arc<AppState>>` with pre-routing multi-session
/// resolution and URI-prefix rewriting.
pub(crate) fn wrap_with_session_target(
    router_template: Router<Arc<AppState>>,
    root_state: Arc<AppState>,
) -> Router {
    let dispatcher = Arc::new(SessionTargetDispatcher::new(router_template, root_state, true));
    Router::new()
        .fallback(dispatch_session_target)
        .with_state(dispatcher)
}

/// Route a private template without reading or populating the public router cache.
pub(crate) fn wrap_with_uncached_session_target(
    router_template: Router<Arc<AppState>>,
    root_state: Arc<AppState>,
) -> Router {
    let dispatcher = Arc::new(SessionTargetDispatcher::new(router_template, root_state, false));
    Router::new()
        .fallback(dispatch_session_target)
        .with_state(dispatcher)
}

fn is_scoped_v1_internal_live_path(path: &str) -> bool {
    matches!(
        path,
        "/v1/internal/live/current/snapshot"
            | "/v1/internal/live/current/session"
            | "/v1/internal/live/current/runtime"
            | "/v1/internal/live/current/scalars"
            | "/v1/internal/live/current/fields"
            | "/v1/internal/live/current/heartbeat"
            | "/v1/internal/live/current/control/wait"
            | "/v1/internal/live/current/display-selection"
    )
}

fn is_scoped_v2_current_internal_live_subpath(rest: &str) -> bool {
    matches!(
        rest,
        "/internal/live/snapshot"
            | "/internal/live/preparation-receipt"
            | "/internal/live/materialize-preparation"
    )
}

enum ScopedHeaderLookup {
    /// Header was absent.
    Absent,
    /// Exactly one valid canonical `x-fullmag-session-scope` header was present.
    Valid(crate::router_v2::middleware::session_scope::ExpectedSessionScope),
    /// Duplicate, non-ASCII, or malformed header — forward to router so
    /// `session_scope_middleware` produces the exact standard 400 response.
    Invalid,
}

fn inspect_session_scope_header(headers: &axum::http::HeaderMap) -> ScopedHeaderLookup {
    let mut values = headers
        .get_all(crate::router_v2::middleware::session_scope::HEADER_NAME)
        .iter();
    let Some(first) = values.next() else {
        return ScopedHeaderLookup::Absent;
    };
    if values.next().is_some() {
        return ScopedHeaderLookup::Invalid;
    }
    let Ok(raw) = first.to_str() else {
        return ScopedHeaderLookup::Invalid;
    };
    match crate::router_v2::middleware::session_scope::parse_expected_session_scope(raw) {
        Ok(scope) => ScopedHeaderLookup::Valid(scope),
        Err(_) => ScopedHeaderLookup::Invalid,
    }
}

fn extract_query_session_id(uri: &Uri) -> Option<String> {
    let query = uri.query()?;
    for pair in query.split('&') {
        let Some((key, raw_value)) = pair.split_once('=') else {
            continue;
        };
        if key == "session_id" || key == "sessionId" {
            let plus_decoded = raw_value.replace('+', " ");
            let decoded = percent_decode_segment(&plus_decoded)?;
            let trimmed = decoded.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn stale_session_scope_response(req_headers: &axum::http::HeaderMap) -> Response {
    let mut response = ApiError::conflict_with_code(
        "request_context_stale",
        "request_context_stale",
    )
    .into_response();
    attach_early_contract_headers(req_headers, &mut response);
    response
}

async fn resolve_scoped_session_context(
    root_state: &AppState,
    session_id: &str,
) -> Option<Arc<LiveSessionContext>> {
    if let Some(ctx) = root_state.get_live_session(session_id) {
        return Some(ctx);
    }
    let bound_matches = root_state
        .bound_session
        .current_live_state
        .read()
        .await
        .as_ref()
        .is_some_and(|snap| snap.session.session_id == session_id);
    if bound_matches {
        return Some(root_state.bound_session.clone());
    }
    None
}

async fn dispatch_session_target(
    State(dispatcher): State<Arc<SessionTargetDispatcher>>,
    mut req: Request<Body>,
) -> Response {
    const PREFIX: &str = "/v2/sessions/";
    let path = req.uri().path().to_string();

    // MCP observer reads resolve their explicitly grant-bound session inside
    // `agent_control` and must NEVER bind to `current` tab state.
    if path == crate::agent_control::ingress::MCP_EXACT_PATH {
        return forward(dispatcher.root_router.clone(), req).await;
    }

    // Analysis URLs retain their public spelling while resolving the same
    // session context as the websocket and live resources.
    if path == "/v2/analysis/textures"
        || path.starts_with("/v2/analysis/textures/")
        || path == "/v2/analysis/reports/pptx"
        || path.starts_with("/v2/analysis/reports/pptx/")
    {
        // Portable analysis must resolve the empty root workspace, never the
        // current session that may have appeared since its scope was confirmed.
        if req.headers().contains_key(
            crate::router_v2::middleware::session_scope::EMPTY_TEXTURE_SCOPE_HEADER
        ) {
            return REQUESTED_SESSION_TARGET
                .scope(RequestedSessionTarget::Current, forward(dispatcher.root_router.clone(), req))
                .await;
        }
        let (id, ctx) = match inspect_session_scope_header(req.headers()) {
            ScopedHeaderLookup::Valid(scope) => {
                match resolve_scoped_session_context(&dispatcher.root_state, &scope.session_id).await {
                    Some(ctx) => (Some(scope.session_id), ctx),
                    None => return stale_session_scope_response(req.headers()),
                }
            }
            ScopedHeaderLookup::Invalid => {
                return forward(dispatcher.root_router.clone(), req).await;
            }
            ScopedHeaderLookup::Absent => match dispatcher.root_state.current_live_session_entry() {
                Some((id, ctx)) => (Some(id), ctx),
                None => (None, dispatcher.root_state.bound_session.clone()),
            },
        };
        let router = dispatcher.router_for_context(id.as_deref(), &ctx);
        return REQUESTED_SESSION_TARGET
            .scope(RequestedSessionTarget::Current, forward(router, req))
            .await;
    }

    if is_scoped_v1_internal_live_path(&path) {
        let router = match inspect_session_scope_header(req.headers()) {
            ScopedHeaderLookup::Valid(scope) => {
                match resolve_scoped_session_context(&dispatcher.root_state, &scope.session_id)
                    .await
                {
                    Some(ctx) => dispatcher.router_for_context(Some(&scope.session_id), &ctx),
                    None => return stale_session_scope_response(req.headers()),
                }
            }
            ScopedHeaderLookup::Invalid => dispatcher.root_router.clone(),
            ScopedHeaderLookup::Absent => {
                if path == "/v1/internal/live/current/control/wait" {
                    if let Some(query_session_id) = extract_query_session_id(req.uri()) {
                        match dispatcher.root_state.get_live_session(&query_session_id) {
                            Some(ctx) => {
                                dispatcher.router_for_context(Some(&query_session_id), &ctx)
                            }
                            None => dispatcher.root_router.clone(),
                        }
                    } else {
                        match dispatcher.root_state.current_live_session_entry() {
                            Some((cur_id, ctx)) => {
                                dispatcher.router_for_context(Some(&cur_id), &ctx)
                            }
                            None => dispatcher.root_router.clone(),
                        }
                    }
                } else {
                    match dispatcher.root_state.current_live_session_entry() {
                        Some((cur_id, ctx)) => dispatcher.router_for_context(Some(&cur_id), &ctx),
                        None => dispatcher.root_router.clone(),
                    }
                }
            }
        };
        return forward(router, req).await;
    }

    if let Some(after_prefix) = path.strip_prefix(PREFIX) {
        let (raw_segment, rest) = match after_prefix.find('/') {
            Some(idx) => (&after_prefix[..idx], &after_prefix[idx..]),
            None => (after_prefix, ""),
        };

        if raw_segment.is_empty() || raw_segment == "previews" {
            return forward(dispatcher.root_router.clone(), req).await;
        }

        if raw_segment == "current" {
            if is_scoped_v2_current_internal_live_subpath(rest)
                || rest == "/analysis/reports/pptx"
                || rest.starts_with("/analysis/reports/pptx/")
            {
                let router = match inspect_session_scope_header(req.headers()) {
                    ScopedHeaderLookup::Valid(scope) => {
                        match resolve_scoped_session_context(
                            &dispatcher.root_state,
                            &scope.session_id,
                        )
                        .await
                        {
                            Some(ctx) => {
                                dispatcher.router_for_context(Some(&scope.session_id), &ctx)
                            }
                            None => return stale_session_scope_response(req.headers()),
                        }
                    }
                    ScopedHeaderLookup::Invalid => dispatcher.root_router.clone(),
                    ScopedHeaderLookup::Absent => {
                        match dispatcher.root_state.current_live_session_entry() {
                            Some((id, ctx)) => dispatcher.router_for_context(Some(&id), &ctx),
                            None => dispatcher.root_router.clone(),
                        }
                    }
                };
                return REQUESTED_SESSION_TARGET
                    .scope(RequestedSessionTarget::Current, forward(router, req))
                    .await;
            }
            let (current_id, ctx) = match dispatcher.root_state.current_live_session_entry() {
                Some((id, ctx)) => (Some(id), ctx),
                None => {
                    if let ScopedHeaderLookup::Valid(scope) =
                        inspect_session_scope_header(req.headers())
                    {
                        let bound_matches = dispatcher
                            .root_state
                            .bound_session
                            .current_live_state
                            .read()
                            .await
                            .as_ref()
                            .is_some_and(|snap| snap.session.session_id == scope.session_id);
                        if !bound_matches {
                            return stale_session_scope_response(req.headers());
                        }
                    }
                    (None, dispatcher.root_state.bound_session.clone())
                }
            };
            let router = dispatcher.router_for_context(current_id.as_deref(), &ctx);
            return REQUESTED_SESSION_TARGET
                .scope(RequestedSessionTarget::Current, forward(router, req))
                .await;
        }

        if rest.is_empty() && *req.method() == Method::DELETE {
            return forward(dispatcher.root_router.clone(), req).await;
        }

        let decoded_id = match percent_decode_segment(raw_segment) {
            Some(id) if !id.is_empty() => id,
            _ => {
                let mut response = ApiError::bad_request(format!(
                    "invalid percent-encoded session_id segment: '{raw_segment}'"
                ))
                .into_response();
                attach_early_contract_headers(req.headers(), &mut response);
                return response;
            }
        };

        let Some(ctx) = dispatcher.root_state.get_live_session(&decoded_id) else {
            let mut response = ApiError::not_found_with_code(
                "session_not_found",
                format!("live session '{decoded_id}' was not found"),
            )
            .into_response();
            attach_early_contract_headers(req.headers(), &mut response);
            return response;
        };

        let rewritten_uri = match rewrite_session_uri(req.uri(), rest) {
            Ok(uri) => uri,
            Err(error) => {
                let mut response = error.into_response();
                attach_early_contract_headers(req.headers(), &mut response);
                return response;
            }
        };
        *req.uri_mut() = rewritten_uri;

        let router = dispatcher.router_for_context(Some(&decoded_id), &ctx);
        return REQUESTED_SESSION_TARGET
            .scope(
                RequestedSessionTarget::Explicit(decoded_id),
                forward(router, req),
            )
            .await;
    }

    forward(dispatcher.root_router.clone(), req).await
}

async fn forward(router: Router, req: Request<Body>) -> Response {
    match router.oneshot(req).await {
        Ok(response) => response,
        Err(infallible) => match infallible {},
    }
}

fn rewrite_session_uri(original: &Uri, rest: &str) -> Result<Uri, ApiError> {
    let mut path_and_query = String::with_capacity("/v2/sessions/current".len() + rest.len() + 32);
    path_and_query.push_str("/v2/sessions/current");
    path_and_query.push_str(rest);
    if let Some(query) = original.query() {
        path_and_query.push('?');
        path_and_query.push_str(query);
    }

    let mut parts = original.clone().into_parts();
    parts.path_and_query = Some(
        path_and_query
            .parse()
            .map_err(|error| ApiError::bad_request(format!("invalid rewritten URI: {error}")))?,
    );
    Uri::from_parts(parts)
        .map_err(|error| ApiError::bad_request(format!("failed to rebuild URI: {error}")))
}

fn percent_decode_segment(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}
