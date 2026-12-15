//! Fullmag-local MicroLab authentication sessions.
//!
//! The user's CLI token is sent only to MicroLab's fixed HTTPS login endpoint. The
//! resulting MicroLab access token stays in this router's bounded memory registry;
//! clients receive only a random Fullmag session handle.

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::Body,
    extract::Extension,
    http::{header, HeaderMap, HeaderValue, Request, StatusCode},
    middleware::Next,
    response::Response,
    Json,
};
use reqwest::redirect::Policy;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::ApiError;

mod device;
mod queue;
mod workspace;

const MICROLAB_CLI_LOGIN_URL: &str =
    "https://amucontainers.orion.zfns.eu.org/api/v1/auth/cli-login";
const MICROLAB_CURRENT_USER_URL: &str = "https://amucontainers.orion.zfns.eu.org/api/v1/auth/me";
const SESSION_HEADER: &str = "x-fullmag-microlab-session";
const MAX_CLI_TOKEN_BYTES: usize = 512;
const MIN_CLI_TOKEN_BYTES: usize = 16;
const MAX_UPSTREAM_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_SESSIONS: usize = 512;
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(8);

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum CreateSessionRequest {
    Cli { cli_token: String },
    Device { device_login: bool },
}

#[derive(Serialize)]
struct CreateSessionResponse {
    user_id: i64,
    username: String,
    expires_at_ms: u64,
    session_handle: String,
}

#[derive(Debug, Serialize)]
struct SessionStatusResponse {
    user_id: i64,
    username: String,
    expires_at_ms: u64,
}

#[derive(Debug, Serialize)]
struct SignOutResponse {
    signed_out: bool,
}

struct UpstreamToken {
    access_token: String,
    expires_at_ms: u64,
}

#[derive(Clone, Deserialize)]
struct MicroLabUser {
    id: i64,
    username: String,
    is_active: bool,
    requires_two_fa_setup: bool,
}

trait MicroLabAuthenticator: Send + Sync {
    fn cli_login<'a>(
        &'a self,
        cli_token: &'a str,
    ) -> BoxFuture<'a, Result<UpstreamToken, UpstreamError>>;

    fn current_user<'a>(
        &'a self,
        access_token: &'a str,
    ) -> BoxFuture<'a, Result<MicroLabUser, UpstreamError>>;

    fn active_jobs_page<'a>(
        &'a self,
        access_token: &'a str,
        skip: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<workspace::ActiveJobsPage, UpstreamError>>;

    fn active_tasks_page<'a>(
        &'a self,
        access_token: &'a str,
        page: usize,
        page_size: usize,
    ) -> BoxFuture<'a, Result<workspace::ActiveTasksPage, UpstreamError>>;
}

struct ReqwestMicroLabAuthenticator {
    client: Result<reqwest::Client, ()>,
}

impl ReqwestMicroLabAuthenticator {
    fn new() -> Self {
        // Proxy environment variables and redirects are intentionally disabled so
        // credentials can reach only the fixed, certificate-verified HTTPS host.
        let client = reqwest::Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(Policy::none())
            .user_agent("Fullmag")
            .connect_timeout(UPSTREAM_CONNECT_TIMEOUT)
            .timeout(UPSTREAM_TIMEOUT)
            .build()
            .map_err(|_| ());
        Self { client }
    }

    fn client(&self) -> Result<&reqwest::Client, UpstreamError> {
        self.client.as_ref().map_err(|_| UpstreamError::Unavailable)
    }
}

#[derive(Serialize)]
struct CliLoginPayload<'a> {
    cli_token: &'a str,
}

#[derive(Deserialize)]
struct CliLoginResponse {
    access_token: String,
    token_type: String,
    expires_at_ms: u64,
}

impl MicroLabAuthenticator for ReqwestMicroLabAuthenticator {
    fn cli_login<'a>(
        &'a self,
        cli_token: &'a str,
    ) -> BoxFuture<'a, Result<UpstreamToken, UpstreamError>> {
        Box::pin(async move {
            let client = self.client()?;
            let response = client
                .post(MICROLAB_CLI_LOGIN_URL)
                .json(&CliLoginPayload { cli_token })
                .send()
                .await
                .map_err(map_request_error)?;
            let login: CliLoginResponse =
                decode_json_response(response, RequestStage::Login).await?;
            if login.access_token.is_empty()
                || login.access_token.len() > MAX_UPSTREAM_RESPONSE_BYTES / 2
                || !login.token_type.eq_ignore_ascii_case("bearer")
            {
                return Err(UpstreamError::InvalidResponse);
            }
            let expires_at_ms = login.expires_at_ms;
            if expires_at_ms <= unix_time_ms() {
                return Err(UpstreamError::InvalidResponse);
            }
            Ok(UpstreamToken {
                access_token: login.access_token,
                expires_at_ms,
            })
        })
    }

    fn current_user<'a>(
        &'a self,
        access_token: &'a str,
    ) -> BoxFuture<'a, Result<MicroLabUser, UpstreamError>> {
        Box::pin(async move {
            let client = self.client()?;
            let response = client
                .get(MICROLAB_CURRENT_USER_URL)
                .bearer_auth(access_token)
                .header(header::ACCEPT, "application/json")
                .send()
                .await
                .map_err(map_request_error)?;
            decode_json_response(response, RequestStage::CurrentUser).await
        })
    }

    fn active_jobs_page<'a>(
        &'a self,
        access_token: &'a str,
        skip: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<workspace::ActiveJobsPage, UpstreamError>> {
        Box::pin(async move {
            workspace::fetch_jobs_page(self.client()?, access_token, skip, limit).await
        })
    }

    fn active_tasks_page<'a>(
        &'a self,
        access_token: &'a str,
        page: usize,
        page_size: usize,
    ) -> BoxFuture<'a, Result<workspace::ActiveTasksPage, UpstreamError>> {
        Box::pin(async move {
            workspace::fetch_tasks_page(self.client()?, access_token, page, page_size).await
        })
    }
}

#[derive(Clone, Copy)]
enum RequestStage {
    Login,
    CurrentUser,
    ActiveJobs,
    ActiveTasks,
}

#[derive(Clone, Copy, Debug)]
enum UpstreamError {
    InvalidCredentials,
    Inactive,
    AccessDenied,
    RateLimited,
    Timeout,
    Unavailable,
    InvalidResponse,
    TooManyRecords,
}

async fn decode_json_response<T: DeserializeOwned>(
    response: reqwest::Response,
    stage: RequestStage,
) -> Result<T, UpstreamError> {
    decode_json_response_with_limit(response, stage, MAX_UPSTREAM_RESPONSE_BYTES).await
}

async fn decode_json_response_with_limit<T: DeserializeOwned>(
    mut response: reqwest::Response,
    stage: RequestStage,
    max_bytes: usize,
) -> Result<T, UpstreamError> {
    let status = response.status();
    if !status.is_success() {
        return Err(map_upstream_status(status, stage));
    }
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err(UpstreamError::InvalidResponse);
    }

    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(map_request_error)? {
        if body.len().saturating_add(chunk.len()) > max_bytes {
            return Err(UpstreamError::InvalidResponse);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| UpstreamError::InvalidResponse)
}

fn map_request_error(error: reqwest::Error) -> UpstreamError {
    if error.is_timeout() {
        UpstreamError::Timeout
    } else {
        UpstreamError::Unavailable
    }
}

fn map_upstream_status(status: StatusCode, stage: RequestStage) -> UpstreamError {
    match status {
        StatusCode::UNAUTHORIZED => UpstreamError::InvalidCredentials,
        StatusCode::BAD_REQUEST if matches!(stage, RequestStage::Login) => UpstreamError::Inactive,
        StatusCode::FORBIDDEN => UpstreamError::AccessDenied,
        StatusCode::TOO_MANY_REQUESTS => UpstreamError::RateLimited,
        StatusCode::SERVICE_UNAVAILABLE => UpstreamError::Unavailable,
        StatusCode::GATEWAY_TIMEOUT => UpstreamError::Timeout,
        status if status.is_server_error() => UpstreamError::Unavailable,
        _ => UpstreamError::InvalidResponse,
    }
}

struct SessionEntry {
    access_token: String,
    user_id: i64,
    expires_at_ms: u64,
    expires_at: Instant,
}

#[derive(Default)]
struct SessionRegistry {
    entries: HashMap<String, Arc<SessionEntry>>,
}

impl SessionRegistry {
    fn prune_expired(&mut self, now: Instant) {
        self.entries.retain(|_, entry| entry.expires_at > now);
    }

    fn insert(&mut self, upstream: UpstreamToken, user_id: i64) -> Result<String, ApiError> {
        let now_ms = unix_time_ms();
        let remaining_ms = upstream.expires_at_ms.saturating_sub(now_ms);
        if remaining_ms == 0 {
            return Err(upstream_response_error());
        }
        let now = Instant::now();
        let expires_at = now
            .checked_add(Duration::from_millis(remaining_ms))
            .ok_or_else(upstream_response_error)?;

        self.prune_expired(now);
        if self.entries.len() >= MAX_SESSIONS {
            return Err(ApiError::with_status_and_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "microlab_session_capacity_reached",
                "Fullmag cannot open another MicroLab session right now.",
            ));
        }
        let handle = loop {
            let candidate = Uuid::new_v4().to_string();
            if !self.entries.contains_key(&candidate) {
                break candidate;
            }
        };
        self.entries.insert(
            handle.clone(),
            Arc::new(SessionEntry {
                access_token: upstream.access_token,
                user_id,
                expires_at_ms: upstream.expires_at_ms,
                expires_at,
            }),
        );
        Ok(handle)
    }

    fn session(&mut self, handle: &str) -> Result<Arc<SessionEntry>, ApiError> {
        let entry = self.entries.get(handle).ok_or_else(invalid_session_error)?;
        if entry.expires_at <= Instant::now() || entry.expires_at_ms <= unix_time_ms() {
            self.entries.remove(handle);
            return Err(expired_session_error());
        }
        Ok(Arc::clone(entry))
    }
}

/// Router-scoped service state. Every `build_v2_router` instance owns its own
/// registry and upstream client; no sessions survive a process restart.
struct MicroLabSessions {
    authenticator: Arc<dyn MicroLabAuthenticator>,
    registry: Mutex<SessionRegistry>,
}

impl MicroLabSessions {
    fn new() -> Self {
        Self::with_authenticator(Arc::new(ReqwestMicroLabAuthenticator::new()))
    }

    fn with_authenticator(authenticator: Arc<dyn MicroLabAuthenticator>) -> Self {
        Self {
            authenticator,
            registry: Mutex::default(),
        }
    }

    fn start_expiry_sweeper(sessions: &Arc<Self>) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let sessions = Arc::downgrade(sessions);
        runtime.spawn(async move {
            let period = Duration::from_secs(60);
            let first_tick = tokio::time::Instant::now() + period;
            let mut interval = tokio::time::interval_at(first_tick, period);
            loop {
                interval.tick().await;
                let Some(sessions) = sessions.upgrade() else {
                    break;
                };
                sessions.prune_expired();
            }
        });
    }

    fn prune_expired(&self) {
        if let Ok(mut registry) = self.registry.lock() {
            registry.prune_expired(Instant::now());
        }
    }

    async fn create(&self, cli_token: &str) -> Result<CreateSessionResponse, ApiError> {
        if !is_valid_cli_token(cli_token) {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "microlab_cli_token_format",
                "The MicroLab CLI token must contain 16 to 512 URL-safe characters.",
            ));
        }

        let upstream_token = self
            .authenticator
            .cli_login(cli_token)
            .await
            .map_err(|error| map_auth_error(error, RequestStage::Login))?;
        if upstream_token.expires_at_ms <= unix_time_ms() {
            return Err(upstream_response_error());
        }

        let user = self
            .authenticator
            .current_user(&upstream_token.access_token)
            .await
            .map_err(|error| map_auth_error(error, RequestStage::CurrentUser))?;
        validate_user(&user)?;

        let expires_at_ms = upstream_token.expires_at_ms;
        let username = user.username;
        let user_id = user.id;
        let mut registry = self.registry.lock().map_err(|_| registry_unavailable())?;
        let handle = registry.insert(upstream_token, user_id)?;
        Ok(CreateSessionResponse {
            user_id,
            username,
            expires_at_ms,
            session_handle: handle,
        })
    }

    async fn status(&self, handle: &str) -> Result<SessionStatusResponse, ApiError> {
        let (session, user) = self.revalidate_session(handle).await?;
        Ok(SessionStatusResponse {
            user_id: user.id,
            username: user.username,
            expires_at_ms: session.expires_at_ms,
        })
    }

    async fn revalidate_session(
        &self,
        handle: &str,
    ) -> Result<(Arc<SessionEntry>, MicroLabUser), ApiError> {
        // Release the lock before I/O, then verify the exact same entry is still
        // live before using the reply. Logout can run while /me is in flight.
        let session = self
            .registry
            .lock()
            .map_err(|_| registry_unavailable())?
            .session(handle)?;
        let result = self.authenticator.current_user(&session.access_token).await;
        let mut registry = self.registry.lock().map_err(|_| registry_unavailable())?;
        assert_session_current(&mut registry, handle, &session)?;

        let user = match result {
            Ok(user) => user,
            Err(error) => {
                if matches!(
                    error,
                    UpstreamError::InvalidCredentials
                        | UpstreamError::Inactive
                        | UpstreamError::AccessDenied
                ) {
                    registry.entries.remove(handle);
                }
                return Err(map_auth_error(error, RequestStage::CurrentUser));
            }
        };
        if let Err(error) = validate_user(&user) {
            registry.entries.remove(handle);
            return Err(error);
        }
        if user.id != session.user_id {
            registry.entries.remove(handle);
            return Err(invalid_session_error());
        }
        Ok((session, user))
    }

    fn sign_out(&self, handle: &str) -> Result<(), ApiError> {
        self.registry
            .lock()
            .map_err(|_| registry_unavailable())?
            .entries
            .remove(handle);
        Ok(())
    }
}

fn is_valid_cli_token(token: &str) -> bool {
    (MIN_CLI_TOKEN_BYTES..=MAX_CLI_TOKEN_BYTES).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn assert_session_current(
    registry: &mut SessionRegistry,
    handle: &str,
    expected: &Arc<SessionEntry>,
) -> Result<(), ApiError> {
    let current = registry.session(handle)?;
    if Arc::ptr_eq(expected, &current) {
        Ok(())
    } else {
        Err(invalid_session_error())
    }
}

fn validate_user(user: &MicroLabUser) -> Result<(), ApiError> {
    if user.id <= 0 || user.username.trim().is_empty() || user.username.len() > 256 {
        return Err(upstream_response_error());
    }
    if !user.is_active {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "microlab_user_inactive",
            "The MicroLab account is inactive.",
        ));
    }
    if user.requires_two_fa_setup {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "microlab_two_fa_setup_required",
            "Complete MicroLab two-factor setup before connecting Fullmag.",
        ));
    }
    Ok(())
}

fn map_auth_error(error: UpstreamError, stage: RequestStage) -> ApiError {
    match error {
        UpstreamError::InvalidCredentials if matches!(stage, RequestStage::Login) => {
            ApiError::with_status_and_code(
                StatusCode::UNAUTHORIZED,
                "microlab_cli_token_invalid",
                "The MicroLab CLI token is invalid.",
            )
        }
        UpstreamError::InvalidCredentials => expired_session_error(),
        UpstreamError::Inactive => ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "microlab_user_inactive",
            "The MicroLab account is inactive.",
        ),
        UpstreamError::AccessDenied => ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "microlab_access_denied",
            "MicroLab denied access to this account.",
        ),
        UpstreamError::RateLimited => ApiError::too_many_requests_with_code(
            "microlab_rate_limited",
            "MicroLab temporarily limited authentication attempts.",
        ),
        UpstreamError::Timeout => ApiError::with_status_and_code(
            StatusCode::GATEWAY_TIMEOUT,
            "microlab_upstream_timeout",
            "MicroLab did not respond before the authentication request timed out.",
        ),
        UpstreamError::Unavailable => ApiError::with_status_and_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "microlab_upstream_unavailable",
            "MicroLab authentication is temporarily unavailable.",
        ),
        UpstreamError::InvalidResponse => upstream_response_error(),
        UpstreamError::TooManyRecords => ApiError::with_status_and_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "microlab_workspace_too_large",
            "The MicroLab workspace result exceeds the supported page limit.",
        ),
    }
}

fn invalid_session_error() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::UNAUTHORIZED,
        "microlab_session_invalid",
        "The Fullmag MicroLab session is invalid or has been signed out.",
    )
}

fn expired_session_error() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::UNAUTHORIZED,
        "microlab_session_expired",
        "The Fullmag MicroLab session has expired or is no longer valid.",
    )
}

fn upstream_response_error() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::BAD_GATEWAY,
        "microlab_upstream_invalid_response",
        "MicroLab returned an invalid authentication response.",
    )
}

fn registry_unavailable() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::SERVICE_UNAVAILABLE,
        "microlab_session_registry_unavailable",
        "Fullmag cannot access the MicroLab session registry right now.",
    )
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

fn parse_session_handle(value: &HeaderValue) -> Option<String> {
    let candidate = value.to_str().ok()?;
    let parsed = Uuid::parse_str(candidate).ok()?;
    (parsed.get_version_num() == 4).then(|| parsed.to_string())
}

pub(crate) fn routes<S: Clone + Send + Sync + 'static>() -> (
    axum::routing::MethodRouter<S>,
    axum::routing::MethodRouter<S>,
    axum::routing::MethodRouter<S>,
    axum::routing::MethodRouter<S>,
) {
    let sessions = Arc::new(MicroLabSessions::new());
    MicroLabSessions::start_expiry_sweeper(&sessions);
    (
        routes_with_sessions(sessions.clone()),
        workspace::routes_with_sessions(sessions.clone()),
        queue::routes(sessions.clone(), false),
        queue::routes(sessions, true),
    )
}

fn routes_with_sessions<S: Clone + Send + Sync + 'static>(
    sessions: Arc<MicroLabSessions>,
) -> axum::routing::MethodRouter<S> {
    axum::routing::post(create_session)
        .get(get_session)
        .delete(delete_session)
        .route_layer(axum::extract::DefaultBodyLimit::max(4 * 1024))
        .route_layer(Extension(sessions))
        .route_layer(axum::middleware::from_fn(no_store))
}

async fn create_session(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
    payload: Result<Json<CreateSessionRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, ApiError> {
    use axum::response::IntoResponse;
    let invalid = || {
        ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "microlab_request_invalid",
            "The MicroLab login request is invalid.",
        )
    };
    match payload.map_err(|_| invalid())?.0 {
        CreateSessionRequest::Cli { cli_token } => {
            Ok(Json(sessions.create(&cli_token).await?).into_response())
        }
        CreateSessionRequest::Device { device_login: true } => {
            device::resume(&sessions, &headers).await
        }
        CreateSessionRequest::Device {
            device_login: false,
        } => Err(invalid()),
    }
}

fn session_handle(headers: &HeaderMap) -> Result<String, ApiError> {
    headers
        .get(SESSION_HEADER)
        .and_then(parse_session_handle)
        .ok_or_else(|| {
            ApiError::with_status_and_code(
                StatusCode::UNAUTHORIZED,
                "microlab_session_required",
                "A valid Fullmag MicroLab session handle is required.",
            )
        })
}

async fn get_session(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
) -> Result<Json<SessionStatusResponse>, ApiError> {
    let handle = session_handle(&headers)?;
    sessions.status(&handle).await.map(Json)
}

async fn delete_session(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
) -> Result<Json<SignOutResponse>, ApiError> {
    sessions.sign_out(&session_handle(&headers)?)?;
    Ok(Json(SignOutResponse { signed_out: true }))
}

async fn no_store(request: Request<Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::to_bytes, Router};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;
    use tower::ServiceExt;

    const TEST_CLI_TOKEN: &str = "A_valid_cli_token-123";

    struct MockUpstream {
        expires_at_ms: u64,
        user: MicroLabUser,
        login_error: Option<UpstreamError>,
        calls: AtomicUsize,
        me_gate: Option<Arc<MeGate>>,
    }

    struct MeGate {
        started: Notify,
        continue_request: Notify,
    }

    impl MockUpstream {
        fn active(expires_at_ms: u64) -> Self {
            Self {
                expires_at_ms,
                user: MicroLabUser {
                    id: 17,
                    username: "researcher".to_string(),
                    is_active: true,
                    requires_two_fa_setup: false,
                },
                login_error: None,
                calls: AtomicUsize::new(0),
                me_gate: None,
            }
        }
    }

    impl MicroLabAuthenticator for MockUpstream {
        fn cli_login<'a>(
            &'a self,
            _cli_token: &'a str,
        ) -> BoxFuture<'a, Result<UpstreamToken, UpstreamError>> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                if let Some(error) = self.login_error {
                    return Err(error);
                }
                Ok(UpstreamToken {
                    access_token: "mock-upstream-access-token".to_string(),
                    expires_at_ms: self.expires_at_ms,
                })
            })
        }

        fn current_user<'a>(
            &'a self,
            _access_token: &'a str,
        ) -> BoxFuture<'a, Result<MicroLabUser, UpstreamError>> {
            Box::pin(async move {
                let call_number = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
                if call_number > 2 {
                    if let Some(gate) = &self.me_gate {
                        gate.started.notify_one();
                        gate.continue_request.notified().await;
                    }
                }
                Ok(self.user.clone())
            })
        }

        fn active_jobs_page<'a>(
            &'a self,
            _access_token: &'a str,
            _skip: usize,
            _limit: usize,
        ) -> BoxFuture<'a, Result<workspace::ActiveJobsPage, UpstreamError>> {
            Box::pin(async { Err(UpstreamError::InvalidResponse) })
        }

        fn active_tasks_page<'a>(
            &'a self,
            _access_token: &'a str,
            _page: usize,
            _page_size: usize,
        ) -> BoxFuture<'a, Result<workspace::ActiveTasksPage, UpstreamError>> {
            Box::pin(async { Err(UpstreamError::InvalidResponse) })
        }
    }

    fn service(upstream: MockUpstream) -> MicroLabSessions {
        MicroLabSessions::with_authenticator(Arc::new(upstream))
    }

    fn future_expiry_ms() -> u64 {
        unix_time_ms() + 60_000
    }

    #[test]
    fn cli_token_validation_is_strict_and_does_not_echo_input() {
        assert!(is_valid_cli_token(TEST_CLI_TOKEN));
        assert!(!is_valid_cli_token("short"));
        assert!(!is_valid_cli_token("not-a-token-with-a-space "));
    }

    #[tokio::test]
    async fn device_login_is_bound_to_the_local_ui_and_cannot_replay_logout() {
        let sessions = service(MockUpstream::active(future_expiry_ms()));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();
        let grant = || {
            Some(device::Grant {
                handle: login.session_handle.clone(),
                port: 3281,
            })
        };
        let mut headers = HeaderMap::new();
        for (origin, site) in [
            ("http://127.0.0.1:3282", "same-origin"),
            ("http://127.0.0.1:3281", "same-site"),
            ("https://untrusted.invalid", "same-origin"),
            ("null", "cross-site"),
        ] {
            headers.insert(header::ORIGIN, HeaderValue::from_static(origin));
            headers.insert("sec-fetch-site", HeaderValue::from_static(site));
            let response = device::restore(&sessions, &headers, grant()).await.unwrap();
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
        }
        headers.clear();
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:3281"),
        );
        assert_eq!(
            device::restore(&sessions, &headers, grant())
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );
        headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        let response = device::restore(&sessions, &headers, grant()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 2048).await.unwrap();
        let login_doc: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(login_doc["session_handle"], login.session_handle);
        assert!(login_doc.get("access_token").is_none());
        sessions.sign_out(&login.session_handle).unwrap();
        assert_eq!(
            device::restore(&sessions, &headers, grant())
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );
    }

    #[tokio::test]
    async fn rejects_ambiguous_device_login_and_returns_no_content_when_unenrolled() {
        const PATH: &str = "/v2/platform/microlab/session";
        let sessions = Arc::new(service(MockUpstream::active(future_expiry_ms())));
        let app = Router::new().route(PATH, routes_with_sessions(sessions));
        for (data, expected) in [
            (
                serde_json::json!({"device_login": true}),
                StatusCode::NO_CONTENT,
            ),
            (
                serde_json::json!({"device_login": false}),
                StatusCode::BAD_REQUEST,
            ),
            (
                serde_json::json!({"device_login": true, "cli_token": TEST_CLI_TOKEN}),
                StatusCode::BAD_REQUEST,
            ),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::post(PATH)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(data.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), expected);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        }
    }

    #[tokio::test]
    async fn malformed_token_is_rejected_without_upstream_call_or_echo() {
        let upstream = Arc::new(MockUpstream::active(future_expiry_ms()));
        let sessions = MicroLabSessions::with_authenticator(upstream.clone());
        let malformed = "not-a-token-with-a-space ";
        let error = sessions
            .create(malformed)
            .await
            .err()
            .expect("malformed CLI token should be rejected");
        assert_eq!(error.status, StatusCode::BAD_REQUEST);
        assert_eq!(error.code.as_deref(), Some("microlab_cli_token_format"));
        assert!(!error.message.contains(malformed));
        assert_eq!(upstream.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn malformed_json_rejection_is_redacted_and_never_cacheable() {
        let upstream = Arc::new(MockUpstream::active(future_expiry_ms()));
        let sessions = Arc::new(MicroLabSessions::with_authenticator(upstream.clone()));
        let secret = "cli_secret_value_never_returned";
        let app = Router::new().route(
            "/v2/platform/microlab/session",
            routes_with_sessions(sessions),
        );
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/platform/microlab/session")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(format!(
                        "{{\"cli_token\":\"{secret}\",\"unexpected\":\"value\"}}"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body = to_bytes(response.into_body(), 1024).await.unwrap();
        let body = String::from_utf8(body.to_vec()).unwrap();
        assert!(!body.contains(secret));
        assert_eq!(upstream.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn expired_upstream_login_is_rejected_without_creating_a_session() {
        let sessions = service(MockUpstream::active(unix_time_ms().saturating_sub(1)));
        let error = sessions
            .create(TEST_CLI_TOKEN)
            .await
            .err()
            .expect("expired upstream token should be rejected");
        assert_eq!(error.status, StatusCode::BAD_GATEWAY);
        assert_eq!(
            error.code.as_deref(),
            Some("microlab_upstream_invalid_response")
        );
        assert!(sessions.registry.lock().unwrap().entries.is_empty());
    }

    #[tokio::test]
    async fn invalid_upstream_cli_token_maps_to_a_redacted_401() {
        let mut upstream = MockUpstream::active(future_expiry_ms());
        upstream.login_error = Some(UpstreamError::InvalidCredentials);
        let error = service(upstream)
            .create(TEST_CLI_TOKEN)
            .await
            .err()
            .expect("invalid upstream CLI token should be rejected");
        assert_eq!(error.status, StatusCode::UNAUTHORIZED);
        assert_eq!(error.code.as_deref(), Some("microlab_cli_token_invalid"));
        assert!(!error.message.contains(TEST_CLI_TOKEN));
    }

    #[tokio::test]
    async fn expired_local_session_is_removed_on_status_read() {
        let sessions = service(MockUpstream::active(future_expiry_ms()));
        let handle = Uuid::new_v4().to_string();
        {
            let mut registry = sessions.registry.lock().unwrap();
            registry.entries.insert(
                handle.clone(),
                Arc::new(SessionEntry {
                    access_token: "expired-mock-token".to_string(),
                    user_id: 17,
                    expires_at_ms: unix_time_ms().saturating_sub(1),
                    expires_at: Instant::now() - Duration::from_secs(1),
                }),
            );
        }

        let error = sessions
            .status(&handle)
            .await
            .err()
            .expect("expired session must be rejected");
        assert_eq!(error.status, StatusCode::UNAUTHORIZED);
        assert_eq!(error.code.as_deref(), Some("microlab_session_expired"));
        assert!(sessions.registry.lock().unwrap().entries.is_empty());
    }

    #[tokio::test]
    async fn session_route_keeps_credentials_out_of_status_and_deletes_only_one_login() {
        const PATH: &str = "/v2/platform/microlab/session";
        let sessions = Arc::new(service(MockUpstream::active(future_expiry_ms())));
        let app = Router::new().route(PATH, routes_with_sessions(sessions));

        let mut handles = Vec::new();
        for _ in 0..2 {
            let response = app
                .clone()
                .oneshot(
                    Request::post(PATH)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(
                            serde_json::json!({"cli_token": TEST_CLI_TOKEN}).to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            let body = to_bytes(response.into_body(), 2048).await.unwrap();
            let text = std::str::from_utf8(&body).unwrap();
            assert!(!text.contains(TEST_CLI_TOKEN));
            assert!(!text.contains("mock-upstream-access-token"));
            let login: serde_json::Value = serde_json::from_slice(&body).unwrap();
            handles.push(login["session_handle"].as_str().unwrap().to_owned());
        }
        assert_ne!(handles[0], handles[1]);
        for (method, handle, expected) in [
            ("GET", "", StatusCode::UNAUTHORIZED),
            ("GET", handles[0].as_str(), StatusCode::OK),
            ("DELETE", handles[0].as_str(), StatusCode::OK),
            ("DELETE", handles[0].as_str(), StatusCode::OK),
            ("GET", handles[0].as_str(), StatusCode::UNAUTHORIZED),
            ("GET", handles[1].as_str(), StatusCode::OK),
        ] {
            let request = Request::builder()
                .method(method)
                .uri(PATH)
                .header(SESSION_HEADER, handle)
                .body(Body::empty())
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), expected);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            let body = to_bytes(response.into_body(), 2048).await.unwrap();
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            for key in ["session_handle", "access_token", "cli_token"] {
                assert!(json.get(key).is_none());
            }
            if method == "GET" && expected == StatusCode::OK {
                assert_eq!(json["username"], "researcher");
            }
        }
    }

    #[tokio::test]
    async fn mocked_login_status_and_logout_keep_upstream_token_private() {
        let sessions = service(MockUpstream::active(future_expiry_ms()));
        let created = sessions.create(TEST_CLI_TOKEN).await.unwrap();
        let parsed_handle = Uuid::parse_str(&created.session_handle).unwrap();
        assert_eq!(parsed_handle.get_version_num(), 4);
        assert_eq!(created.user_id, 17);
        assert_eq!(created.username, "researcher");
        let json = serde_json::to_string(&created).unwrap();
        assert!(!json.contains("mock-upstream-access-token"));

        let status = sessions.status(&created.session_handle).await.unwrap();
        assert_eq!(status.user_id, created.user_id);
        assert_eq!(status.username, created.username);
        assert_eq!(status.expires_at_ms, created.expires_at_ms);

        sessions.sign_out(&created.session_handle).unwrap();
        sessions.sign_out(&created.session_handle).unwrap();
        let error = sessions.status(&created.session_handle).await.unwrap_err();
        assert_eq!(error.status, StatusCode::UNAUTHORIZED);
        assert_eq!(error.code.as_deref(), Some("microlab_session_invalid"));
    }

    #[tokio::test]
    async fn logout_invalidates_an_inflight_status_recheck() {
        let gate = Arc::new(MeGate {
            started: Notify::new(),
            continue_request: Notify::new(),
        });
        let mut upstream = MockUpstream::active(future_expiry_ms());
        upstream.me_gate = Some(gate.clone());
        let sessions = Arc::new(service(upstream));
        let created = sessions.create(TEST_CLI_TOKEN).await.unwrap();

        let in_flight = {
            let sessions = sessions.clone();
            let handle = created.session_handle.clone();
            tokio::spawn(async move { sessions.status(&handle).await })
        };
        tokio::time::timeout(Duration::from_secs(5), gate.started.notified())
            .await
            .expect("status recheck did not reach MicroLab");
        sessions.sign_out(&created.session_handle).unwrap();
        gate.continue_request.notify_one();

        let error = in_flight.await.unwrap().unwrap_err();
        assert_eq!(error.status, StatusCode::UNAUTHORIZED);
        assert_eq!(error.code.as_deref(), Some("microlab_session_invalid"));
    }

    #[tokio::test]
    async fn inactive_or_two_fa_setup_users_are_rejected() {
        let mut inactive = MockUpstream::active(future_expiry_ms());
        inactive.user.is_active = false;
        let error = service(inactive)
            .create(TEST_CLI_TOKEN)
            .await
            .err()
            .expect("inactive account should be rejected");
        assert_eq!(error.status, StatusCode::FORBIDDEN);
        assert_eq!(error.code.as_deref(), Some("microlab_user_inactive"));

        let mut setup_required = MockUpstream::active(future_expiry_ms());
        setup_required.user.requires_two_fa_setup = true;
        let error = service(setup_required)
            .create(TEST_CLI_TOKEN)
            .await
            .err()
            .expect("account requiring two-factor setup should be rejected");
        assert_eq!(error.status, StatusCode::FORBIDDEN);
        assert_eq!(
            error.code.as_deref(),
            Some("microlab_two_fa_setup_required")
        );
    }
}
