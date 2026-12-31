//! Fullmag-local MicroLab authentication sessions.
//!
//! The user's CLI token is sent only to MicroLab's fixed HTTPS login endpoint. The
//! resulting MicroLab access token stays in this router's bounded memory registry;
//! clients receive only a random Fullmag session handle.

use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering as AtomicOrdering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    body::Body,
    extract::{Extension, Query},
    http::{header, HeaderMap, HeaderValue, Request, StatusCode},
    middleware::Next,
    response::Response,
    Json,
};
use fullmag_session::result_access;
use reqwest::redirect::Policy;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::ApiError;

mod device;
mod local_pool;
mod profile;
pub mod pools;
pub mod queue;
mod remote_engine;
mod runners;
pub(crate) use runners::RunnerApi;
pub mod study_dag_orchestrator;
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

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum CreateSessionRequest {
    Cli {
        cli_token: String,
        #[serde(default)]
        remember_on_host: Option<bool>,
    },
    Device {
        device_login: bool,
        #[serde(default)]
        explicit: Option<bool>,
    },
}

#[derive(Serialize)]
struct CreateSessionResponse {
    user_id: i64,
    username: String,
    expires_at_ms: u64,
    session_handle: String,
    host_token_saved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile_revision: Option<String>,
}

#[derive(Debug, Serialize)]
struct SessionStatusResponse {
    user_id: i64,
    username: String,
    expires_at_ms: u64,
    host_token_saved: bool,
}

#[derive(Default, Deserialize)]
struct DeleteSessionQuery {
    #[serde(default)]
    forget_host: bool,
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

    fn inactive_jobs_page<'a>(
        &'a self,
        _access_token: &'a str,
        _skip: usize,
        _limit: usize,
    ) -> BoxFuture<'a, Result<workspace::ActiveJobsPage, UpstreamError>> {
        Box::pin(async { Err(UpstreamError::Unavailable) })
    }

    fn inactive_tasks_page<'a>(
        &'a self,
        _access_token: &'a str,
        _page: usize,
        _page_size: usize,
    ) -> BoxFuture<'a, Result<workspace::ActiveTasksPage, UpstreamError>> {
        Box::pin(async { Err(UpstreamError::Unavailable) })
    }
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

    fn inactive_jobs_page<'a>(
        &'a self,
        access_token: &'a str,
        skip: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<workspace::ActiveJobsPage, UpstreamError>> {
        Box::pin(async move {
            workspace::fetch_inactive_jobs_page(self.client()?, access_token, skip, limit).await
        })
    }

    fn inactive_tasks_page<'a>(
        &'a self,
        access_token: &'a str,
        page: usize,
        page_size: usize,
    ) -> BoxFuture<'a, Result<workspace::ActiveTasksPage, UpstreamError>> {
        Box::pin(async move {
            workspace::fetch_inactive_tasks_page(self.client()?, access_token, page, page_size)
                .await
        })
    }
}

#[derive(Clone, Copy)]
enum RequestStage {
    Login,
    CurrentUser,
    ActiveJobs,
    ActiveTasks,
    History,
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
    profile_revision: Option<String>,
    auth_revision: Option<String>,
    host_token_saved: bool,
}

#[derive(Default)]
struct SessionRegistry {
    entries: HashMap<String, Arc<SessionEntry>>,
    pending: usize,
}

impl SessionRegistry {
    fn prune_expired(&mut self, now: Instant) {
        self.entries.retain(|_, entry| entry.expires_at > now);
    }

    fn insert_reserved(
        &mut self,
        upstream: UpstreamToken,
        user_id: i64,
        profile_revision: Option<String>,
        auth_revision: Option<String>,
        host_token_saved: bool,
    ) -> Result<String, ApiError> {
        let now_ms = unix_time_ms();
        let remaining_ms = upstream.expires_at_ms.saturating_sub(now_ms);
        if remaining_ms == 0 {
            return Err(upstream_response_error());
        }
        let now = Instant::now();
        let expires_at = now
            .checked_add(Duration::from_millis(remaining_ms))
            .ok_or_else(upstream_response_error)?;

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
                profile_revision,
                auth_revision,
                host_token_saved,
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

/// Reserve capacity before the profile bridge changes a saved login. No handle
/// is visible and no registry lock is held during the asynchronous exchange.
struct PendingSession<'a> {
    registry: &'a Mutex<SessionRegistry>,
    identity: Option<(UpstreamToken, MicroLabUser)>,
}

impl PendingSession<'_> {
    fn publish(
        mut self,
        profile_revision: Option<String>,
        auth_revision: Option<String>,
        host_token_saved: bool,
    ) -> Result<CreateSessionResponse, ApiError> {
        let mut registry = self.registry.lock().map_err(|_| registry_unavailable())?;
        let (upstream_token, user) = self.identity.take().ok_or_else(registry_unavailable)?;
        registry.pending -= 1;
        let expires_at_ms = upstream_token.expires_at_ms;
        let username = user.username;
        let user_id = user.id;
        let handle = registry.insert_reserved(
            upstream_token, user_id, profile_revision.clone(), auth_revision, host_token_saved,
        )?;
        Ok(CreateSessionResponse {
            user_id,
            username,
            expires_at_ms,
            session_handle: handle,
            host_token_saved,
            profile_revision,
        })
    }
}

impl Drop for PendingSession<'_> {
    fn drop(&mut self) {
        // A failed bridge exchange or cancelled request never reaches publish.
        if self.identity.is_some() {
            if let Ok(mut registry) = self.registry.lock() {
                registry.pending -= 1;
            }
        }
    }
}

/// Router-scoped service state. Every `build_v2_router` instance owns its own
/// registry and upstream client; no in-memory sessions survive a process restart,
/// though local loopback deployments may resume via the encrypted host vault.
struct MicroLabSessions {
    authenticator: Arc<dyn MicroLabAuthenticator>,
    registry: Mutex<SessionRegistry>,
    vault: device::HostVault,
    device_signed_out: AtomicBool,
    history_cache: Mutex<HashMap<i64, workspace::CachedHistory>>,
}

impl MicroLabSessions {
    fn new() -> Self {
        Self::with_authenticator_and_vault(
            Arc::new(ReqwestMicroLabAuthenticator::new()),
            device::HostVault::from_env(),
        )
    }

    fn with_authenticator_and_vault(
        authenticator: Arc<dyn MicroLabAuthenticator>,
        vault: device::HostVault,
    ) -> Self {
        Self {
            authenticator,
            registry: Mutex::default(),
            vault,
            device_signed_out: AtomicBool::new(false),
            history_cache: Mutex::default(),
        }
    }

    #[cfg(test)]
    fn with_authenticator(authenticator: Arc<dyn MicroLabAuthenticator>) -> Self {
        Self::with_authenticator_and_vault(
            authenticator,
            device::HostVault::for_tests(None, None, true),
        )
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
        let now = Instant::now();
        if let Ok(mut registry) = self.registry.lock() {
            registry.prune_expired(now);
        }
        if let Ok(mut cache) = self.history_cache.lock() {
            cache.retain(|_, entry| entry.expires_at > now);
        }
    }

    fn is_device_signed_out(&self) -> bool {
        self.device_signed_out.load(AtomicOrdering::SeqCst)
    }

    fn set_device_signed_out(&self, signed_out: bool) {
        self.device_signed_out
            .store(signed_out, AtomicOrdering::SeqCst);
    }

    fn can_manage_host_vault(&self, headers: &HeaderMap) -> bool {
        self.vault.is_local_mode() && device::loopback_origin_port(headers).is_some()
    }

    fn has_live_handle(&self, handle: &str) -> bool {
        let Ok(mut registry) = self.registry.lock() else {
            return false;
        };
        registry.session(handle).is_ok()
    }

    fn device_status(&self, headers: &HeaderMap) -> device::DeviceStatusResponse {
        if !self.vault.is_local_mode() {
            return device::DeviceStatusResponse {
                available: false,
                host_token_saved: false,
                can_resume: false,
                preferences: None,
            };
        }
        let Some(origin_port) = device::allowed_status_read(headers) else {
            return device::DeviceStatusResponse {
                available: false,
                host_token_saved: false,
                can_resume: false,
                preferences: None,
            };
        };
        let host_token_saved = self.vault.has_saved_token();
        let shm_resumable = !self.is_device_signed_out()
            && origin_port > 0
            && self
                .vault
                .read_shm_grant()
                .is_some_and(|grant| grant.port == origin_port && self.has_live_handle(&grant.handle));
        device::DeviceStatusResponse {
            available: true,
            host_token_saved,
            can_resume: host_token_saved || shm_resumable,
            preferences: None,
        }
    }

    fn forget_host_device(&self) {
        self.set_device_signed_out(true);
        self.vault.forget_token();
    }

    fn invalidate_history_cache(&self, user_id: i64) {
        if let Ok(mut cache) = self.history_cache.lock() {
            cache.remove(&user_id);
        }
    }

    async fn create(&self, cli_token: &str) -> Result<CreateSessionResponse, ApiError> {
        let (upstream_token, user) = self.authenticate(cli_token).await?;
        // A new CLI login must not inherit the previous account's saved state.
        self.register(upstream_token, user, None, None, false)
    }

    async fn authenticate(&self, cli_token: &str) -> Result<(UpstreamToken, MicroLabUser), ApiError> {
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

        Ok((upstream_token, user))
    }

    fn register(
        &self,
        upstream_token: UpstreamToken,
        user: MicroLabUser,
        profile_revision: Option<String>,
        auth_revision: Option<String>,
        host_token_saved: bool,
    ) -> Result<CreateSessionResponse, ApiError> {
        self.reserve_session(upstream_token, user)?
            .publish(profile_revision, auth_revision, host_token_saved)
    }

    fn reserve_session(
        &self,
        upstream: UpstreamToken,
        user: MicroLabUser,
    ) -> Result<PendingSession<'_>, ApiError> {
        if upstream.expires_at_ms <= unix_time_ms() {
            return Err(upstream_response_error());
        }
        let mut registry = self.registry.lock().map_err(|_| registry_unavailable())?;
        registry.prune_expired(Instant::now());
        if registry.entries.len() + registry.pending >= MAX_SESSIONS {
            return Err(ApiError::with_status_and_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "microlab_session_capacity_reached",
                "Fullmag cannot open another MicroLab session right now.",
            ));
        }
        registry.pending += 1;
        Ok(PendingSession { registry: &self.registry, identity: Some((upstream, user)) })
    }

    fn profile_revision(&self, handle: &str) -> Result<Option<String>, ApiError> {
        self.registry
            .lock()
            .map_err(|_| registry_unavailable())?
            .session(handle)
            .map(|session| session.profile_revision.clone())
    }

    fn auth_revision(&self, handle: &str) -> Result<Option<String>, ApiError> {
        let mut registry = self.registry.lock().map_err(|_| registry_unavailable())?;
        match registry.session(handle) {
            Ok(session) => Ok(session.auth_revision.clone()),
            // Only a missing or expired in-memory handle is a cache miss. The
            // profile and upstream still have to authorize a fresh exchange.
            Err(error) if error.status == StatusCode::UNAUTHORIZED => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn can_refresh_session(&self, session: &SessionEntry) -> bool {
        session.host_token_saved && (session.auth_revision.is_some() || self.vault.has_saved_token())
    }

    async fn status(&self, handle: &str) -> Result<SessionStatusResponse, ApiError> {
        let (session, user) = self.revalidate_session(handle).await?;
        Ok(SessionStatusResponse {
            user_id: user.id,
            username: user.username,
            expires_at_ms: session.expires_at_ms,
            host_token_saved: self.can_refresh_session(&session),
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
        if let Some(revision) = session.auth_revision.as_deref() {
            profile::validate(self, handle, revision).await?;
        }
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

    /// Silently refreshes the MicroLab JWT for long-running multi-day reservations
    /// when the current token is within 10 minutes of expiry and a local host CLI
    /// token is stored in the encrypted vault.
    pub(super) async fn ensure_fresh_access_token(
        &self,
        handle: &str,
        _current_token: &str,
    ) -> Result<String, ApiError> {
        const REFRESH_WINDOW_MS: u64 = 10 * 60 * 1000;
        let existing = self.registry.lock().map_err(|_| registry_unavailable())?.session(handle)?;
        if let Some(revision) = existing.auth_revision.as_deref() {
            profile::validate(self, handle, revision).await?;
        }
        let current = || -> Result<Arc<SessionEntry>, ApiError> {
            let session = self.registry.lock().map_err(|_| registry_unavailable())?.session(handle)?;
            if session.user_id != existing.user_id || session.auth_revision != existing.auth_revision {
                return Err(invalid_session_error());
            }
            Ok(session)
        };
        if existing.expires_at_ms > unix_time_ms().saturating_add(REFRESH_WINDOW_MS) {
            return Ok(current()?.access_token.clone());
        }
        let cli_token = if let Some(revision) = existing.auth_revision.as_deref() {
            profile::renewal_token(self, handle, revision).await?
        } else if !self.is_device_signed_out()
            && self.vault.read_shm_grant().is_some_and(|grant| grant.handle == handle)
        {
            self.vault.load_token()
        } else {
            None
        };
        let Some(cli_token) = cli_token else {
            return Ok(current()?.access_token.clone());
        };
        let (upstream, user) = self.authenticate(&cli_token).await?;
        if existing.user_id != user.id {
            return Err(invalid_session_error());
        }
        if let Some(revision) = existing.auth_revision.as_deref() {
            profile::validate(self, handle, revision).await?;
        }
        let mut registry = self.registry.lock().map_err(|_| registry_unavailable())?;
        let latest = registry.session(handle)?;
        if !Arc::ptr_eq(&existing, &latest) {
            // Another shard may have renewed this handle while authentication was in flight.
            if latest.user_id == existing.user_id && latest.auth_revision == existing.auth_revision {
                return Ok(latest.access_token.clone());
            }
            return Err(invalid_session_error());
        }
        let remaining_ms = upstream.expires_at_ms.checked_sub(unix_time_ms()).ok_or_else(expired_session_error)?;
        let expires_at = Instant::now().checked_add(Duration::from_millis(remaining_ms))
            .ok_or_else(upstream_response_error)?;
        registry.entries.insert(handle.to_owned(), Arc::new(SessionEntry {
            access_token: upstream.access_token.clone(),
            user_id: existing.user_id,
            expires_at_ms: upstream.expires_at_ms,
            expires_at,
            profile_revision: existing.profile_revision.clone(),
            auth_revision: existing.auth_revision.clone(),
            host_token_saved: existing.host_token_saved,
        }));
        Ok(upstream.access_token)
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

#[derive(Clone)]
pub(crate) struct SessionCleanup(Arc<remote_engine::HybridEngineCoordinator>);

pub(crate) async fn detach_after_delete(
    axum::extract::State(cleanup): axum::extract::State<SessionCleanup>,
    axum::extract::Path(id): axum::extract::Path<String>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let response = next.run(request).await;
    if response.status().is_success() {
        // Only explicit deletion detaches a session. Closing the window or
        // losing the network leaves the allocation and all accepted work alive.
        tokio::spawn(async move { cleanup.0.close_binding(&id).await; });
    }
    response
}

pub(crate) struct MicroLabRoutes<S> {
    pub(crate) cleanup: SessionCleanup,
    pub(crate) runners: axum::Router<S>,
    pub(crate) session: axum::routing::MethodRouter<S>,
    pub(crate) device: axum::routing::MethodRouter<S>,
    pub(crate) workspace: axum::routing::MethodRouter<S>,
    pub(crate) queue: axum::routing::MethodRouter<S>,
    pub(crate) chunk: axum::routing::MethodRouter<S>,
    pub(crate) pools: axum::routing::MethodRouter<S>,
    pub(crate) pool_detail: axum::routing::MethodRouter<S>,
    pub(crate) pool_control: axum::routing::MethodRouter<S>,
    pub(crate) remote_engine_catalog: axum::routing::MethodRouter<S>,
    pub(crate) remote_engine_state: axum::routing::MethodRouter<S>,
    pub(crate) remote_engine_policy: axum::routing::MethodRouter<S>,
    pub(crate) remote_engine_reservations: axum::routing::MethodRouter<S>,
    pub(crate) remote_engine_reservation_control: axum::routing::MethodRouter<S>,
    pub(crate) remote_engine_plan: axum::routing::MethodRouter<S>,
    pub(crate) remote_engine_runs: axum::routing::MethodRouter<S>,
    pub(crate) remote_engine_run_detail: axum::routing::MethodRouter<S>,
    pub(crate) remote_engine_run_control: axum::routing::MethodRouter<S>,
}

pub(crate) fn routes<
    S: remote_engine::EngineHost + study_dag_orchestrator::StudySweepHost,
>() -> MicroLabRoutes<S> {
    let sessions = Arc::new(MicroLabSessions::new());
    MicroLabSessions::start_expiry_sweeper(&sessions);
    let pool_manager = Arc::new(pools::PoolManager::new(sessions.clone()));
    let (pools, pool_detail, pool_control) = pools::routes(pool_manager.clone());
    let study_orchestrator = Arc::new(study_dag_orchestrator::StudyDagOrchestrator::persistent(
        pool_manager,
    ));
    let sub_routers = runners::routes(sessions.clone())
        .merge(study_dag_orchestrator::router(study_orchestrator));
    let remote_coordinator = Arc::new(remote_engine::HybridEngineCoordinator::new(sessions.clone()));
    let remote = remote_engine::routes(remote_coordinator.clone());
    MicroLabRoutes {
        cleanup: SessionCleanup(remote_coordinator),
        session: routes_with_sessions(sessions.clone()),
        device: device::routes_with_sessions(sessions.clone()),
        workspace: workspace::routes_with_sessions(sessions.clone()),
        queue: queue::routes(sessions.clone(), false),
        runners: sub_routers,
        chunk: queue::routes(sessions, true),
        pools,
        pool_detail,
        pool_control,
        remote_engine_catalog: remote.catalog,
        remote_engine_state: remote.state,
        remote_engine_policy: remote.policy,
        remote_engine_reservations: remote.reservations,
        remote_engine_reservation_control: remote.reservation_control,
        remote_engine_plan: remote.plan,
        remote_engine_runs: remote.runs,
        remote_engine_run_detail: remote.run_detail,
        remote_engine_run_control: remote.run_control,
    }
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
        CreateSessionRequest::Cli {
            cli_token,
            remember_on_host,
        } => {
            if !is_valid_cli_token(&cli_token) {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "microlab_cli_token_format",
                    "The MicroLab CLI token must contain 16 to 512 URL-safe characters.",
                ));
            }
            let remember = remember_on_host == Some(true);
            if !sessions.can_manage_host_vault(&headers) {
                if remember || sessions.vault.profile_path().is_some() {
                    return Err(device::vault_unavailable_error());
                }
                // API clients without a trusted UI origin cannot inspect local saved access.
                return Ok(Json(sessions.create(&cli_token).await?).into_response());
            }
            if let Some(path) = sessions.vault.profile_path() {
                return Ok(Json(
                    profile::login(
                        &sessions,
                        path,
                        &headers,
                        &cli_token,
                        remember,
                    )
                    .await?,
                )
                .into_response());
            }
            if !remember && sessions.vault.has_saved_token() {
                return Err(profile::saved_login_conflict());
            }
            let (upstream, user) = sessions.authenticate(&cli_token).await?;
            // Another tab can save a login while authentication is in flight.
            // A temporary session never writes to the vault or the resume grant.
            if !remember {
                if sessions.vault.has_saved_token() {
                    return Err(profile::saved_login_conflict());
                }
                return Ok(Json(sessions.register(upstream, user, None, None, false)?).into_response());
            }
            let created = sessions.register(upstream, user, None, None, true)?;
            if let Err(error) = sessions.vault.save_token(&cli_token) {
                sessions.sign_out(&created.session_handle)?;
                return Err(error);
            }
            sessions.set_device_signed_out(false);
            if let Some(port) = device::loopback_origin_port(&headers) {
                sessions.vault.write_shm_grant(port, &created.session_handle);
            }
            Ok(Json(created).into_response())
        }
        CreateSessionRequest::Device {
            device_login: true,
            explicit,
        } => device::resume(&sessions, &headers, explicit.unwrap_or(false)).await,
        CreateSessionRequest::Device {
            device_login: false,
            ..
        } => Err(invalid()),
    }
}

fn session_handle_required_error() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::UNAUTHORIZED,
        "microlab_session_required",
        "A valid Fullmag MicroLab session handle is required.",
    )
}

fn session_handle(headers: &HeaderMap) -> Result<String, ApiError> {
    headers
        .get(SESSION_HEADER)
        .and_then(parse_session_handle)
        .ok_or_else(session_handle_required_error)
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
    Query(query): Query<DeleteSessionQuery>,
) -> Result<StatusCode, ApiError> {
    if let Some(raw_header) = headers.get(SESSION_HEADER) {
        let handle = parse_session_handle(raw_header).ok_or_else(session_handle_required_error)?;
        sessions.sign_out(&handle)?;
        sessions.vault.clear_shm_grant_if_handle(&handle);
        if let Some(path) = sessions.vault.profile_path() {
            profile::logout(path, &headers, query.forget_host, None).await?;
            sessions.set_device_signed_out(true);
        } else {
            sessions.set_device_signed_out(true);
        }
        if query.forget_host {
            if !sessions.can_manage_host_vault(&headers) {
                return Err(device::vault_unavailable_error());
            }
            sessions.forget_host_device();
        }
        return Ok(StatusCode::NO_CONTENT);
    }

    if query.forget_host {
        if !sessions.can_manage_host_vault(&headers) {
            return Err(device::vault_unavailable_error());
        }
        if let Some(path) = sessions.vault.profile_path() {
            profile::logout(path, &headers, true, None).await?;
        }
        sessions.forget_host_device();
        return Ok(StatusCode::NO_CONTENT);
    }

    Err(session_handle_required_error())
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
                    profile_revision: None,
                    auth_revision: None,
                    host_token_saved: false,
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
            ("DELETE", handles[0].as_str(), StatusCode::NO_CONTENT),
            ("DELETE", handles[0].as_str(), StatusCode::NO_CONTENT),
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
            if expected == StatusCode::NO_CONTENT {
                assert!(body.is_empty());
            } else {
                let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
                for key in ["session_handle", "access_token", "cli_token"] {
                    assert!(json.get(key).is_none());
                }
                if method == "GET" && expected == StatusCode::OK {
                    assert_eq!(json["username"], "researcher");
                    assert_eq!(json["host_token_saved"], false);
                }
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
    async fn engine_refresh_cannot_revive_a_signed_out_handle() {
        let sessions = service(MockUpstream::active(future_expiry_ms()));
        let created = sessions.create(TEST_CLI_TOKEN).await.unwrap();
        sessions.sign_out(&created.session_handle).unwrap();
        assert!(sessions.ensure_fresh_access_token(&created.session_handle, "previous").await.is_err());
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

    #[cfg(unix)]
    #[tokio::test]
    async fn shared_profile_restores_only_on_loopback_and_invalidates_other_builds() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let profile_path = dir.path().join("fullmag-profile.sock");
        let listener = UnixListener::bind(&profile_path).unwrap();
        let vault = device::HostVault::for_profile_tests(profile_path.clone(), true);
        let sessions = Arc::new(MicroLabSessions::with_authenticator_and_vault(
            Arc::new(MockUpstream::active(future_expiry_ms())), vault,
        ));
        let worker = tokio::spawn(async move {
            let operations = ["status", "load", "status", "status", "status", "signout", "status"];
            let mut internal_status = 0;
            for op in operations {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let request: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["op"], op);
                let mut reply = serde_json::json!({
                    "enabled": true, "remember": true, "saved": true, "signed_out": false,
                    "auto_sign_in": true, "revision": "a".repeat(32),
                    "auth_revision": "c".repeat(32),
                });
                if op == "load" {
                    reply["token"] = serde_json::json!(TEST_CLI_TOKEN);
                }
                if request["port"].is_null() {
                    match internal_status {
                        0 => {
                            // Disabling in another build pauses access without logging out.
                            reply["enabled"] = serde_json::json!(false);
                            reply["revision"] = serde_json::json!("b".repeat(32));
                        }
                        1 => {
                            // Re-enabling retains the same authentication generation.
                            reply["revision"] = serde_json::json!("d".repeat(32));
                        }
                        _ => {
                            // Explicit sign out changes the generation for all builds.
                            reply["revision"] = serde_json::json!("e".repeat(32));
                            reply["auth_revision"] = serde_json::json!("f".repeat(32));
                        }
                    }
                    internal_status += 1;
                } else {
                    assert_eq!(request["port"], 3281);
                }
                reader.get_mut().write_all(reply.to_string().as_bytes()).await.unwrap();
            }
        });
        let app = Router::new()
            .route("/device", device::routes_with_sessions(sessions.clone()))
            .route("/session", routes_with_sessions(sessions.clone()));
        let forbidden = app.clone().oneshot(Request::put("/device")
            .header(header::ORIGIN, "https://example.invalid")
            .header("sec-fetch-site", "cross-site")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"module_enabled":false}"#)).unwrap()).await.unwrap();
        assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
        let get = app.clone().oneshot(Request::get("/device")
            .header(header::ORIGIN, "http://localhost:3281")
            .header("sec-fetch-site", "same-origin")
            .body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(get.status(), StatusCode::OK);
        let body = axum::body::to_bytes(get.into_body(), 4096).await.unwrap();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["preferences"]["auto_sign_in"], true);
        assert_eq!(payload["preferences"]["profile_revision"], "a".repeat(32));

        // A previous API process may have left a grant for a handle no longer in memory.
        sessions.vault.write_shm_grant(3281, &Uuid::new_v4().to_string());
        assert!(sessions.vault.read_shm_grant().is_some());

        let response = app.clone().oneshot(Request::post("/session")
            .header(header::ORIGIN, "http://localhost:3281")
            .header("sec-fetch-site", "same-origin")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"device_login":true}"#)).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(!String::from_utf8_lossy(&body).contains(TEST_CLI_TOKEN));
        assert_eq!(payload["profile_revision"], "a".repeat(32));
        let handle = payload["session_handle"].as_str().unwrap();

        let disabled = sessions.status(handle).await.unwrap_err();
        assert_eq!(disabled.status, StatusCode::FORBIDDEN);
        assert_eq!(disabled.code.as_deref(), Some("microlab_module_disabled"));
        assert!(sessions.has_live_handle(handle));
        assert_eq!(sessions.status(handle).await.unwrap().user_id, 17);

        let mut headers = HeaderMap::new();
        headers.insert(header::ORIGIN, HeaderValue::from_static("http://localhost:3281"));
        headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        profile::logout(&profile_path, &headers, false, None).await.unwrap();
        let invalidated = sessions.status(handle).await.unwrap_err();
        assert_eq!(invalidated.status, StatusCode::UNAUTHORIZED);
        assert_eq!(invalidated.code.as_deref(), Some("microlab_session_invalid"));
        assert!(!sessions.has_live_handle(handle));
        worker.await.unwrap();
    }

    async fn assert_saved_login_conflict(response: Response) {
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(reply["code"], "microlab_saved_login_conflict");
        assert!(!reply.to_string().contains(TEST_CLI_TOKEN));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn saved_profile_rejects_temporary_and_implicit_login_before_authentication() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fullmag-profile.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let upstream = Arc::new(MockUpstream::active(future_expiry_ms()));
        let sessions = Arc::new(MicroLabSessions::with_authenticator_and_vault(
            upstream.clone(), device::HostVault::for_profile_tests(path, true),
        ));
        let worker = tokio::spawn(async move {
            for _ in 0..3 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let request: serde_json::Value = serde_json::from_str(&line).unwrap();
                // Older helpers clear credentials on temporary or configure.
                assert_eq!(request["op"], "status");
                let reply = serde_json::json!({
                    "enabled": true, "remember": true, "saved": true, "signed_out": false,
                    "auto_sign_in": true, "revision": "a".repeat(32),
                    "auth_revision": "c".repeat(32),
                });
                reader.get_mut().write_all(reply.to_string().as_bytes()).await.unwrap();
            }
        });
        let app = Router::new()
            .route("/session", routes_with_sessions(sessions.clone()))
            .route("/device", device::routes_with_sessions(sessions));
        for (request, body) in [
            (Request::post("/session"), serde_json::json!({"cli_token": TEST_CLI_TOKEN})),
            (Request::post("/session"), serde_json::json!({
                "cli_token": TEST_CLI_TOKEN, "remember_on_host": false,
            })),
            (Request::put("/device"), serde_json::json!({
                "module_enabled": true, "remember_on_host": false,
                "auto_sign_in": false, "profile_revision": "a".repeat(32),
            })),
        ] {
            let request = request
                .header(header::ORIGIN, "http://127.0.0.1:3281")
                .header("sec-fetch-site", "same-origin")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string())).unwrap();
            assert_saved_login_conflict(app.clone().oneshot(request).await.unwrap()).await;
        }
        tokio::time::timeout(Duration::from_secs(3), worker).await.unwrap().unwrap();
        assert_eq!(upstream.calls.load(Ordering::SeqCst), 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shared_profile_settings_require_local_origin_and_compare_and_swap() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let profile_path = dir.path().join("fullmag-profile.sock");
        let listener = UnixListener::bind(&profile_path).unwrap();
        let vault = device::HostVault::for_profile_tests(profile_path, true);
        let sessions = Arc::new(MicroLabSessions::with_authenticator_and_vault(
            Arc::new(MockUpstream::active(future_expiry_ms())), vault,
        ));
        let worker = tokio::spawn(async move {
            for expected_revision in ["a", "b"] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let request: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["op"], "configure");
                assert_eq!(request["port"], 3281);
                assert_eq!(request["enabled"], false);
                assert_eq!(request["remember"], true);
                assert_eq!(request["auto_sign_in"], false);
                assert_eq!(request["revision"], "a".repeat(32));
                let reply = if request["revision"] == serde_json::Value::String(expected_revision.repeat(32)) {
                    serde_json::json!({
                        "enabled": false, "remember": true, "saved": true, "signed_out": false,
                        "auto_sign_in": false, "revision": "b".repeat(32),
                        "auth_revision": "c".repeat(32),
                    })
                } else {
                    serde_json::json!({ "error": "changed" })
                };
                reader.get_mut().write_all(reply.to_string().as_bytes()).await.unwrap();
            }
        });
        let app = Router::new().route("/device", device::routes_with_sessions(sessions));
        let settings = serde_json::json!({
            "module_enabled": false, "remember_on_host": true, "auto_sign_in": false,
            "profile_revision": "a".repeat(32),
        }).to_string();
        let request = || Request::put("/device")
            .header(header::ORIGIN, "http://127.0.0.1:3281")
            .header("sec-fetch-site", "same-origin")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(settings.clone())).unwrap();
        let first = app.clone().oneshot(request()).await.unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        let body = axum::body::to_bytes(first.into_body(), 4096).await.unwrap();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["preferences"]["module_enabled"], false);
        assert_eq!(payload["preferences"]["remember_on_host"], true);
        assert_eq!(payload["preferences"]["auto_sign_in"], false);
        assert_eq!(payload["preferences"]["profile_revision"], "b".repeat(32));
        let conflict = app.oneshot(request()).await.unwrap();
        assert_eq!(conflict.status(), StatusCode::CONFLICT);
        worker.await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shared_profile_login_binds_auth_generation_to_authenticated_account() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let profile_path = dir.path().join("fullmag-profile.sock");
        let listener = UnixListener::bind(&profile_path).unwrap();
        let vault = device::HostVault::for_profile_tests(profile_path, true);
        let sessions = Arc::new(MicroLabSessions::with_authenticator_and_vault(
            Arc::new(MockUpstream::active(future_expiry_ms())), vault,
        ));
        let worker = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let status_request: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(status_request["op"], "status");
            assert_eq!(status_request["port"], 3281);
            reader.get_mut().write_all(serde_json::json!({
                "enabled": true, "remember": false, "saved": false, "signed_out": false,
                "auto_sign_in": true, "revision": "a".repeat(32),
                "auth_revision": "c".repeat(32),
            }).to_string().as_bytes()).await.unwrap();

            // The profile bridge frames a response by closing its socket.
            drop(reader);
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            line.clear();
            reader.read_line(&mut line).await.unwrap();
            let save_request: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(save_request["op"], "save");
            assert_eq!(save_request["port"], 3281);
            assert_eq!(save_request["revision"], "a".repeat(32));
            assert_eq!(save_request["account_id"], "17");
            assert_eq!(save_request["token"], TEST_CLI_TOKEN);
            reader.get_mut().write_all(serde_json::json!({
                "enabled": true, "remember": true, "saved": true, "signed_out": false,
                "auto_sign_in": true, "revision": "b".repeat(32),
                "auth_revision": "d".repeat(32),
            }).to_string().as_bytes()).await.unwrap();
        });
        let app = Router::new().route("/session", routes_with_sessions(sessions));
        let response = app.oneshot(Request::post("/session")
            .header(header::ORIGIN, "http://localhost:3281")
            .header("sec-fetch-site", "same-origin")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::json!({
                "cli_token": TEST_CLI_TOKEN,
                "remember_on_host": true,
            }).to_string())).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["user_id"], 17);
        assert_eq!(payload["profile_revision"], "b".repeat(32));
        assert_eq!(payload["host_token_saved"], true);
        assert!(payload.get("account_id").is_none());
        assert!(payload.get("auth_revision").is_none());
        assert!(!String::from_utf8_lossy(&body).contains(TEST_CLI_TOKEN));
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn session_without_a_local_origin_does_not_use_or_expose_the_host_vault() {
        let temp = tempfile::tempdir().unwrap();
        let vault = device::HostVault::for_tests(
            Some(temp.path().join("vault")), Some(temp.path().join("grant.json")), true,
        );
        vault.save_token(TEST_CLI_TOKEN).unwrap();
        let sessions = Arc::new(MicroLabSessions::with_authenticator_and_vault(
            Arc::new(MockUpstream::active(future_expiry_ms())), vault.clone(),
        ));
        let response = Router::new()
            .route("/session", routes_with_sessions(sessions.clone()))
            .oneshot(
                Request::post("/session")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"cli_token":"different_fictional_token"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(reply["host_token_saved"], false);
        let handle = reply["session_handle"].as_str().unwrap();
        assert!(!sessions.status(handle).await.unwrap().host_token_saved);
        assert!(vault.load_token().as_deref() == Some(TEST_CLI_TOKEN));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn full_registry_refuses_shared_profile_save_and_unlock_before_writing() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::UnixListener;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.sock");
        let sessions = MicroLabSessions::with_authenticator_and_vault(
            Arc::new(MockUpstream::active(future_expiry_ms())),
            device::HostVault::for_profile_tests(path.clone(), true),
        );
        for _ in 0..MAX_SESSIONS {
            sessions.create(TEST_CLI_TOKEN).await.unwrap();
        }
        let mut headers = HeaderMap::new();
        headers.insert(header::ORIGIN, HeaderValue::from_static("http://localhost:3281"));
        headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        for resume in [false, true] {
            let socket = dir.path().join(if resume { "resume.sock" } else { "login.sock" });
            let listener = UnixListener::bind(&socket).unwrap();
            let bridge = tokio::spawn(async move {
                // Serve exactly one read. A second request would fail as
                // profile-unavailable instead of returning the capacity error.
                let (stream, _) = listener.accept().await.unwrap();
                drop(listener);
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let body: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(body["op"], if resume { "load" } else { "status" });
                let mut reply = serde_json::json!({
                    "enabled": true, "remember": true, "saved": true, "signed_out": true,
                    "auto_sign_in": true, "revision": "a".repeat(32), "auth_revision": "c".repeat(32),
                });
                if resume {
                    reply["token"] = serde_json::json!(TEST_CLI_TOKEN);
                }
                reader.get_mut().write_all(reply.to_string().as_bytes()).await.unwrap();
            });
            let error = if resume {
                profile::resume(&sessions, &socket, &headers, 3281, true).await.err()
            } else {
                profile::login(&sessions, &socket, &headers, TEST_CLI_TOKEN, true).await.err()
            }.expect("a full registry must refuse the profile operation");
            assert_eq!(error.code.as_deref(), Some("microlab_session_capacity_reached"));
            bridge.await.unwrap();
        }
        assert!(sessions.vault.read_shm_grant().is_none());
    }

    #[tokio::test]
    async fn a_pending_profile_login_holds_one_slot_and_releases_it_on_cancellation() {
        let sessions = service(MockUpstream::active(future_expiry_ms()));
        for _ in 1..MAX_SESSIONS {
            sessions.create(TEST_CLI_TOKEN).await.unwrap();
        }
        let (token, user) = sessions.authenticate(TEST_CLI_TOKEN).await.unwrap();
        let pending = sessions.reserve_session(token, user).unwrap();
        assert_eq!(sessions.registry.try_lock().unwrap().entries.len(), MAX_SESSIONS - 1);
        let error = sessions.create(TEST_CLI_TOKEN).await.err().expect("last slot reserved");
        assert_eq!(error.code.as_deref(), Some("microlab_session_capacity_reached"));
        drop(pending);
        sessions.create(TEST_CLI_TOKEN).await.unwrap();
        assert_eq!(sessions.registry.lock().unwrap().entries.len(), MAX_SESSIONS);
    }

    #[tokio::test]
    async fn full_session_registry_does_not_replace_a_saved_login() {
        let temp = tempfile::tempdir().unwrap();
        let vault = device::HostVault::for_tests(
            Some(temp.path().join("vault")), Some(temp.path().join("grant.json")), true,
        );
        let sessions = Arc::new(MicroLabSessions::with_authenticator_and_vault(
            Arc::new(MockUpstream::active(future_expiry_ms())), vault.clone(),
        ));
        let saved = sessions.create(TEST_CLI_TOKEN).await.unwrap();
        vault.save_token(TEST_CLI_TOKEN).unwrap();
        vault.write_shm_grant(3281, &saved.session_handle);
        for _ in 1..MAX_SESSIONS {
            sessions.create(TEST_CLI_TOKEN).await.unwrap();
        }
        let response = Router::new()
            .route("/session", routes_with_sessions(sessions))
            .oneshot(
                Request::post("/session")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, "http://localhost:3281")
                    .header("sec-fetch-site", "same-origin")
                    .body(Body::from(r#"{"cli_token":"different_fictional_token","remember_on_host":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(vault.load_token().as_deref() == Some(TEST_CLI_TOKEN));
        assert!(vault.read_shm_grant().unwrap().handle == saved.session_handle);
    }

    #[tokio::test]
    async fn encrypted_host_vault_saves_resumes_across_restart_and_honors_signout_tombstone() {
        const SESSION_PATH: &str = "/v2/platform/microlab/session";
        const DEVICE_PATH: &str = "/v2/platform/microlab/device";

        let temp = tempfile::tempdir().unwrap();
        let vault_dir = temp.path().join("user-data").join("microlab");
        let shm_path = temp.path().join("shm-grant.json");
        let vault = device::HostVault::for_tests(
            Some(vault_dir.clone()),
            Some(shm_path.clone()),
            true,
        );

        let sessions = Arc::new(MicroLabSessions::with_authenticator_and_vault(
            Arc::new(MockUpstream::active(future_expiry_ms())),
            vault.clone(),
        ));
        let app = Router::new()
            .route(SESSION_PATH, routes_with_sessions(sessions.clone()))
            .route(DEVICE_PATH, device::routes_with_sessions(sessions.clone()));

        // Cross-origin remember_on_host must be rejected with 403 before saving.
        let forbidden = app
            .clone()
            .oneshot(
                Request::post(SESSION_PATH)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, "https://evil.invalid")
                    .header("sec-fetch-site", "cross-site")
                    .body(Body::from(
                        serde_json::json!({
                            "cli_token": TEST_CLI_TOKEN,
                            "remember_on_host": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
        assert!(!vault_dir.join("cli-token-v1.enc").exists());

        // Valid loopback same-origin login with remember_on_host encrypts token + writes shm grant.
        let save_resp = app
            .clone()
            .oneshot(
                Request::post(SESSION_PATH)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, "http://localhost:3281")
                    .header("sec-fetch-site", "same-origin")
                    .body(Body::from(
                        serde_json::json!({
                            "cli_token": TEST_CLI_TOKEN,
                            "remember_on_host": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(save_resp.status(), StatusCode::OK);
        let save_body = to_bytes(save_resp.into_body(), 2048).await.unwrap();
        let save_json: serde_json::Value = serde_json::from_slice(&save_body).unwrap();
        assert_eq!(save_json["host_token_saved"], true);
        let first_handle = save_json["session_handle"].as_str().unwrap().to_owned();

        let enc_bytes = std::fs::read(vault_dir.join("cli-token-v1.enc")).unwrap();
        assert_eq!(enc_bytes.len(), 570);
        assert!(!String::from_utf8_lossy(&enc_bytes).contains(TEST_CLI_TOKEN));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(&vault_dir).unwrap().permissions().mode() & 0o777;
            let key_mode = std::fs::metadata(vault_dir.join("host.key"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let enc_mode = std::fs::metadata(vault_dir.join("cli-token-v1.enc"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(key_mode, 0o600);
            assert_eq!(enc_mode, 0o600);
        }

        // Device status works on browser same-origin GET (without Origin header, using Referer/X-Forwarded-Host)
        // and rejects non-loopback X-Forwarded-Host even if Host is backend:8081.
        let status_ok = app
            .clone()
            .oneshot(
                Request::get(DEVICE_PATH)
                    .header("sec-fetch-site", "same-origin")
                    .header("x-forwarded-host", "localhost:3281")
                    .header(header::HOST, "backend:8081")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(status_ok.status(), StatusCode::OK);
        let status_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(status_ok.into_body(), 1024).await.unwrap()).unwrap();
        assert_eq!(
            status_json,
            serde_json::json!({
                "available": true,
                "host_token_saved": true,
                "can_resume": true
            })
        );

        let spoofed_status = app
            .clone()
            .oneshot(
                Request::get(DEVICE_PATH)
                    .header("sec-fetch-site", "same-origin")
                    .header("x-forwarded-host", "remote.example.org:3281")
                    .header(header::HOST, "backend:8081")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let spoofed_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(spoofed_status.into_body(), 1024).await.unwrap())
                .unwrap();
        assert_eq!(
            spoofed_json,
            serde_json::json!({
                "available": false,
                "host_token_saved": false,
                "can_resume": false
            })
        );

        // Sign out without forget_host sets tombstone so automatic device_login returns 204,
        // while explicit 1-click resume succeeds with 200.
        let signout_resp = app
            .clone()
            .oneshot(
                Request::delete(SESSION_PATH)
                    .header(SESSION_HEADER, &first_handle)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(signout_resp.status(), StatusCode::NO_CONTENT);

        let auto_resume = app
            .clone()
            .oneshot(
                Request::post(SESSION_PATH)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, "http://localhost:3281")
                    .header("sec-fetch-site", "same-origin")
                    .body(Body::from(r#"{"device_login":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(auto_resume.status(), StatusCode::NO_CONTENT);

        let explicit_resume = app
            .clone()
            .oneshot(
                Request::post(SESSION_PATH)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, "http://localhost:3281")
                    .header("sec-fetch-site", "same-origin")
                    .body(Body::from(r#"{"device_login":true,"explicit":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(explicit_resume.status(), StatusCode::OK);

        // Simulate backend process restart (empty in-memory registry + missing /dev/shm grant):
        // automatic device_login decrypts cli-token-v1.enc and mints a fresh session.
        let _ = std::fs::remove_file(&shm_path);
        let restarted_sessions = Arc::new(MicroLabSessions::with_authenticator_and_vault(
            Arc::new(MockUpstream::active(future_expiry_ms())),
            vault,
        ));
        let restarted_app = Router::new()
            .route(
                SESSION_PATH,
                routes_with_sessions(restarted_sessions.clone()),
            )
            .route(
                DEVICE_PATH,
                device::routes_with_sessions(restarted_sessions.clone()),
            );

        let cold_resume = restarted_app
            .clone()
            .oneshot(
                Request::post(SESSION_PATH)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, "http://localhost:3241")
                    .header("sec-fetch-site", "same-origin")
                    .body(Body::from(r#"{"device_login":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cold_resume.status(), StatusCode::OK);
        let cold_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(cold_resume.into_body(), 2048).await.unwrap())
                .unwrap();
        assert_eq!(cold_json["host_token_saved"], true);
        let resumed_handle = cold_json["session_handle"].as_str().unwrap().to_owned();

        // Sign out first, then test signed-out DELETE ?forget_host=true without session header (#22).
        let _ = restarted_app
            .clone()
            .oneshot(
                Request::delete(SESSION_PATH)
                    .header(SESSION_HEADER, &resumed_handle)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(vault_dir.join("cli-token-v1.enc").exists());

        let signed_out_forget = restarted_app
            .clone()
            .oneshot(
                Request::delete("/v2/platform/microlab/session?forget_host=true")
                    .header(header::ORIGIN, "http://localhost:3241")
                    .header("sec-fetch-site", "same-origin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(signed_out_forget.status(), StatusCode::NO_CONTENT);
        assert!(!vault_dir.join("cli-token-v1.enc").exists());
        assert!(!shm_path.exists());

        // Neither old clients nor an explicit temporary login may clear the saved account.
        let refill = restarted_app
            .clone()
            .oneshot(
                Request::post(SESSION_PATH)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, "http://localhost:3241")
                    .header("sec-fetch-site", "same-origin")
                    .body(Body::from(
                        serde_json::json!({
                            "cli_token": TEST_CLI_TOKEN,
                            "remember_on_host": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(refill.status(), StatusCode::OK);
        assert!(vault_dir.join("cli-token-v1.enc").exists());

        let grant = restarted_sessions.vault.read_shm_grant().unwrap().handle;
        for body in [
            serde_json::json!({"cli_token": TEST_CLI_TOKEN}),
            serde_json::json!({"cli_token": TEST_CLI_TOKEN, "remember_on_host": false}),
        ] {
            let response = restarted_app.clone().oneshot(
                Request::post(SESSION_PATH)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, "http://localhost:3241")
                    .header("sec-fetch-site", "same-origin")
                    .body(Body::from(body.to_string())).unwrap(),
            ).await.unwrap();
            assert_saved_login_conflict(response).await;
            assert!(restarted_sessions.vault.has_saved_token());
            assert!(restarted_sessions.vault.read_shm_grant().unwrap().handle == grant);
        }

        let forget = restarted_app.clone().oneshot(
            Request::delete(DEVICE_PATH)
                .header(header::ORIGIN, "http://localhost:3241")
                .header("sec-fetch-site", "same-origin")
                .body(Body::empty()).unwrap(),
        ).await.unwrap();
        assert_eq!(forget.status(), StatusCode::NO_CONTENT);
        let temporary = restarted_app
            .oneshot(
                Request::post(SESSION_PATH)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, "http://localhost:3241")
                    .header("sec-fetch-site", "same-origin")
                    .body(Body::from(
                        serde_json::json!({
                            "cli_token": TEST_CLI_TOKEN,
                            "remember_on_host": false
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(temporary.status(), StatusCode::OK);
        let temporary_payload: serde_json::Value = serde_json::from_slice(
            &to_bytes(temporary.into_body(), 2048).await.unwrap(),
        )
        .unwrap();
        assert_eq!(temporary_payload["host_token_saved"], false);
        let temporary_handle = temporary_payload["session_handle"].as_str().unwrap();
        assert!(!restarted_sessions.status(temporary_handle).await.unwrap().host_token_saved);
        assert!(!vault_dir.join("cli-token-v1.enc").exists());
        assert!(!shm_path.exists());
    }
}
