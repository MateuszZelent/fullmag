//! Local, window-scoped HTTP & WebSocket bridge bound strictly to `127.0.0.1:0`
//! for packaged/static Control Room launches against a Bearer-protected Fullmag API.
//!
//! Security guarantees:
//! - Never puts the real upstream Bearer token in any URL, query string, cookie,
//!   or browser JS.
//! - Splits window authorization into TWO independent 256-bit random secrets:
//!   1. `static_cookie` (`fullmag_window_static_<port>=<static_secret>`):
//!      Pre-seeded by the Rust launcher / Tauri host into the native WebView before
//!      first navigation. Unlocks ONLY read-only `GET`/`HEAD` requests for static
//!      UI assets (HTML/JS/CSS/fonts/images). NEVER accepted on `/v1`, `/v2`,
//!      `/openapi.json`, `/healthz`, `/readyz`, `/metrics`, `/ws`, path traversals,
//!      non-GET/HEAD methods, or WebSocket upgrades.
//!   2. `api_capability_token` (NEVER stored in any cookie):
//!      Dispensed strictly by Tauri IPC (`local_window_bridge_capability`) only
//!      when the calling WebView window URL and requested `targetApiBase` BOTH
//!      match this exact bridge origin (`http://127.0.0.1:<port>`). REQUIRED on
//!      EVERY API/non-static REST request via `Authorization: Bearer <token>` and
//!      EVERY WebSocket upgrade via
//!      `Sec-WebSocket-Protocol: fullmag.auth.b64.<b64url_no_pad(token)>`.
//!      Because cookies on `127.0.0.1` are shared across ports (RFC 6265 §8.5),
//!      a second service on another `127.0.0.1` port can NEVER obtain API or WS
//!      access to this bridge even if it receives the static cookie.
//! - NEVER mints or refreshes `Set-Cookie` on any HTTP route (zero HTTP session
//!   establishment), and strips all bridge cookies from upstream requests AND
//!   upstream `Set-Cookie` headers.
//! - Enforces strict `Host`, `Origin` (when present), and exhaustive
//!   `Sec-Fetch-Site` (when present) checks on EVERY request.
//! - Streams upstream HTTP responses in 64 KiB chunks with no 64 MiB buffering
//!   cap (supporting multi-hundred-MiB / 2 GiB archive downloads) while enforcing
//!   a 128 MiB input body limit with explicit `413 Payload Too Large`.
//! - Enforces bounded HTTPS connect timeout, bounded HTTPS response header
//!   timeout (`504 Gateway Timeout`), renewable idle-between-chunks timeout during
//!   body streaming, and immediate cancellation + worker thread join on bridge drop.
//! - On loopback `http://` upstreams, confirms unauthenticated `GET /healthz`
//!   matches `expected_instance_id` on every newly opened upstream TCP socket
//!   BEFORE transmitting `Authorization: Bearer` (HTTP and WebSocket upgrades).
//! - On `https://` upstreams, verifies TLS certificates via `rustls` + `webpki-roots`
//!   for both HTTP streaming and full-duplex WebSocket upgrades.

use anyhow::{bail, Context, Result};
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::verified_loopback_http::{
    connect_and_verify_loopback_socket_with_hook, format_http_host_header, is_loopback_host,
    normalize_api_auth_host, optional_single_header, parse_header_lines,
    read_http_response_head_from_reader, validate_non_followed_redirect_status, ApiEndpoint,
    ChunkedBodyReader, HttpBodyFraming, VerifiedLoopbackHttpClient,
};

pub const WINDOW_BRIDGE_BOOTSTRAP_SCHEMA: &str = "fullmag.window-bridge-bootstrap.v1";
pub const WINDOW_BRIDGE_BOOTSTRAP_STDIN_ENV: &str = "FULLMAG_WINDOW_BRIDGE_BOOTSTRAP_STDIN";

const WINDOW_BRIDGE_STATIC_COOKIE_PREFIX: &str = "fullmag_window_static_";
const LEGACY_WINDOW_BRIDGE_COOKIE_PREFIX: &str = "fullmag_window_bridge_session_";
const LEGACY_WINDOW_BRIDGE_COOKIE_NAME: &str = "fullmag_window_bridge_session";
const WS_AUTH_SUBPROTOCOL_B64_PREFIX: &str = "fullmag.auth.b64.";
const WS_AUTH_SUBPROTOCOL_ANY_PREFIX: &str = "fullmag.auth.";
const MAX_BRIDGE_BOOTSTRAP_STDIN_BYTES: usize = 8 * 1024;
const MAX_BRIDGE_REQUEST_HEADER_BYTES: usize = 64 * 1024;
pub const MAX_BRIDGE_REQUEST_BODY_BYTES: usize = 128 * 1024 * 1024;
pub const DEFAULT_BRIDGE_UPLOAD_LIMIT_BYTES: usize = 512 * 1024 * 1024;
pub const MIN_BRIDGE_UPLOAD_LIMIT_BYTES: usize = 1024 * 1024;
pub const MAX_BRIDGE_UPLOAD_LIMIT_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const BRIDGE_MAX_UPLOAD_ENV: &str = "FULLMAG_MAX_UPLOAD_BYTES";
const STREAM_COPY_CHUNK_BYTES: usize = 64 * 1024;

fn is_bridge_multipart_upload_path(path: &str) -> bool {
    let path_only = path.split(['?', '#']).next().unwrap_or(path);
    let trimmed = path_only.trim_end_matches('/');
    if trimmed.is_empty()
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed.split('/').any(|segment| segment == "..")
    {
        return false;
    }
    trimmed == "/files/upload"
        || trimmed.ends_with("/files/upload")
        || trimmed == "/v2/fs/upload"
        || trimmed.ends_with("/v2/fs/upload")
        || trimmed == "/v2/persistence/projects/upload"
        || trimmed.ends_with("/v2/persistence/projects/upload")
        || trimmed == "/v2/persistence/imports/upload"
        || trimmed.ends_with("/v2/persistence/imports/upload")
}

/// Return the maximum request body size enforced by the local authorized window
/// bridge for `path`.
///
/// Ordinary JSON/control-plane routes retain the 128 MiB cap
/// ([`MAX_BRIDGE_REQUEST_BODY_BYTES`]), while streaming multipart upload routes
/// (`/files/upload`, `/v2/fs/upload`, `/v2/persistence/projects/upload`,
/// `/v2/persistence/imports/upload`) honor `configured_upload_limit` clamped to
/// `1 MiB ..= 16 GiB`.
pub fn max_bridge_body_bytes_for_path(path: &str, configured_upload_limit: usize) -> usize {
    if is_bridge_multipart_upload_path(path) {
        let max_upload = usize::try_from(MAX_BRIDGE_UPLOAD_LIMIT_BYTES).unwrap_or(usize::MAX);
        configured_upload_limit.clamp(MIN_BRIDGE_UPLOAD_LIMIT_BYTES, max_upload)
    } else {
        MAX_BRIDGE_REQUEST_BODY_BYTES
    }
}

fn configured_bridge_upload_limit_bytes() -> usize {
    let max_upload = usize::try_from(MAX_BRIDGE_UPLOAD_LIMIT_BYTES).unwrap_or(usize::MAX);
    match std::env::var(BRIDGE_MAX_UPLOAD_ENV) {
        Ok(raw) => match raw.trim().parse::<u64>() {
            Ok(parsed) => {
                let clamped = parsed.clamp(
                    MIN_BRIDGE_UPLOAD_LIMIT_BYTES as u64,
                    MAX_BRIDGE_UPLOAD_LIMIT_BYTES,
                );
                usize::try_from(clamped).unwrap_or(max_upload)
            }
            Err(_) => DEFAULT_BRIDGE_UPLOAD_LIMIT_BYTES,
        },
        Err(_) => DEFAULT_BRIDGE_UPLOAD_LIMIT_BYTES,
    }
}
const BRIDGE_UPSTREAM_TIMEOUT: Duration = Duration::from_secs(60);
const BRIDGE_HTTPS_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const BRIDGE_HTTPS_HEADER_TIMEOUT: Duration = Duration::from_secs(30);
const BRIDGE_HTTPS_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const BRIDGE_CLIENT_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const BRIDGE_STOP_POLL_SLICE: Duration = Duration::from_millis(100);
const MAX_TLS_RELAY_BUFFER_BYTES: usize = 64 * 1024;
const MAX_CONCURRENT_DNS_RESOLVERS: usize = 8;
#[cfg(not(unix))]
const MAX_CONCURRENT_FALLBACK_CONNECTORS: usize = 8;
const WS_RELAY_WRITE_STALL_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowBridgeTimeouts {
    pub https_connect: Duration,
    pub https_header: Duration,
    pub https_idle: Duration,
}

impl Default for WindowBridgeTimeouts {
    fn default() -> Self {
        Self {
            https_connect: BRIDGE_HTTPS_CONNECT_TIMEOUT,
            https_header: BRIDGE_HTTPS_HEADER_TIMEOUT,
            https_idle: BRIDGE_HTTPS_IDLE_TIMEOUT,
        }
    }
}

/// Private launcher-to-WebView session credential for `LocalAuthorizedWindowBridge`.
/// Passed exclusively in-process (standalone Tauri `ApiSidecar` / `script_run`)
/// or over a private `Stdio::piped()` stdin pipe (`fullmag ui` -> `fullmag-ui`);
/// never in URL/argv/env/disk.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WindowBridgeSessionBootstrap {
    pub schema: String,
    pub origin: String,
    pub static_cookie_name: String,
    pub static_cookie_value: String,
    pub api_capability_token: String,
}

fn is_valid_bridge_secret(secret: &str) -> bool {
    secret.len() >= 32
        && secret.len() <= 256
        && secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

impl WindowBridgeSessionBootstrap {
    /// Validate schema, port-scoped static cookie name, independent static &
    /// API capability secrets, and loopback `http://127.0.0.1:<port>` origin.
    /// Returns the validated bridge port.
    pub fn validate_fields(&self) -> Result<u16> {
        if self.schema != WINDOW_BRIDGE_BOOTSTRAP_SCHEMA {
            bail!(
                "unsupported window bridge bootstrap schema '{}'",
                self.schema
            );
        }
        let parsed_origin = reqwest::Url::parse(self.origin.trim())
            .context("invalid window bridge bootstrap origin")?;
        if !parsed_origin.scheme().eq_ignore_ascii_case("http")
            || parsed_origin.host_str() != Some("127.0.0.1")
            || !parsed_origin.username().is_empty()
            || parsed_origin.password().is_some()
            || parsed_origin.query().is_some()
            || parsed_origin.fragment().is_some()
            || (parsed_origin.path() != "/" && !parsed_origin.path().is_empty())
        {
            bail!("window bridge bootstrap origin must be strictly http://127.0.0.1:<port>");
        }
        let port = parsed_origin
            .port()
            .filter(|p| *p != 0)
            .context("window bridge bootstrap origin missing nonzero port")?;
        let canonical_origin = format!("http://127.0.0.1:{port}");
        if self.origin.trim() != canonical_origin {
            bail!("window bridge bootstrap origin is not canonical");
        }
        let expected_cookie_name = format!("{WINDOW_BRIDGE_STATIC_COOKIE_PREFIX}{port}");
        if self.static_cookie_name != expected_cookie_name {
            bail!("window bridge bootstrap static cookie name does not match bridge port");
        }
        if !is_valid_bridge_secret(&self.static_cookie_value) {
            bail!("window bridge bootstrap static cookie value is invalid");
        }
        if !is_valid_bridge_secret(&self.api_capability_token) {
            bail!("window bridge bootstrap API capability token is invalid");
        }
        if self.api_capability_token == self.static_cookie_value {
            bail!("window bridge bootstrap API capability token must be distinct from static cookie");
        }
        Ok(port)
    }

    /// Validate that this bootstrap credential matches the target UI navigation URL.
    pub fn validate_for_url(&self, ui_url: &str) -> Result<()> {
        let port = self.validate_fields()?;
        let parsed = reqwest::Url::parse(ui_url.trim())
            .context("invalid target UI URL for window bridge bootstrap")?;
        if !parsed.scheme().eq_ignore_ascii_case("http")
            || parsed.host_str() != Some("127.0.0.1")
            || parsed.port() != Some(port)
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            bail!(
                "window bridge bootstrap origin '{}' does not match UI URL origin",
                self.origin
            );
        }
        Ok(())
    }

    /// Format `Cookie` request header pair (`<static_cookie_name>=<static_cookie_value>`)
    /// for read-only static UI assets only.
    pub fn to_static_cookie_header_value(&self) -> String {
        format!("{}={}", self.static_cookie_name, self.static_cookie_value)
    }

    /// Format a `Set-Cookie`-syntax string suitable for `tauri::webview::Cookie::parse`
    /// carrying ONLY the static-asset cookie (never the API/WS capability token).
    pub fn to_static_set_cookie_string(&self) -> Result<String> {
        let _ = self.validate_fields()?;
        Ok(format!(
            "{}={}; Domain=127.0.0.1; Path=/; HttpOnly; SameSite=Strict",
            self.static_cookie_name, self.static_cookie_value
        ))
    }

    /// Format `Authorization` request header value (`Bearer <api_capability_token>`)
    /// for REST API requests against this exact bridge origin.
    pub fn to_bearer_header_value(&self) -> String {
        format!("Bearer {}", self.api_capability_token)
    }

    /// Format `Sec-WebSocket-Protocol` capability token
    /// (`fullmag.auth.b64.<b64url_no_pad(api_capability_token)>`) for WebSocket upgrades.
    pub fn to_ws_auth_subprotocol(&self) -> String {
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(self.api_capability_token.as_bytes());
        format!("{WS_AUTH_SUBPROTOCOL_B64_PREFIX}{encoded}")
    }

    /// Read and validate a single bootstrap JSON payload from a private reader (e.g. stdin pipe).
    pub fn parse_from_reader<R: Read>(reader: R) -> Result<Self> {
        let mut raw = Vec::new();
        reader
            .take((MAX_BRIDGE_BOOTSTRAP_STDIN_BYTES + 1) as u64)
            .read_to_end(&mut raw)
            .context("failed to read window bridge bootstrap payload")?;
        if raw.is_empty() {
            bail!("window bridge bootstrap stdin payload was empty");
        }
        if raw.len() > MAX_BRIDGE_BOOTSTRAP_STDIN_BYTES {
            bail!("window bridge bootstrap payload exceeded size limit");
        }
        let text = std::str::from_utf8(&raw)
            .context("window bridge bootstrap payload is not UTF-8")?
            .trim();
        let bootstrap: Self = serde_json::from_str(text)
            .map_err(|_| anyhow::anyhow!("invalid window bridge bootstrap JSON payload"))?;
        let _ = bootstrap.validate_fields()?;
        Ok(bootstrap)
    }
}

struct ActiveRelaySocketRegistry {
    next_id: AtomicU64,
    sockets: Mutex<HashMap<u64, TcpStream>>,
}

impl Default for ActiveRelaySocketRegistry {
    fn default() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            sockets: Mutex::new(HashMap::new()),
        }
    }
}

struct ActiveRelaySocketGuard<'a> {
    registry: &'a ActiveRelaySocketRegistry,
    ids: Vec<u64>,
}

impl Drop for ActiveRelaySocketGuard<'_> {
    fn drop(&mut self) {
        let mut map = self
            .registry
            .sockets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for id in self.ids.drain(..) {
            map.remove(&id);
        }
    }
}

impl ActiveRelaySocketGuard<'_> {
    fn register(&mut self, stream: &TcpStream, stop: &AtomicBool) -> bool {
        let mut map = self
            .registry
            .sockets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if stop.load(Ordering::Acquire) {
            let _ = stream.shutdown(Shutdown::Both);
            return false;
        }
        if let Ok(clone) = stream.try_clone() {
            let id = self.registry.next_id.fetch_add(1, Ordering::Relaxed);
            map.insert(id, clone);
            self.ids.push(id);
        }
        true
    }
}

impl ActiveRelaySocketRegistry {
    fn register_single<'a>(
        &'a self,
        stream: &TcpStream,
        stop: &AtomicBool,
    ) -> Option<ActiveRelaySocketGuard<'a>> {
        let mut guard = ActiveRelaySocketGuard {
            registry: self,
            ids: Vec::with_capacity(2),
        };
        if guard.register(stream, stop) {
            Some(guard)
        } else {
            None
        }
    }

    fn register_pair<'a>(
        &'a self,
        client: &TcpStream,
        upstream: &TcpStream,
        stop: &AtomicBool,
    ) -> Option<ActiveRelaySocketGuard<'a>> {
        let mut ids = Vec::with_capacity(2);
        let mut map = self
            .sockets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if stop.load(Ordering::Acquire) {
            let _ = client.shutdown(Shutdown::Both);
            let _ = upstream.shutdown(Shutdown::Both);
            return None;
        }
        if let Ok(clone) = client.try_clone() {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            map.insert(id, clone);
            ids.push(id);
        }
        if let Ok(clone) = upstream.try_clone() {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            map.insert(id, clone);
            ids.push(id);
        }
        Some(ActiveRelaySocketGuard {
            registry: self,
            ids,
        })
    }

    fn shutdown_all(&self) {
        let drained: Vec<TcpStream> = {
            let mut map = self
                .sockets
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.drain().map(|(_, stream)| stream).collect()
        };
        for stream in drained {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

struct WindowBridgeState {
    bridge_port: u16,
    upstream: ApiEndpoint,
    expected_instance_id: String,
    bearer_token: String,
    static_cookie_name: String,
    static_cookie_secret_sha256: [u8; 32],
    api_capability_sha256: [u8; 32],
    loopback_client: VerifiedLoopbackHttpClient,
    stop: Arc<AtomicBool>,
    timeouts: WindowBridgeTimeouts,
    max_upload_bytes: usize,
    active_relay_sockets: Arc<ActiveRelaySocketRegistry>,
}

pub struct LocalAuthorizedWindowBridge {
    port: u16,
    static_cookie_name: String,
    static_cookie_secret: String,
    api_capability_token: String,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
    workers: Arc<Mutex<Vec<JoinHandle<()>>>>,
    active_relay_sockets: Arc<ActiveRelaySocketRegistry>,
}

fn generate_256_bit_secret() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

impl LocalAuthorizedWindowBridge {
    pub fn start(
        upstream: ApiEndpoint,
        expected_instance_id: String,
        bearer_token: String,
    ) -> Result<Self> {
        Self::start_with_timeouts(
            upstream,
            expected_instance_id,
            bearer_token,
            WindowBridgeTimeouts::default(),
        )
    }

    pub fn start_with_timeouts(
        upstream: ApiEndpoint,
        expected_instance_id: String,
        bearer_token: String,
        timeouts: WindowBridgeTimeouts,
    ) -> Result<Self> {
        let scheme = upstream.scheme.trim().to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            bail!("window bridge upstream scheme must be http or https, got '{scheme}'");
        }
        if scheme == "http" && !is_loopback_host(&upstream.host) {
            bail!(
                "window bridge refuses insecure http:// upstream to non-loopback host '{}'",
                upstream.host
            );
        }
        if upstream.port == 0 {
            bail!("window bridge upstream port must be nonzero");
        }
        let expected_instance_id = expected_instance_id.trim().to_string();
        if expected_instance_id.is_empty() || expected_instance_id.contains(['\r', '\n']) {
            bail!("window bridge requires a valid expected API instance ID");
        }
        let bearer_token = bearer_token.trim().to_string();
        if bearer_token.is_empty() || bearer_token.contains(['\r', '\n']) {
            bail!("window bridge requires a valid Bearer token");
        }

        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .context("failed to bind local authorized window bridge on 127.0.0.1:0")?;
        let port = listener
            .local_addr()
            .context("failed to read local authorized window bridge port")?
            .port();
        if port == 0 {
            bail!("kernel returned port 0 for local authorized window bridge");
        }

        let static_cookie_name = format!("{WINDOW_BRIDGE_STATIC_COOKIE_PREFIX}{port}");
        let static_cookie_secret = generate_256_bit_secret();
        let mut api_capability_token = generate_256_bit_secret();
        while api_capability_token == static_cookie_secret {
            api_capability_token = generate_256_bit_secret();
        }
        let static_cookie_secret_sha256: [u8; 32] =
            Sha256::digest(static_cookie_secret.as_bytes()).into();
        let api_capability_sha256: [u8; 32] =
            Sha256::digest(api_capability_token.as_bytes()).into();

        let stop = Arc::new(AtomicBool::new(false));
        let workers: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::new(Mutex::new(Vec::new()));
        let active_relay_sockets = Arc::new(ActiveRelaySocketRegistry::default());
        let state = Arc::new(WindowBridgeState {
            bridge_port: port,
            upstream: ApiEndpoint {
                scheme,
                host: normalize_api_auth_host(&upstream.host),
                port: upstream.port,
            },
            expected_instance_id,
            bearer_token,
            static_cookie_name: static_cookie_name.clone(),
            static_cookie_secret_sha256,
            api_capability_sha256,
            loopback_client: VerifiedLoopbackHttpClient::new(),
            stop: Arc::clone(&stop),
            timeouts,
            max_upload_bytes: configured_bridge_upload_limit_bytes(),
            active_relay_sockets: Arc::clone(&active_relay_sockets),
        });

        let stop_thread = Arc::clone(&stop);
        let workers_thread = Arc::clone(&workers);
        let accept_thread = thread::Builder::new()
            .name(format!("fullmag-window-bridge-{port}"))
            .spawn(move || {
                while !stop_thread.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _peer)) => {
                            if stop_thread.load(Ordering::Acquire) {
                                break;
                            }
                            let conn_state = Arc::clone(&state);
                            if let Ok(worker) = thread::Builder::new()
                                .name("fullmag-window-bridge-conn".to_string())
                                .spawn(move || {
                                    handle_bridge_connection(stream, &conn_state);
                                })
                            {
                                let mut list = workers_thread
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                                list.retain(|handle| !handle.is_finished());
                                list.push(worker);
                            }
                        }
                        Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => {
                            if stop_thread.load(Ordering::Acquire) {
                                break;
                            }
                            thread::sleep(Duration::from_millis(10));
                        }
                    }
                }
            })
            .context("failed to spawn local authorized window bridge thread")?;

        Ok(Self {
            port,
            static_cookie_name,
            static_cookie_secret,
            api_capability_token,
            stop,
            accept_thread: Some(accept_thread),
            workers,
            active_relay_sockets,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn web_url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    /// Return the private pre-seeded static cookie + origin-bound API/WS
    /// capability credential strictly to the owning Rust launcher / Tauri host process.
    pub fn session_bootstrap(&self) -> WindowBridgeSessionBootstrap {
        WindowBridgeSessionBootstrap {
            schema: WINDOW_BRIDGE_BOOTSTRAP_SCHEMA.to_string(),
            origin: self.base_url(),
            static_cookie_name: self.static_cookie_name.clone(),
            static_cookie_value: self.static_cookie_secret.clone(),
            api_capability_token: self.api_capability_token.clone(),
        }
    }

    /// Poll static Control Room readiness THROUGH the authorized window bridge
    /// (`GET http://127.0.0.1:<bridge_port>/`) authenticated with this bridge's
    /// own private static cookie, with no proxy and no redirects, until `timeout`
    /// expires so transient startup races recover cleanly while external
    /// unauthenticated `GET /` ALWAYS receives `403 Forbidden`.
    pub fn verify_static_root_ready(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let url = self.web_url();
        let cookie_header = self.session_bootstrap().to_static_cookie_header_value();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let attempt_timeout = remaining
                .min(Duration::from_secs(2))
                .max(Duration::from_millis(100));
            if let Ok(client) = reqwest::blocking::Client::builder()
                .no_proxy()
                .timeout(attempt_timeout)
                .redirect(reqwest::redirect::Policy::none())
                .build()
            {
                if let Ok(response) = client
                    .get(&url)
                    .header(reqwest::header::COOKIE, &cookie_header)
                    .send()
                {
                    if response.status().is_success() {
                        return true;
                    }
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            thread::sleep(remaining.min(Duration::from_millis(50)));
        }
    }
}

impl Drop for LocalAuthorizedWindowBridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.active_relay_sockets.shutdown_all();
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], self.port)),
            Duration::from_millis(50),
        );
        if let Some(handle) = self.accept_thread.take() {
            if handle.thread().id() != thread::current().id() {
                let _ = handle.join();
            }
        }
        let workers = {
            let mut list = self
                .workers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            std::mem::take(&mut *list)
        };
        let current = thread::current().id();
        for worker in workers {
            if worker.thread().id() != current {
                let _ = worker.join();
            }
        }
    }
}

#[derive(Clone, Copy)]
enum TimeoutMode {
    FixedDeadline(Instant),
    RenewableIdle {
        idle: Duration,
        last_progress: Instant,
    },
}

/// Cancellable TCP I/O wrapper that enforces either a fixed deadline (e.g.
/// HTTPS handshake + header reception) or a renewable idle timeout between
/// chunks, while polling `stop` at `<= BRIDGE_STOP_POLL_SLICE` intervals so
/// dropping the bridge cancels in-flight stalled I/O promptly.
struct CancellableTcpIo<'a> {
    tcp: TcpStream,
    stop: &'a AtomicBool,
    mode: TimeoutMode,
}

impl<'a> CancellableTcpIo<'a> {
    fn new_fixed_deadline_at(tcp: TcpStream, stop: &'a AtomicBool, deadline: Instant) -> Self {
        Self {
            tcp,
            stop,
            mode: TimeoutMode::FixedDeadline(deadline),
        }
    }

    fn new_renewable_idle(tcp: TcpStream, stop: &'a AtomicBool, idle: Duration) -> Self {
        Self {
            tcp,
            stop,
            mode: TimeoutMode::RenewableIdle {
                idle,
                last_progress: Instant::now(),
            },
        }
    }

    fn switch_to_fixed_deadline_at(&mut self, deadline: Instant) {
        self.mode = TimeoutMode::FixedDeadline(deadline);
    }

    fn switch_to_renewable_idle(&mut self, idle: Duration) {
        self.mode = TimeoutMode::RenewableIdle {
            idle,
            last_progress: Instant::now(),
        };
    }

    fn note_progress(&mut self) {
        if let TimeoutMode::RenewableIdle { last_progress, .. } = &mut self.mode {
            *last_progress = Instant::now();
        }
    }

    fn remaining_timeout(&self) -> Option<Duration> {
        let remaining = match self.mode {
            TimeoutMode::FixedDeadline(deadline) => {
                deadline.saturating_duration_since(Instant::now())
            }
            TimeoutMode::RenewableIdle {
                idle,
                last_progress,
            } => idle.saturating_sub(last_progress.elapsed()),
        };
        if remaining.is_zero() {
            None
        } else {
            Some(remaining)
        }
    }

    fn tcp_ref(&self) -> &TcpStream {
        &self.tcp
    }

    fn tcp_mut(&mut self) -> &mut TcpStream {
        &mut self.tcp
    }

    fn into_inner(self) -> TcpStream {
        self.tcp
    }
}

impl Read for CancellableTcpIo<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.stop.load(Ordering::Acquire) {
                return Err(std::io::Error::new(
                    ErrorKind::ConnectionAborted,
                    "window bridge I/O cancelled during shutdown",
                ));
            }
            let Some(remaining) = self.remaining_timeout() else {
                return Err(std::io::Error::new(
                    ErrorKind::TimedOut,
                    "window bridge socket read timed out",
                ));
            };
            let slice = remaining
                .min(BRIDGE_STOP_POLL_SLICE)
                .max(Duration::from_millis(10));
            let _ = self.tcp.set_read_timeout(Some(slice));
            match self.tcp.read(buf) {
                Ok(n) => return Ok(n),
                Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    continue;
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
    }
}

impl Write for CancellableTcpIo<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        loop {
            if self.stop.load(Ordering::Acquire) {
                return Err(std::io::Error::new(
                    ErrorKind::ConnectionAborted,
                    "window bridge I/O cancelled during shutdown",
                ));
            }
            let Some(remaining) = self.remaining_timeout() else {
                return Err(std::io::Error::new(
                    ErrorKind::TimedOut,
                    "window bridge socket write timed out",
                ));
            };
            let slice = remaining
                .min(BRIDGE_STOP_POLL_SLICE)
                .max(Duration::from_millis(10));
            let _ = self.tcp.set_write_timeout(Some(slice));
            match self.tcp.write(buf) {
                Ok(n) => {
                    if n > 0 {
                        self.note_progress();
                    }
                    return Ok(n);
                }
                Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    continue;
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.tcp.flush()
    }
}

/// Wrapper around `CancellableTcpIo` for client request reading that renews its
/// idle timer whenever bytes arrive.
struct RenewingClientTcpIo<'a>(CancellableTcpIo<'a>);

impl<'a> RenewingClientTcpIo<'a> {
    fn new(tcp: TcpStream, stop: &'a AtomicBool, idle: Duration) -> Self {
        Self(CancellableTcpIo::new_renewable_idle(tcp, stop, idle))
    }

    fn tcp_ref(&self) -> &TcpStream {
        self.0.tcp_ref()
    }

    fn tcp_mut(&mut self) -> &mut TcpStream {
        self.0.tcp_mut()
    }

    fn into_inner(self) -> TcpStream {
        self.0.into_inner()
    }
}

impl Read for RenewingClientTcpIo<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.read(buf)?;
        if n > 0 {
            self.0.note_progress();
        }
        Ok(n)
    }
}

/// Wrapper around `rustls::StreamOwned` that renews the idle-between-chunks
/// deadline strictly when decrypted application bytes (`n > 0`) arrive.
struct IdleRenewingTlsStream<'a>(
    rustls::StreamOwned<rustls::ClientConnection, CancellableTcpIo<'a>>,
);

impl<'a> IdleRenewingTlsStream<'a> {
    fn switch_to_fixed_deadline_at(&mut self, deadline: Instant) {
        self.0.sock.switch_to_fixed_deadline_at(deadline);
    }

    fn switch_to_renewable_idle(&mut self, idle: Duration) {
        self.0.sock.switch_to_renewable_idle(idle);
    }
}

impl Read for IdleRenewingTlsStream<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.read(buf)?;
        if n > 0 {
            self.0.sock.note_progress();
        }
        Ok(n)
    }
}

impl Write for IdleRenewingTlsStream<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

fn constant_time_eq_32(left: &[u8; 32], right: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= left[i] ^ right[i];
    }
    diff == 0
}

fn secret_matches_sha256(candidate: &str, expected_sha256: &[u8; 32]) -> bool {
    let digest: [u8; 32] = Sha256::digest(candidate.as_bytes()).into();
    constant_time_eq_32(&digest, expected_sha256)
}

fn is_allowed_bridge_host(host: &str, bridge_port: u16) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    lower == format!("127.0.0.1:{bridge_port}") || lower == format!("localhost:{bridge_port}")
}

fn is_allowed_bridge_origin(origin: &str, bridge_port: u16) -> bool {
    let lower = origin.trim().to_ascii_lowercase();
    lower == format!("http://127.0.0.1:{bridge_port}")
        || lower == format!("http://localhost:{bridge_port}")
        || lower == "tauri://localhost"
        || lower == "http://tauri.localhost"
        || lower == "https://tauri.localhost"
}

fn is_window_bridge_cookie_key(key: &str) -> bool {
    key == LEGACY_WINDOW_BRIDGE_COOKIE_NAME
        || key.starts_with(LEGACY_WINDOW_BRIDGE_COOKIE_PREFIX)
        || key.starts_with(WINDOW_BRIDGE_STATIC_COOKIE_PREFIX)
}

fn extract_bridge_cookie<'a>(headers: &'a [(String, String)], cookie_name: &str) -> Option<&'a str> {
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("cookie") {
            continue;
        }
        for part in value.split(';') {
            let trimmed = part.trim();
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim() == cookie_name {
                    return Some(v.trim());
                }
            }
        }
    }
    None
}

fn strip_bridge_cookies(cookie_header: &str) -> Option<String> {
    let kept: Vec<&str> = cookie_header
        .split(';')
        .map(str::trim)
        .filter(|part| {
            !part.is_empty()
                && part
                    .split_once('=')
                    .is_none_or(|(k, _)| !is_window_bridge_cookie_key(k.trim()))
        })
        .collect();
    if kept.is_empty() {
        None
    } else {
        Some(kept.join("; "))
    }
}

fn extract_bearer_token(headers: &[(String, String)]) -> Option<&str> {
    let raw = optional_single_header(headers, "authorization").ok()??;
    let (scheme, rest) = raw.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = rest.trim();
    if token.is_empty() || token.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    Some(token)
}

fn verify_ws_auth_subprotocol(
    headers: &[(String, String)],
    expected_capability_sha256: &[u8; 32],
) -> bool {
    let mut auth_tokens: Vec<&str> = Vec::new();
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("sec-websocket-protocol") {
            continue;
        }
        for token in value.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            if token
                .to_ascii_lowercase()
                .starts_with(WS_AUTH_SUBPROTOCOL_ANY_PREFIX)
            {
                auth_tokens.push(token);
            }
        }
    }
    if auth_tokens.len() != 1 {
        return false;
    }
    let Some(encoded) = auth_tokens[0].strip_prefix(WS_AUTH_SUBPROTOCOL_B64_PREFIX) else {
        return false;
    };
    if encoded.is_empty() {
        return false;
    }
    let Ok(decoded) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(encoded.as_bytes())
    else {
        return false;
    };
    let digest: [u8; 32] = Sha256::digest(&decoded).into();
    constant_time_eq_32(&digest, expected_capability_sha256)
}

fn strip_ws_auth_subprotocols(value: &str) -> Option<String> {
    let kept: Vec<&str> = value
        .split(',')
        .map(str::trim)
        .filter(|token| {
            !token.is_empty()
                && !token
                    .to_ascii_lowercase()
                    .starts_with(WS_AUTH_SUBPROTOCOL_ANY_PREFIX)
        })
        .collect();
    if kept.is_empty() {
        None
    } else {
        Some(kept.join(", "))
    }
}

fn percent_decode_static_path_strict(raw_path: &str) -> Option<String> {
    let bytes = raw_path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            let decoded = ((hi << 4) | lo) as u8;
            if decoded == b'/'
                || decoded == b'\\'
                || decoded == 0
                || decoded < 0x20
                || decoded == 0x7f
            {
                return None;
            }
            out.push(decoded);
            i += 3;
        } else {
            if bytes[i] == b'\\' || bytes[i] == 0 || bytes[i] < 0x20 || bytes[i] == 0x7f {
                return None;
            }
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Returns `true` for API, health, OpenAPI, WebSocket, or ambiguous/traversal
/// paths that MUST require `api_capability_token` and can NEVER be unlocked by
/// `static_cookie` alone.
fn is_bridge_api_or_sensitive_path(target: &str) -> bool {
    let raw_path = target
        .split(['?', '#'])
        .next()
        .unwrap_or_default();
    if !raw_path.starts_with('/') || raw_path.contains("//") {
        return true;
    }
    let Some(decoded) = percent_decode_static_path_strict(raw_path) else {
        return true;
    };
    if decoded.contains("//") {
        return true;
    }
    let mut first_segment: Option<String> = None;
    for segment in decoded.split('/') {
        if segment.is_empty() {
            continue;
        }
        if segment == "." || segment == ".." {
            return true;
        }
        if first_segment.is_none() {
            first_segment = Some(segment.to_ascii_lowercase());
        }
    }
    matches!(
        first_segment.as_deref(),
        Some("v1" | "v2" | "openapi.json" | "healthz" | "readyz" | "metrics" | "ws")
    )
}

struct ParsedClientRequestHead {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

enum ClientBodyError {
    PayloadTooLarge,
    MalformedOrClosed,
}

fn read_client_request_head<R: BufRead>(reader: &mut R) -> Result<ParsedClientRequestHead> {
    let mut header_buf = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line)?;
        if n == 0 {
            bail!("client closed connection before sending HTTP request headers");
        }
        header_buf.extend_from_slice(&line);
        if header_buf.len() > MAX_BRIDGE_REQUEST_HEADER_BYTES {
            bail!("client HTTP request headers exceed limit");
        }
        if header_buf.ends_with(b"\r\n\r\n") || header_buf.ends_with(b"\n\n") {
            break;
        }
    }
    let headers_raw =
        std::str::from_utf8(&header_buf).context("client HTTP headers are not UTF-8")?;
    let first_line = headers_raw
        .lines()
        .next()
        .context("client HTTP request line missing")?;
    let mut parts = first_line.split_whitespace();
    let method = parts
        .next()
        .context("client HTTP method missing")?
        .to_string();
    let target = parts
        .next()
        .context("client HTTP target missing")?
        .to_string();
    let version = parts.next().context("client HTTP version missing")?;
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        bail!("unsupported client HTTP version '{version}'");
    }
    if !target.starts_with('/') || target.contains(['\r', '\n', ' ']) {
        bail!("invalid client HTTP request target '{target}'");
    }
    let headers = parse_header_lines(headers_raw);
    Ok(ParsedClientRequestHead {
        method,
        target,
        headers,
    })
}

fn read_client_request_body<R: BufRead>(
    reader: &mut R,
    headers: &[(String, String)],
) -> std::result::Result<Vec<u8>, ClientBodyError> {
    let is_chunked = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding"))
        .any(|(_, v)| {
            v.split(',')
                .any(|t| t.trim().eq_ignore_ascii_case("chunked"))
        });

    let mut body = Vec::new();
    if is_chunked {
        loop {
            let mut size_line = String::new();
            let n = reader
                .read_line(&mut size_line)
                .map_err(|_| ClientBodyError::MalformedOrClosed)?;
            if n == 0 {
                return Err(ClientBodyError::MalformedOrClosed);
            }
            let size_hex = size_line
                .split(';')
                .next()
                .ok_or(ClientBodyError::MalformedOrClosed)?
                .trim();
            let chunk_size = usize::from_str_radix(size_hex, 16)
                .map_err(|_| ClientBodyError::MalformedOrClosed)?;
            if chunk_size == 0 {
                loop {
                    let mut trailer = String::new();
                    let t = reader
                        .read_line(&mut trailer)
                        .map_err(|_| ClientBodyError::MalformedOrClosed)?;
                    if t == 0 || trailer == "\r\n" || trailer == "\n" {
                        break;
                    }
                }
                break;
            }
            if body
                .len()
                .checked_add(chunk_size)
                .is_none_or(|t| t > MAX_BRIDGE_REQUEST_BODY_BYTES)
            {
                return Err(ClientBodyError::PayloadTooLarge);
            }
            let start = body.len();
            body.resize(start + chunk_size, 0);
            reader
                .read_exact(&mut body[start..])
                .map_err(|_| ClientBodyError::MalformedOrClosed)?;
            let mut crlf = [0u8; 2];
            reader
                .read_exact(&mut crlf)
                .map_err(|_| ClientBodyError::MalformedOrClosed)?;
            if &crlf != b"\r\n" {
                return Err(ClientBodyError::MalformedOrClosed);
            }
        }
    } else if let Some(len_str) = optional_single_header(headers, "content-length")
        .map_err(|_| ClientBodyError::MalformedOrClosed)?
    {
        let len_u64 = len_str
            .parse::<u64>()
            .map_err(|_| ClientBodyError::MalformedOrClosed)?;
        if len_u64 > MAX_BRIDGE_REQUEST_BODY_BYTES as u64 {
            return Err(ClientBodyError::PayloadTooLarge);
        }
        let len = len_u64 as usize;
        body.resize(len, 0);
        reader
            .read_exact(&mut body)
            .map_err(|_| ClientBodyError::MalformedOrClosed)?;
    }

    Ok(body)
}

fn write_simple_json_response(
    stream: &mut TcpStream,
    status_line: &str,
    code: &str,
    message: &str,
) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let body = serde_json::json!({ "code": code, "message": message }).to_string();
    let resp = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "OK",
    }
}

fn status_forbids_content_length_and_body(status: u16) -> bool {
    (100..200).contains(&status) || status == 204 || status == 304
}

#[derive(Debug)]
struct BlockingHelperSaturatedError(&'static str);

impl std::fmt::Display for BlockingHelperSaturatedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for BlockingHelperSaturatedError {}

struct BlockingHelperLimiter {
    in_flight: AtomicUsize,
    max_concurrent: usize,
}

struct BlockingHelperPermit(&'static BlockingHelperLimiter);

impl Drop for BlockingHelperPermit {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
}

impl BlockingHelperLimiter {
    const fn new(max_concurrent: usize) -> Self {
        Self {
            in_flight: AtomicUsize::new(0),
            max_concurrent,
        }
    }

    fn try_acquire(&'static self, limit_override: Option<usize>) -> Option<BlockingHelperPermit> {
        let cap = limit_override.unwrap_or(self.max_concurrent).max(1);
        let mut current = self.in_flight.load(Ordering::Acquire);
        loop {
            if current >= cap {
                return None;
            }
            match self.in_flight.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(BlockingHelperPermit(self)),
                Err(observed) => current = observed,
            }
        }
    }

    #[cfg(test)]
    fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::Acquire)
    }
}

static DNS_RESOLVER_LIMITER: BlockingHelperLimiter =
    BlockingHelperLimiter::new(MAX_CONCURRENT_DNS_RESOLVERS);

#[cfg(not(unix))]
static FALLBACK_CONNECT_LIMITER: BlockingHelperLimiter =
    BlockingHelperLimiter::new(MAX_CONCURRENT_FALLBACK_CONNECTORS);

fn is_timeout_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io_err| io_err.kind() == ErrorKind::TimedOut)
    })
}

fn is_saturated_error(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.downcast_ref::<BlockingHelperSaturatedError>().is_some())
}

fn handle_bridge_connection(stream: TcpStream, state: &WindowBridgeState) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_write_timeout(Some(BRIDGE_CLIENT_IDLE_TIMEOUT));

    let client_io = RenewingClientTcpIo::new(stream, &state.stop, BRIDGE_CLIENT_IDLE_TIMEOUT);
    let mut client_reader = BufReader::new(client_io);
    let head = match read_client_request_head(&mut client_reader) {
        Ok(req) => req,
        Err(_) => return,
    };

    // 1. Strict Host header check (prevents DNS rebinding).
    let host_ok = optional_single_header(&head.headers, "host")
        .ok()
        .flatten()
        .is_some_and(|host| is_allowed_bridge_host(host, state.bridge_port));
    if !host_ok {
        write_simple_json_response(
            client_reader.get_mut().tcp_mut(),
            "403 Forbidden",
            "window_bridge_host_forbidden",
            "Host header does not match this local authorized window bridge",
        );
        return;
    }

    // 2. Strict Origin header check (blocks cross-origin fetch/WS from foreign tabs).
    for (name, value) in &head.headers {
        if name.eq_ignore_ascii_case("origin")
            && !is_allowed_bridge_origin(value, state.bridge_port)
        {
            write_simple_json_response(
                client_reader.get_mut().tcp_mut(),
                "403 Forbidden",
                "window_bridge_origin_forbidden",
                "Cross-origin request rejected by local authorized window bridge",
            );
            return;
        }
    }

    // 3. Strict Sec-Fetch-Site check (blocks cross-site/other-port browser fetches
    //    and fails closed on duplicate/empty/ambiguous Sec-Fetch-Site headers).
    match optional_single_header(&head.headers, "sec-fetch-site") {
        Ok(None) => {}
        Ok(Some(fetch_site))
            if matches!(
                fetch_site.to_ascii_lowercase().as_str(),
                "same-origin" | "none"
            ) => {}
        Ok(Some(_)) | Err(_) => {
            write_simple_json_response(
                client_reader.get_mut().tcp_mut(),
                "403 Forbidden",
                "window_bridge_cross_site_forbidden",
                "Cross-site or malformed Sec-Fetch-Site request rejected by local authorized window bridge",
            );
            return;
        }
    }

    let is_ws_upgrade = head.method.eq_ignore_ascii_case("GET")
        && head
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("upgrade") && v.eq_ignore_ascii_case("websocket"))
        && head.headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("connection")
                && v.split(',')
                    .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
        });

    // 4. Split authorization:
    //    - WebSocket upgrade: MUST present `api_capability_token` via
    //      `Sec-WebSocket-Protocol: fullmag.auth.b64.<b64url_no_pad(token)>`.
    //      `static_cookie` is NEVER sufficient for WS.
    //    - API/sensitive paths or non-GET/HEAD methods: MUST present
    //      `Authorization: Bearer <api_capability_token>`.
    //      `static_cookie` is NEVER sufficient for API requests.
    //    - Read-only static UI assets (`GET`/`HEAD` on non-API paths): accept
    //      pre-seeded `static_cookie` OR `Authorization: Bearer <api_capability_token>`.
    //      This bridge NEVER mints or refreshes Set-Cookie over HTTP.
    if is_ws_upgrade {
        if !verify_ws_auth_subprotocol(&head.headers, &state.api_capability_sha256) {
            write_simple_json_response(
                client_reader.get_mut().tcp_mut(),
                "403 Forbidden",
                "window_bridge_ws_capability_required",
                "Origin-bound window bridge capability subprotocol is required for WebSocket upgrades",
            );
            return;
        }
        let client_leftover = client_reader.buffer().to_vec();
        let client_stream = client_reader.into_inner().into_inner();
        handle_websocket_upgrade(client_stream, client_leftover, &head, state);
        return;
    }

    let bearer_valid = extract_bearer_token(&head.headers)
        .is_some_and(|token| secret_matches_sha256(token, &state.api_capability_sha256));
    let is_read_only_static = (head.method.eq_ignore_ascii_case("GET")
        || head.method.eq_ignore_ascii_case("HEAD"))
        && !is_bridge_api_or_sensitive_path(&head.target);

    if is_read_only_static {
        let static_cookie_valid = extract_bridge_cookie(&head.headers, &state.static_cookie_name)
            .is_some_and(|cookie| {
                secret_matches_sha256(cookie, &state.static_cookie_secret_sha256)
            });
        if !static_cookie_valid && !bearer_valid {
            write_simple_json_response(
                client_reader.get_mut().tcp_mut(),
                "403 Forbidden",
                "window_bridge_static_session_required",
                "Pre-seeded window bridge static session cookie is required for Control Room assets",
            );
            return;
        }
    } else if !bearer_valid {
        write_simple_json_response(
            client_reader.get_mut().tcp_mut(),
            "403 Forbidden",
            "window_bridge_api_capability_required",
            "Origin-bound window bridge Bearer capability is required for API requests",
        );
        return;
    }

    let max_body_bytes = max_bridge_body_bytes_for_path(&head.target, state.max_upload_bytes);
    if is_bridge_multipart_upload_path(&head.target) {
        handle_streaming_upload_connection(client_reader, &head, max_body_bytes, state);
        return;
    }

    let body = match read_client_request_body(&mut client_reader, &head.headers) {
        Ok(body) => body,
        Err(ClientBodyError::PayloadTooLarge) => {
            write_simple_json_response(
                client_reader.get_mut().tcp_mut(),
                "413 Payload Too Large",
                "window_bridge_payload_too_large",
                "Request body exceeds 128 MiB local authorized window bridge limit",
            );
            return;
        }
        Err(ClientBodyError::MalformedOrClosed) => return,
    };

    let mut client_stream = client_reader.into_inner().into_inner();
    handle_http_forward(&mut client_stream, &head, &body, state);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClientUploadBodyFraming {
    None,
    ContentLength(u64),
    Chunked,
}

enum StreamUploadError {
    PayloadTooLarge,
    ClientMalformedOrClosed,
    Upstream(anyhow::Error),
}

fn parse_client_upload_framing(
    headers: &[(String, String)],
    max_body_bytes: usize,
) -> std::result::Result<ClientUploadBodyFraming, ClientBodyError> {
    let is_chunked = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding"))
        .any(|(_, v)| {
            v.split(',')
                .any(|t| t.trim().eq_ignore_ascii_case("chunked"))
        });
    let content_length = optional_single_header(headers, "content-length")
        .map_err(|_| ClientBodyError::MalformedOrClosed)?;
    if is_chunked && content_length.is_some() {
        return Err(ClientBodyError::MalformedOrClosed);
    }
    if is_chunked {
        return Ok(ClientUploadBodyFraming::Chunked);
    }
    if let Some(len_str) = content_length {
        let len_u64 = len_str
            .parse::<u64>()
            .map_err(|_| ClientBodyError::MalformedOrClosed)?;
        if len_u64 > max_body_bytes as u64 {
            return Err(ClientBodyError::PayloadTooLarge);
        }
        return Ok(ClientUploadBodyFraming::ContentLength(len_u64));
    }
    Ok(ClientUploadBodyFraming::None)
}

fn build_forward_headers(
    request: &ParsedClientRequestHead,
    upstream_is_loopback: bool,
) -> Vec<(String, String)> {
    let mut forward_headers: Vec<(String, String)> = Vec::new();
    for (name, value) in &request.headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host"
                | "authorization"
                | "proxy-authorization"
                | "x-fullmag-api-instance"
                | "connection"
                | "keep-alive"
                | "transfer-encoding"
                | "content-length"
                | "upgrade"
                | "origin"
                | "expect"
        ) || should_strip_local_secret_header(&lower, upstream_is_loopback)
        {
            continue;
        }
        if lower == "cookie" {
            if let Some(stripped) = strip_bridge_cookies(value) {
                forward_headers.push((name.clone(), stripped));
            }
            continue;
        }
        forward_headers.push((name.clone(), value.clone()));
    }
    forward_headers
}

fn build_streaming_upstream_request_head(
    method: &str,
    target: &str,
    host_header: &str,
    extra_headers: &[(String, String)],
    framing: ClientUploadBodyFraming,
    state: &WindowBridgeState,
) -> Result<Vec<u8>> {
    let method_upper = method.trim().to_ascii_uppercase();
    if method_upper.is_empty()
        || !method_upper
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        bail!("invalid HTTP method '{method}'");
    }
    if !target.starts_with('/') || target.contains(['\r', '\n', ' ']) {
        bail!("invalid HTTP request target '{target}'");
    }
    let mut head = format!(
        "{method_upper} {target} HTTP/1.1\r\nHost: {host_header}\r\nAuthorization: Bearer {}\r\nx-fullmag-api-instance: {}\r\nConnection: close\r\n",
        state.bearer_token, state.expected_instance_id
    );
    for (name, value) in extra_headers {
        if name.contains(['\r', '\n']) || value.contains(['\r', '\n']) {
            continue;
        }
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    match framing {
        ClientUploadBodyFraming::ContentLength(len) => {
            head.push_str(&format!("Content-Length: {len}\r\n"));
        }
        ClientUploadBodyFraming::Chunked => {
            head.push_str("Transfer-Encoding: chunked\r\n");
        }
        ClientUploadBodyFraming::None => {
            if matches!(method_upper.as_str(), "POST" | "PUT" | "PATCH") {
                head.push_str("Content-Length: 0\r\n");
            }
        }
    }
    head.push_str("\r\n");
    Ok(head.into_bytes())
}

fn stream_client_upload_body<R, W>(
    client_reader: &mut R,
    framing: ClientUploadBodyFraming,
    max_body_bytes: usize,
    stop: &AtomicBool,
    mut write_chunk: W,
) -> std::result::Result<(), StreamUploadError>
where
    R: BufRead,
    W: FnMut(&[u8]) -> std::io::Result<()>,
{
    let mut buf = vec![0u8; STREAM_COPY_CHUNK_BYTES];
    match framing {
        ClientUploadBodyFraming::None => Ok(()),
        ClientUploadBodyFraming::ContentLength(mut remaining) => {
            while remaining > 0 {
                if stop.load(Ordering::Acquire) {
                    return Err(StreamUploadError::Upstream(anyhow::anyhow!(
                        "window bridge upload cancelled during shutdown"
                    )));
                }
                let to_read = remaining.min(buf.len() as u64) as usize;
                let n = client_reader
                    .read(&mut buf[..to_read])
                    .map_err(|_| StreamUploadError::ClientMalformedOrClosed)?;
                if n == 0 {
                    return Err(StreamUploadError::ClientMalformedOrClosed);
                }
                write_chunk(&buf[..n]).map_err(|err| {
                    StreamUploadError::Upstream(
                        anyhow::Error::new(err)
                            .context("failed streaming upload chunk to upstream"),
                    )
                })?;
                remaining -= n as u64;
            }
            Ok(())
        }
        ClientUploadBodyFraming::Chunked => {
            let mut total_sent: u64 = 0;
            loop {
                if stop.load(Ordering::Acquire) {
                    return Err(StreamUploadError::Upstream(anyhow::anyhow!(
                        "window bridge chunked upload cancelled during shutdown"
                    )));
                }
                let mut size_line = String::new();
                let n = client_reader
                    .read_line(&mut size_line)
                    .map_err(|_| StreamUploadError::ClientMalformedOrClosed)?;
                if n == 0 {
                    return Err(StreamUploadError::ClientMalformedOrClosed);
                }
                let size_hex = size_line
                    .split(';')
                    .next()
                    .ok_or(StreamUploadError::ClientMalformedOrClosed)?
                    .trim();
                let chunk_size = u64::from_str_radix(size_hex, 16)
                    .map_err(|_| StreamUploadError::ClientMalformedOrClosed)?;
                if chunk_size == 0 {
                    loop {
                        let mut trailer = String::new();
                        let t = client_reader
                            .read_line(&mut trailer)
                            .map_err(|_| StreamUploadError::ClientMalformedOrClosed)?;
                        if t == 0 || trailer == "\r\n" || trailer == "\n" {
                            break;
                        }
                    }
                    write_chunk(b"0\r\n\r\n").map_err(|err| {
                        StreamUploadError::Upstream(
                            anyhow::Error::new(err)
                                .context("failed terminating chunked upload to upstream"),
                        )
                    })?;
                    break;
                }
                if total_sent
                    .checked_add(chunk_size)
                    .is_none_or(|t| t > max_body_bytes as u64)
                {
                    return Err(StreamUploadError::PayloadTooLarge);
                }
                let chunk_head = format!("{chunk_size:x}\r\n");
                write_chunk(chunk_head.as_bytes()).map_err(|err| {
                    StreamUploadError::Upstream(
                        anyhow::Error::new(err)
                            .context("failed writing chunk header to upstream"),
                    )
                })?;
                let mut remaining = chunk_size;
                while remaining > 0 {
                    if stop.load(Ordering::Acquire) {
                        return Err(StreamUploadError::Upstream(anyhow::anyhow!(
                            "window bridge chunked upload cancelled during shutdown"
                        )));
                    }
                    let to_read = remaining.min(buf.len() as u64) as usize;
                    let read_n = client_reader
                        .read(&mut buf[..to_read])
                        .map_err(|_| StreamUploadError::ClientMalformedOrClosed)?;
                    if read_n == 0 {
                        return Err(StreamUploadError::ClientMalformedOrClosed);
                    }
                    write_chunk(&buf[..read_n]).map_err(|err| {
                        StreamUploadError::Upstream(
                            anyhow::Error::new(err)
                                .context("failed streaming chunked upload payload to upstream"),
                        )
                    })?;
                    remaining -= read_n as u64;
                }
                let mut crlf = [0u8; 2];
                client_reader
                    .read_exact(&mut crlf)
                    .map_err(|_| StreamUploadError::ClientMalformedOrClosed)?;
                if &crlf != b"\r\n" {
                    return Err(StreamUploadError::ClientMalformedOrClosed);
                }
                write_chunk(b"\r\n").map_err(|err| {
                    StreamUploadError::Upstream(
                        anyhow::Error::new(err)
                            .context("failed writing chunk trailer CRLF to upstream"),
                    )
                })?;
                total_sent += chunk_size;
            }
            Ok(())
        }
    }
}

fn forward_parsed_upstream_response<R: BufRead>(
    client_stream: &mut TcpStream,
    method: &str,
    head: &crate::verified_loopback_http::ParsedHttpResponseHead,
    upstream_reader: &mut R,
    stop: &AtomicBool,
    response_started: &mut bool,
) -> Result<()> {
    match head.framing {
        HttpBodyFraming::NoBody => {
            let known_head_len = if method.eq_ignore_ascii_case("HEAD") {
                optional_single_header(&head.headers, "content-length")?
                    .and_then(|v| v.parse::<u64>().ok())
            } else {
                None
            };
            let mut empty = std::io::empty();
            *response_started = true;
            write_streamed_bridge_response(
                client_stream,
                method,
                head.status_code,
                &head.headers,
                known_head_len,
                &mut empty,
                stop,
            )
        }
        HttpBodyFraming::ContentLength(content_len) => {
            let mut limited = upstream_reader.take(content_len);
            *response_started = true;
            write_streamed_bridge_response(
                client_stream,
                method,
                head.status_code,
                &head.headers,
                Some(content_len),
                &mut limited,
                stop,
            )
        }
        HttpBodyFraming::Chunked => {
            let mut chunked = ChunkedBodyReader::new(upstream_reader);
            *response_started = true;
            write_streamed_bridge_response(
                client_stream,
                method,
                head.status_code,
                &head.headers,
                None,
                &mut chunked,
                stop,
            )?;
            if !chunked.finished_cleanly() {
                bail!("chunked upstream response did not terminate cleanly");
            }
            Ok(())
        }
        HttpBodyFraming::CloseDelimited => {
            *response_started = true;
            write_streamed_bridge_response(
                client_stream,
                method,
                head.status_code,
                &head.headers,
                None,
                upstream_reader,
                stop,
            )
        }
    }
}

fn handle_streaming_upload_connection(
    mut client_reader: BufReader<RenewingClientTcpIo<'_>>,
    request: &ParsedClientRequestHead,
    max_body_bytes: usize,
    state: &WindowBridgeState,
) {
    let framing = match parse_client_upload_framing(&request.headers, max_body_bytes) {
        Ok(framing) => framing,
        Err(ClientBodyError::PayloadTooLarge) => {
            write_simple_json_response(
                client_reader.get_mut().tcp_mut(),
                "413 Payload Too Large",
                "window_bridge_payload_too_large",
                &format!(
                    "Request body exceeds {max_body_bytes} byte local authorized window bridge upload limit"
                ),
            );
            return;
        }
        Err(ClientBodyError::MalformedOrClosed) => return,
    };

    let expects_continue = request.headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("expect") && v.trim().eq_ignore_ascii_case("100-continue")
    });
    if expects_continue {
        let _ = client_reader
            .get_mut()
            .tcp_mut()
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
        let _ = client_reader.get_mut().tcp_mut().flush();
    }

    let upstream_is_loopback = is_loopback_host(&state.upstream.host);
    let forward_headers = build_forward_headers(request, upstream_is_loopback);
    let mut response_started = false;

    let forward_res: std::result::Result<(), StreamUploadError> = if state.upstream.scheme == "http"
    {
        (|| -> std::result::Result<(), StreamUploadError> {
            let Some(mut socket_guard) = state
                .active_relay_sockets
                .register_single(client_reader.get_ref().tcp_ref(), &state.stop)
            else {
                return Ok(());
            };
            let host_header = format_http_host_header(&state.upstream.host, state.upstream.port);
            let req_head = build_streaming_upstream_request_head(
                &request.method,
                &request.target,
                &host_header,
                &forward_headers,
                framing,
                state,
            )
            .map_err(StreamUploadError::Upstream)?;
            let upstream_reader = connect_and_verify_loopback_socket_with_hook(
                &state.upstream.host,
                state.upstream.port,
                &state.expected_instance_id,
                BRIDGE_UPSTREAM_TIMEOUT,
                Some(&state.stop),
                Some(&mut |upstream: &TcpStream| socket_guard.register(upstream, &state.stop)),
            )
            .map_err(StreamUploadError::Upstream)?;
            if !upstream_reader.buffer().is_empty() {
                return Err(StreamUploadError::Upstream(anyhow::anyhow!(
                    "unexpected buffered upstream bytes after loopback /healthz verification"
                )));
            }
            let mut upstream_io = CancellableTcpIo::new_renewable_idle(
                upstream_reader.into_inner(),
                &state.stop,
                BRIDGE_UPSTREAM_TIMEOUT,
            );
            upstream_io.write_all(&req_head).map_err(|err| {
                StreamUploadError::Upstream(
                    anyhow::Error::new(err)
                        .context("failed writing streamed loopback upload headers"),
                )
            })?;
            stream_client_upload_body(
                &mut client_reader,
                framing,
                max_body_bytes,
                &state.stop,
                |chunk| upstream_io.write_all(chunk),
            )?;
            upstream_io.flush().map_err(|err| {
                StreamUploadError::Upstream(
                    anyhow::Error::new(err).context("failed flushing streamed loopback upload"),
                )
            })?;

            let mut upstream_buf = BufReader::new(RenewingClientTcpIo::new(
                upstream_io.into_inner(),
                &state.stop,
                BRIDGE_UPSTREAM_TIMEOUT,
            ));
            let resp_head = read_http_response_head_from_reader(&mut upstream_buf, &request.method)
                .context("failed reading loopback streaming upload response headers")
                .map_err(StreamUploadError::Upstream)?;
            validate_non_followed_redirect_status(resp_head.status_code, &resp_head.headers, true)
                .map_err(StreamUploadError::Upstream)?;
            if let Some(observed) =
                optional_single_header(&resp_head.headers, "x-fullmag-api-instance")
                    .map_err(StreamUploadError::Upstream)?
            {
                if observed != state.expected_instance_id {
                    return Err(StreamUploadError::Upstream(anyhow::anyhow!(
                        "loopback upstream x-fullmag-api-instance '{observed}' differs from expected '{}'",
                        state.expected_instance_id
                    )));
                }
            }
            forward_parsed_upstream_response(
                client_reader.get_mut().tcp_mut(),
                &request.method,
                &resp_head,
                &mut upstream_buf,
                &state.stop,
                &mut response_started,
            )
            .map_err(StreamUploadError::Upstream)
        })()
    } else {
        (|| -> std::result::Result<(), StreamUploadError> {
            if state.stop.load(Ordering::Acquire) {
                return Err(StreamUploadError::Upstream(anyhow::anyhow!(
                    "HTTPS window bridge upload cancelled during shutdown"
                )));
            }
            let tls_config = build_verified_tls_client_config()
                .context("failed to build verified TLS configuration for HTTPS window bridge")
                .map_err(StreamUploadError::Upstream)?;
            let server_name = rustls_pki_types::ServerName::try_from(state.upstream.host.clone())
                .map_err(|err| {
                    StreamUploadError::Upstream(anyhow::anyhow!(
                        "invalid HTTPS upstream server name: {err}"
                    ))
                })?;
            let mut tls_conn = rustls::ClientConnection::new(tls_config, server_name)
                .context("failed to create rustls ClientConnection for HTTPS window bridge")
                .map_err(StreamUploadError::Upstream)?;
            let host_header = format_https_host_header(&state.upstream.host, state.upstream.port);
            let req_head = build_streaming_upstream_request_head(
                &request.method,
                &request.target,
                &host_header,
                &forward_headers,
                framing,
                state,
            )
            .map_err(StreamUploadError::Upstream)?;

            let connect_deadline = Instant::now() + state.timeouts.https_connect;
            let upstream_tcp = connect_upstream_tcp_for_tls_cancellable(
                &state.upstream.host,
                state.upstream.port,
                connect_deadline,
                &state.stop,
            )
            .map_err(StreamUploadError::Upstream)?;
            let _ = upstream_tcp.set_nodelay(true);

            let mut cancellable_io = CancellableTcpIo::new_fixed_deadline_at(
                upstream_tcp,
                &state.stop,
                connect_deadline,
            );
            complete_tls_handshake_cancellable(&mut tls_conn, &mut cancellable_io)
                .context("failed to complete verified TLS handshake for HTTPS window bridge")
                .map_err(StreamUploadError::Upstream)?;

            cancellable_io.switch_to_renewable_idle(state.timeouts.https_idle);
            let mut tls_stream =
                IdleRenewingTlsStream(rustls::StreamOwned::new(tls_conn, cancellable_io));
            write_all_tls_streaming(&mut tls_stream, &req_head, &state.stop)
                .context("failed writing verified HTTPS streaming upload headers")
                .map_err(StreamUploadError::Upstream)?;
            stream_client_upload_body(
                &mut client_reader,
                framing,
                max_body_bytes,
                &state.stop,
                |chunk| write_all_tls_streaming(&mut tls_stream, chunk, &state.stop),
            )?;
            tls_stream.flush().map_err(|err| {
                StreamUploadError::Upstream(
                    anyhow::Error::new(err).context("failed flushing verified HTTPS upload"),
                )
            })?;

            tls_stream.switch_to_fixed_deadline_at(Instant::now() + state.timeouts.https_header);
            let mut tls_reader = BufReader::new(tls_stream);
            let resp_head = read_http_response_head_from_reader(&mut tls_reader, &request.method)
                .context("failed reading HTTPS window bridge upload response headers")
                .map_err(StreamUploadError::Upstream)?;
            validate_non_followed_redirect_status(resp_head.status_code, &resp_head.headers, true)
                .map_err(StreamUploadError::Upstream)?;
            if let Some(observed) =
                optional_single_header(&resp_head.headers, "x-fullmag-api-instance")
                    .map_err(StreamUploadError::Upstream)?
            {
                if observed != state.expected_instance_id {
                    return Err(StreamUploadError::Upstream(anyhow::anyhow!(
                        "HTTPS upstream x-fullmag-api-instance '{observed}' differs from expected '{}'",
                        state.expected_instance_id
                    )));
                }
            }
            tls_reader
                .get_mut()
                .switch_to_renewable_idle(state.timeouts.https_idle);
            forward_parsed_upstream_response(
                client_reader.get_mut().tcp_mut(),
                &request.method,
                &resp_head,
                &mut tls_reader,
                &state.stop,
                &mut response_started,
            )
            .map_err(StreamUploadError::Upstream)
        })()
    };

    let mut client_stream = client_reader.into_inner().into_inner();
    match forward_res {
        Ok(()) | Err(StreamUploadError::ClientMalformedOrClosed) => {}
        Err(StreamUploadError::PayloadTooLarge) => {
            if !response_started && !state.stop.load(Ordering::Acquire) {
                write_simple_json_response(
                    &mut client_stream,
                    "413 Payload Too Large",
                    "window_bridge_payload_too_large",
                    &format!(
                        "Request body exceeds {max_body_bytes} byte local authorized window bridge upload limit"
                    ),
                );
            }
        }
        Err(StreamUploadError::Upstream(error)) => {
            if !response_started && !state.stop.load(Ordering::Acquire) {
                if is_timeout_error(&error) {
                    write_simple_json_response(
                        &mut client_stream,
                        "504 Gateway Timeout",
                        "window_bridge_upstream_timeout",
                        &format!("Pinned Fullmag API upstream timed out: {error}"),
                    );
                } else if is_saturated_error(&error) {
                    write_simple_json_response(
                        &mut client_stream,
                        "503 Service Unavailable",
                        "window_bridge_upstream_saturated",
                        &format!(
                            "Pinned Fullmag API upstream helper concurrency limit reached: {error}"
                        ),
                    );
                } else {
                    write_simple_json_response(
                        &mut client_stream,
                        "502 Bad Gateway",
                        "window_bridge_upstream_failed",
                        &format!("Pinned Fullmag API verification or forwarding failed: {error}"),
                    );
                }
            }
        }
    }
}

fn should_strip_local_secret_header(lower_name: &str, upstream_is_loopback: bool) -> bool {
    !upstream_is_loopback
        && matches!(
            lower_name,
            "x-fullmag-authoring-pin"
                | "x-fullmag-operator-token"
                | "x-fullmag-compute-operator-token"
        )
}

fn is_bridge_set_cookie_header(lower_name: &str, value: &str) -> bool {
    if lower_name != "set-cookie" {
        return false;
    }
    value
        .split_once('=')
        .is_some_and(|(key, _)| is_window_bridge_cookie_key(key.trim()))
}

fn write_all_cancellable(
    stream: &mut TcpStream,
    mut bytes: &[u8],
    stop: &AtomicBool,
    idle_timeout: Duration,
) -> std::io::Result<()> {
    let mut last_progress = Instant::now();
    while !bytes.is_empty() {
        if stop.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                ErrorKind::ConnectionAborted,
                "window bridge response write cancelled during shutdown",
            ));
        }
        let remaining = idle_timeout.saturating_sub(last_progress.elapsed());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "window bridge client write timed out",
            ));
        }
        let slice = remaining
            .min(BRIDGE_STOP_POLL_SLICE)
            .max(Duration::from_millis(10));
        let _ = stream.set_write_timeout(Some(slice));
        match stream.write(bytes) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    ErrorKind::WriteZero,
                    "window bridge client socket closed while writing response",
                ));
            }
            Ok(n) => {
                bytes = &bytes[n..];
                last_progress = Instant::now();
            }
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                continue;
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn write_streamed_bridge_response(
    client_stream: &mut TcpStream,
    request_method: &str,
    status: u16,
    upstream_headers: &[(String, String)],
    known_content_length: Option<u64>,
    body_reader: &mut dyn Read,
    stop: &AtomicBool,
) -> Result<()> {
    let no_body_status = status_forbids_content_length_and_body(status);
    let is_head = request_method.eq_ignore_ascii_case("HEAD");
    let use_chunked_output = !no_body_status && !is_head && known_content_length.is_none();

    let mut head = format!("HTTP/1.1 {} {}\r\n", status, reason_phrase(status));
    for (name, value) in upstream_headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "connection" | "keep-alive" | "transfer-encoding" | "content-length"
        ) || is_bridge_set_cookie_header(&lower, value)
        {
            continue;
        }
        if name.contains(['\r', '\n']) || value.contains(['\r', '\n']) {
            continue;
        }
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    if !no_body_status {
        if let Some(len) = known_content_length {
            head.push_str(&format!("Content-Length: {len}\r\n"));
        } else if use_chunked_output {
            head.push_str("Transfer-Encoding: chunked\r\n");
        }
    }
    head.push_str("Connection: close\r\n\r\n");

    write_all_cancellable(client_stream, head.as_bytes(), stop, BRIDGE_CLIENT_IDLE_TIMEOUT)
        .context("failed to write bridge HTTP response headers")?;

    if no_body_status || is_head {
        client_stream.flush()?;
        return Ok(());
    }

    let mut buf = vec![0u8; STREAM_COPY_CHUNK_BYTES];
    let mut total_copied: u64 = 0;
    loop {
        if stop.load(Ordering::Acquire) {
            bail!("window bridge stopped during response streaming");
        }
        match body_reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                total_copied = total_copied.saturating_add(n as u64);
                if use_chunked_output {
                    let chunk_head = format!("{n:x}\r\n");
                    write_all_cancellable(
                        client_stream,
                        chunk_head.as_bytes(),
                        stop,
                        BRIDGE_CLIENT_IDLE_TIMEOUT,
                    )?;
                    write_all_cancellable(
                        client_stream,
                        &buf[..n],
                        stop,
                        BRIDGE_CLIENT_IDLE_TIMEOUT,
                    )?;
                    write_all_cancellable(
                        client_stream,
                        b"\r\n",
                        stop,
                        BRIDGE_CLIENT_IDLE_TIMEOUT,
                    )?;
                } else {
                    write_all_cancellable(
                        client_stream,
                        &buf[..n],
                        stop,
                        BRIDGE_CLIENT_IDLE_TIMEOUT,
                    )?;
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err).context("failed reading upstream streamed response body"),
        }
    }

    if let Some(expected_len) = known_content_length {
        if total_copied != expected_len {
            bail!(
                "upstream response truncated (expected {expected_len} bytes, streamed {total_copied})"
            );
        }
    } else if use_chunked_output {
        write_all_cancellable(
            client_stream,
            b"0\r\n\r\n",
            stop,
            BRIDGE_CLIENT_IDLE_TIMEOUT,
        )?;
    }

    client_stream.flush()?;
    Ok(())
}

fn handle_http_forward(
    client_stream: &mut TcpStream,
    request: &ParsedClientRequestHead,
    request_body: &[u8],
    state: &WindowBridgeState,
) {
    let upstream_url = format!("{}{}", state.upstream.base_url(), request.target);
    let upstream_is_loopback = is_loopback_host(&state.upstream.host);
    let forward_headers = build_forward_headers(request, upstream_is_loopback);

    let body_slice = (!request_body.is_empty()).then_some(request_body);
    let mut response_started = false;
    let forward_res = if state.upstream.scheme == "http" {
        let Some(mut socket_guard) = state
            .active_relay_sockets
            .register_single(client_stream, &state.stop)
        else {
            return;
        };
        state
            .loopback_client
            .send_streaming_with_redirect_policy_cancellable_with_hook(
                &request.method,
                &upstream_url,
                &forward_headers,
                body_slice,
                &state.bearer_token,
                &state.expected_instance_id,
                BRIDGE_UPSTREAM_TIMEOUT,
                true,
                Some(&state.stop),
                Some(&mut |upstream: &TcpStream| socket_guard.register(upstream, &state.stop)),
                |status, headers, known_len, body_reader| {
                    response_started = true;
                    write_streamed_bridge_response(
                        client_stream,
                        &request.method,
                        status,
                        headers,
                        known_len,
                        body_reader,
                        &state.stop,
                    )
                },
            )
    } else {
        send_verified_https_bridge_request_streaming(
            &request.method,
            &request.target,
            &forward_headers,
            body_slice,
            state,
            |status, headers, known_len, body_reader| {
                response_started = true;
                write_streamed_bridge_response(
                    client_stream,
                    &request.method,
                    status,
                    headers,
                    known_len,
                    body_reader,
                    &state.stop,
                )
            },
        )
    };

    if let Err(error) = forward_res {
        if !response_started && !state.stop.load(Ordering::Acquire) {
            if is_timeout_error(&error) {
                write_simple_json_response(
                    client_stream,
                    "504 Gateway Timeout",
                    "window_bridge_upstream_timeout",
                    &format!("Pinned Fullmag API upstream timed out: {error}"),
                );
            } else if is_saturated_error(&error) {
                write_simple_json_response(
                    client_stream,
                    "503 Service Unavailable",
                    "window_bridge_upstream_saturated",
                    &format!("Pinned Fullmag API upstream helper concurrency limit reached: {error}"),
                );
            } else {
                write_simple_json_response(
                    client_stream,
                    "502 Bad Gateway",
                    "window_bridge_upstream_failed",
                    &format!("Pinned Fullmag API verification or forwarding failed: {error}"),
                );
            }
        }
    }
}

fn format_https_host_header(host: &str, port: u16) -> String {
    if port == 443 {
        crate::verified_loopback_http::format_url_host(host)
    } else {
        format_http_host_header(host, port)
    }
}

fn build_upstream_https_request_bytes(
    method: &str,
    target: &str,
    extra_headers: &[(String, String)],
    body: Option<&[u8]>,
    state: &WindowBridgeState,
) -> Result<Vec<u8>> {
    let method_upper = method.trim().to_ascii_uppercase();
    if method_upper.is_empty()
        || !method_upper
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        bail!("invalid HTTP method '{method}'");
    }
    if !target.starts_with('/') || target.contains(['\r', '\n', ' ']) {
        bail!("invalid HTTP request target '{target}'");
    }
    let host_header = format_https_host_header(&state.upstream.host, state.upstream.port);
    let mut head = format!(
        "{method_upper} {target} HTTP/1.1\r\nHost: {host_header}\r\nAuthorization: Bearer {}\r\nx-fullmag-api-instance: {}\r\nConnection: close\r\n",
        state.bearer_token, state.expected_instance_id
    );
    for (name, value) in extra_headers {
        if name.contains(['\r', '\n']) || value.contains(['\r', '\n']) {
            continue;
        }
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    let body_bytes = body.unwrap_or(&[]);
    if !body_bytes.is_empty() || matches!(method_upper.as_str(), "POST" | "PUT" | "PATCH") {
        head.push_str(&format!("Content-Length: {}\r\n", body_bytes.len()));
    }
    head.push_str("\r\n");

    let mut req_bytes = head.into_bytes();
    req_bytes.extend_from_slice(body_bytes);
    Ok(req_bytes)
}

fn complete_tls_handshake_cancellable(
    tls_conn: &mut rustls::ClientConnection,
    io: &mut CancellableTcpIo<'_>,
) -> std::io::Result<()> {
    while tls_conn.is_handshaking() {
        match tls_conn.complete_io(io) {
            Ok((0, 0)) => {
                return Err(std::io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "peer closed connection before completing TLS handshake",
                ));
            }
            Ok(_) => {}
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn write_all_tls_streaming(
    tls_stream: &mut IdleRenewingTlsStream<'_>,
    data: &[u8],
    stop: &AtomicBool,
) -> std::io::Result<()> {
    if data.is_empty() {
        return tls_stream.flush();
    }
    for chunk in data.chunks(16 * 1024) {
        if stop.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                ErrorKind::ConnectionAborted,
                "HTTPS request upload cancelled during shutdown",
            ));
        }
        tls_stream.write_all(chunk)?;
        tls_stream.flush()?;
    }
    Ok(())
}

fn send_verified_https_bridge_request_streaming<F>(
    method: &str,
    target: &str,
    extra_headers: &[(String, String)],
    body: Option<&[u8]>,
    state: &WindowBridgeState,
    on_response: F,
) -> Result<()>
where
    F: FnOnce(u16, &[(String, String)], Option<u64>, &mut dyn Read) -> Result<()>,
{
    if state.stop.load(Ordering::Acquire) {
        bail!("HTTPS window bridge request cancelled during shutdown");
    }
    let tls_config = build_verified_tls_client_config()
        .context("failed to build verified TLS configuration for HTTPS window bridge")?;
    let server_name = rustls_pki_types::ServerName::try_from(state.upstream.host.clone())
        .map_err(|err| anyhow::anyhow!("invalid HTTPS upstream server name: {err}"))?;
    let mut tls_conn = rustls::ClientConnection::new(tls_config, server_name)
        .context("failed to create rustls ClientConnection for HTTPS window bridge")?;
    let req_bytes = build_upstream_https_request_bytes(method, target, extra_headers, body, state)?;

    // Phase 1: DNS resolution + non-blocking TCP connect + verified TLS handshake
    // share the single `https_connect` deadline while polling `state.stop` every <= 100ms.
    let connect_deadline = Instant::now() + state.timeouts.https_connect;
    let upstream_tcp = connect_upstream_tcp_for_tls_cancellable(
        &state.upstream.host,
        state.upstream.port,
        connect_deadline,
        &state.stop,
    )?;
    let _ = upstream_tcp.set_nodelay(true);

    let mut cancellable_io =
        CancellableTcpIo::new_fixed_deadline_at(upstream_tcp, &state.stop, connect_deadline);
    complete_tls_handshake_cancellable(&mut tls_conn, &mut cancellable_io)
        .context("failed to complete verified TLS handshake for HTTPS window bridge")?;

    // Phase 2: Request upload (headers + body write + TLS flush) uses renewable
    // `https_idle` timeout reset whenever >= 1 byte makes write progress, so large
    // active uploads (up to 128 MiB) never hit the 30s response-header timeout.
    cancellable_io.switch_to_renewable_idle(state.timeouts.https_idle);
    let mut tls_stream =
        IdleRenewingTlsStream(rustls::StreamOwned::new(tls_conn, cancellable_io));
    write_all_tls_streaming(&mut tls_stream, &req_bytes, &state.stop)
        .context("failed to write verified HTTPS window bridge request")?;

    // Phase 3: Response header wait starts its fixed `https_header` deadline strictly
    // AFTER the full request has been written and flushed (-> 504 on timeout).
    tls_stream.switch_to_fixed_deadline_at(Instant::now() + state.timeouts.https_header);
    let mut tls_reader = BufReader::new(tls_stream);
    let head = read_http_response_head_from_reader(&mut tls_reader, method)
        .context("failed reading HTTPS window bridge response headers")?;

    validate_non_followed_redirect_status(head.status_code, &head.headers, true)?;
    if let Some(observed) = optional_single_header(&head.headers, "x-fullmag-api-instance")? {
        if observed != state.expected_instance_id {
            bail!(
                "HTTPS upstream x-fullmag-api-instance '{observed}' differs from expected '{}'",
                state.expected_instance_id
            );
        }
    }

    // Phase 4: Response body streaming switches to renewable idle-between-chunks
    // timeout (renewed strictly on decrypted response bytes > 0).
    tls_reader
        .get_mut()
        .switch_to_renewable_idle(state.timeouts.https_idle);

    match head.framing {
        HttpBodyFraming::NoBody => {
            let known_head_len = if method.eq_ignore_ascii_case("HEAD") {
                optional_single_header(&head.headers, "content-length")?
                    .and_then(|v| v.parse::<u64>().ok())
            } else {
                None
            };
            let mut empty = std::io::empty();
            on_response(head.status_code, &head.headers, known_head_len, &mut empty)
        }
        HttpBodyFraming::ContentLength(content_len) => {
            let mut limited = (&mut tls_reader).take(content_len);
            on_response(
                head.status_code,
                &head.headers,
                Some(content_len),
                &mut limited,
            )
        }
        HttpBodyFraming::Chunked => {
            let mut chunked = ChunkedBodyReader::new(&mut tls_reader);
            on_response(head.status_code, &head.headers, None, &mut chunked)?;
            if !chunked.finished_cleanly() {
                bail!("HTTPS chunked upstream response did not terminate cleanly");
            }
            Ok(())
        }
        HttpBodyFraming::CloseDelimited => {
            on_response(head.status_code, &head.headers, None, &mut tls_reader)
        }
    }
}

fn build_upstream_ws_upgrade_request(
    request: &ParsedClientRequestHead,
    state: &WindowBridgeState,
) -> String {
    let host_header = if state.upstream.scheme == "https" {
        format_https_host_header(&state.upstream.host, state.upstream.port)
    } else {
        format_http_host_header(&state.upstream.host, state.upstream.port)
    };
    let upstream_is_loopback = is_loopback_host(&state.upstream.host);
    let mut upgrade_req = format!(
        "GET {} HTTP/1.1\r\nHost: {host_header}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nAuthorization: Bearer {}\r\nx-fullmag-api-instance: {}\r\n",
        request.target, state.bearer_token, state.expected_instance_id
    );
    for (name, value) in &request.headers {
        let lower = name.to_ascii_lowercase();
        if should_strip_local_secret_header(&lower, upstream_is_loopback) {
            continue;
        }
        if lower == "sec-websocket-protocol" && !value.contains(['\r', '\n']) {
            if let Some(stripped) = strip_ws_auth_subprotocols(value) {
                upgrade_req.push_str("Sec-WebSocket-Protocol: ");
                upgrade_req.push_str(&stripped);
                upgrade_req.push_str("\r\n");
            }
            continue;
        }
        if matches!(
            lower.as_str(),
            "sec-websocket-key"
                | "sec-websocket-version"
                | "sec-websocket-extensions"
                | "x-fullmag-session-scope"
                | "x-fullmag-authoring-pin"
                | "x-fullmag-operator-token"
                | "x-fullmag-compute-operator-token"
        ) && !value.contains(['\r', '\n'])
        {
            upgrade_req.push_str(name);
            upgrade_req.push_str(": ");
            upgrade_req.push_str(value);
            upgrade_req.push_str("\r\n");
        } else if lower == "cookie" {
            if let Some(stripped) = strip_bridge_cookies(value) {
                upgrade_req.push_str("Cookie: ");
                upgrade_req.push_str(&stripped);
                upgrade_req.push_str("\r\n");
            }
        }
    }
    upgrade_req.push_str("\r\n");
    upgrade_req
}

fn validate_ws_upgrade_response_headers(
    resp_header_buf: &[u8],
    expected_instance_id: &str,
) -> Result<u16> {
    let resp_headers_str = std::str::from_utf8(resp_header_buf)
        .context("Upstream WebSocket upgrade response headers were not UTF-8")?;
    let parsed_resp_headers = parse_header_lines(resp_headers_str);
    if let Some(observed) = optional_single_header(&parsed_resp_headers, "x-fullmag-api-instance")?
    {
        if observed != expected_instance_id {
            bail!("Upstream WebSocket response instance header disagreed with pinned identity");
        }
    }
    let status_code = resp_headers_str
        .lines()
        .next()
        .and_then(|first| first.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .context("Upstream WebSocket upgrade response missing status code")?;
    Ok(status_code)
}

fn handle_websocket_upgrade(
    client_stream: TcpStream,
    client_leftover: Vec<u8>,
    request: &ParsedClientRequestHead,
    state: &WindowBridgeState,
) {
    if state.upstream.scheme == "https" {
        handle_https_websocket_upgrade(client_stream, client_leftover, request, state);
        return;
    }
    handle_loopback_http_websocket_upgrade(client_stream, client_leftover, request, state);
}

#[cfg(test)]
static TEST_WS_RELAY_WRITE_BLOCKED: AtomicBool = AtomicBool::new(false);

fn write_all_relay_cancellable(
    writer: &mut TcpStream,
    mut bytes: &[u8],
    stop: &AtomicBool,
    peer_done: &AtomicBool,
    stall_timeout: Duration,
) -> bool {
    let _ = writer.set_write_timeout(Some(BRIDGE_STOP_POLL_SLICE));
    let mut last_progress = Instant::now();
    while !bytes.is_empty() {
        if stop.load(Ordering::Acquire) || peer_done.load(Ordering::Acquire) {
            return false;
        }
        if last_progress.elapsed() >= stall_timeout {
            return false;
        }
        match writer.write(bytes) {
            Ok(0) => return false,
            Ok(n) => {
                bytes = &bytes[n..];
                last_progress = Instant::now();
            }
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                #[cfg(test)]
                TEST_WS_RELAY_WRITE_BLOCKED.store(true, Ordering::Release);
                continue;
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
    true
}

fn relay_plain_tcp_one_way(
    mut reader: TcpStream,
    mut writer: TcpStream,
    stop: &AtomicBool,
    peer_done: &AtomicBool,
) {
    let _ = reader.set_read_timeout(Some(BRIDGE_STOP_POLL_SLICE));
    let _ = writer.set_write_timeout(Some(BRIDGE_STOP_POLL_SLICE));
    let mut buf = [0u8; 8192];
    loop {
        if stop.load(Ordering::Acquire) || peer_done.load(Ordering::Acquire) {
            break;
        }
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if !write_all_relay_cancellable(
                    &mut writer,
                    &buf[..n],
                    stop,
                    peer_done,
                    WS_RELAY_WRITE_STALL_TIMEOUT,
                ) {
                    break;
                }
            }
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                continue;
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    peer_done.store(true, Ordering::Release);
    if stop.load(Ordering::Acquire) {
        let _ = writer.shutdown(Shutdown::Both);
        let _ = reader.shutdown(Shutdown::Both);
    } else {
        let _ = writer.shutdown(Shutdown::Write);
    }
}

enum WsUpgradeHeaderReadError {
    Stopped,
    TimedOut,
    HeadersTooLarge,
    ClosedOrFailed,
}

/// Read upstream HTTP/1.1 WebSocket upgrade response headers in stop-polling
/// slices while preserving partial bytes accumulated in `line` across
/// `WouldBlock` / `TimedOut` / `Interrupted` errors.
fn read_ws_upgrade_response_headers_cancellable<R: BufRead>(
    reader: &mut R,
    header_deadline: Instant,
    stop: &AtomicBool,
) -> std::result::Result<Vec<u8>, WsUpgradeHeaderReadError> {
    let mut resp_header_buf = Vec::new();
    let mut line = Vec::new();
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(WsUpgradeHeaderReadError::Stopped);
        }
        if Instant::now() >= header_deadline {
            return Err(WsUpgradeHeaderReadError::TimedOut);
        }
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => return Err(WsUpgradeHeaderReadError::ClosedOrFailed),
            Ok(_) => {
                if resp_header_buf.len().saturating_add(line.len())
                    > MAX_BRIDGE_REQUEST_HEADER_BYTES
                {
                    return Err(WsUpgradeHeaderReadError::HeadersTooLarge);
                }
                if !line.ends_with(b"\n") {
                    // EOF arrived mid-line before header terminator.
                    return Err(WsUpgradeHeaderReadError::ClosedOrFailed);
                }
                resp_header_buf.extend_from_slice(&line);
                line.clear();
                if resp_header_buf.ends_with(b"\r\n\r\n") || resp_header_buf.ends_with(b"\n\n") {
                    return Ok(resp_header_buf);
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                if resp_header_buf.len().saturating_add(line.len())
                    > MAX_BRIDGE_REQUEST_HEADER_BYTES
                {
                    return Err(WsUpgradeHeaderReadError::HeadersTooLarge);
                }
                continue;
            }
            Err(_) => return Err(WsUpgradeHeaderReadError::ClosedOrFailed),
        }
    }
}

fn handle_loopback_http_websocket_upgrade(
    mut client_stream: TcpStream,
    client_leftover: Vec<u8>,
    request: &ParsedClientRequestHead,
    state: &WindowBridgeState,
) {
    let Some(mut socket_guard) = state
        .active_relay_sockets
        .register_single(&client_stream, &state.stop)
    else {
        return;
    };

    // 1. Confirm unauthenticated GET /healthz matches expected_instance_id on
    //    the EXACT TCP socket before sending the Bearer-authenticated WS upgrade,
    //    while honoring `state.stop` and registering the opened upstream socket so
    //    `LocalAuthorizedWindowBridge::Drop` aborts stalled probes immediately!
    let mut upstream_reader = match connect_and_verify_loopback_socket_with_hook(
        &state.upstream.host,
        state.upstream.port,
        &state.expected_instance_id,
        Duration::from_secs(5),
        Some(&state.stop),
        Some(&mut |upstream: &TcpStream| socket_guard.register(upstream, &state.stop)),
    ) {
        Ok(reader) => reader,
        Err(error) => {
            if !state.stop.load(Ordering::Acquire) {
                write_simple_json_response(
                    &mut client_stream,
                    "502 Bad Gateway",
                    "window_bridge_ws_identity_failed",
                    &format!(
                        "Pinned Fullmag API /healthz verification failed before WebSocket upgrade: {error}"
                    ),
                );
            }
            return;
        }
    };

    let upgrade_req = build_upstream_ws_upgrade_request(request, state);
    let _ = upstream_reader
        .get_mut()
        .set_read_timeout(Some(BRIDGE_STOP_POLL_SLICE));
    if write_all_cancellable(
        upstream_reader.get_mut(),
        upgrade_req.as_bytes(),
        &state.stop,
        Duration::from_secs(10),
    )
    .is_err()
        || upstream_reader.get_mut().flush().is_err()
    {
        if !state.stop.load(Ordering::Acquire) {
            write_simple_json_response(
                &mut client_stream,
                "502 Bad Gateway",
                "window_bridge_ws_upgrade_write_failed",
                "Failed to send WebSocket upgrade request to verified upstream",
            );
        }
        return;
    }

    // 2. Read upstream WebSocket upgrade response headers with stop-polling slices
    //    without discarding partial line bytes on timeout retries.
    let header_deadline = Instant::now() + Duration::from_secs(10);
    let resp_header_buf = match read_ws_upgrade_response_headers_cancellable(
        &mut upstream_reader,
        header_deadline,
        &state.stop,
    ) {
        Ok(buf) => buf,
        Err(WsUpgradeHeaderReadError::Stopped) => return,
        Err(WsUpgradeHeaderReadError::TimedOut) => {
            if !state.stop.load(Ordering::Acquire) {
                write_simple_json_response(
                    &mut client_stream,
                    "504 Gateway Timeout",
                    "window_bridge_ws_upgrade_timeout",
                    "Upstream timed out during WebSocket upgrade",
                );
            }
            return;
        }
        Err(WsUpgradeHeaderReadError::HeadersTooLarge) => {
            if !state.stop.load(Ordering::Acquire) {
                write_simple_json_response(
                    &mut client_stream,
                    "502 Bad Gateway",
                    "window_bridge_ws_upgrade_headers_too_large",
                    "Upstream WebSocket upgrade headers exceeded limit",
                );
            }
            return;
        }
        Err(WsUpgradeHeaderReadError::ClosedOrFailed) => {
            if !state.stop.load(Ordering::Acquire) {
                write_simple_json_response(
                    &mut client_stream,
                    "502 Bad Gateway",
                    "window_bridge_ws_upgrade_read_failed",
                    "Upstream closed connection during WebSocket upgrade",
                );
            }
            return;
        }
    };

    let status_code =
        match validate_ws_upgrade_response_headers(&resp_header_buf, &state.expected_instance_id) {
            Ok(code) => code,
            Err(error) => {
                if !state.stop.load(Ordering::Acquire) {
                    write_simple_json_response(
                        &mut client_stream,
                        "502 Bad Gateway",
                        "window_bridge_ws_invalid_response",
                        &format!("{error:#}"),
                    );
                }
                return;
            }
        };

    let upstream_leftover = upstream_reader.buffer().to_vec();
    let mut upstream_stream = upstream_reader.into_inner();

    if write_all_cancellable(
        &mut client_stream,
        &resp_header_buf,
        &state.stop,
        BRIDGE_CLIENT_IDLE_TIMEOUT,
    )
    .is_err()
        || client_stream.flush().is_err()
    {
        return;
    }
    if status_code != 101 {
        return;
    }

    // 3. Flush any already-buffered post-upgrade bytes in both directions; both
    //    `client_stream` and `upstream_stream` are already registered in
    //    `socket_guard` so `Drop` interrupts stalled writes promptly.
    if !upstream_leftover.is_empty()
        && write_all_cancellable(
            &mut client_stream,
            &upstream_leftover,
            &state.stop,
            WS_RELAY_WRITE_STALL_TIMEOUT,
        )
        .is_err()
    {
        return;
    }
    if !client_leftover.is_empty()
        && write_all_cancellable(
            &mut upstream_stream,
            &client_leftover,
            &state.stop,
            WS_RELAY_WRITE_STALL_TIMEOUT,
        )
        .is_err()
    {
        return;
    }

    if state.stop.load(Ordering::Acquire) {
        return;
    }

    let (Ok(c_read), Ok(u_write)) = (client_stream.try_clone(), upstream_stream.try_clone()) else {
        return;
    };

    let peer_done = Arc::new(AtomicBool::new(false));
    let stop_c2u = Arc::clone(&state.stop);
    let peer_done_c2u = Arc::clone(&peer_done);
    let c2u = thread::spawn(move || {
        relay_plain_tcp_one_way(c_read, u_write, &stop_c2u, &peer_done_c2u);
    });
    relay_plain_tcp_one_way(upstream_stream, client_stream, &state.stop, &peer_done);
    let _ = c2u.join();
}

#[cfg(test)]
fn decode_pem_certificates(pem: &[u8]) -> Result<Vec<rustls_pki_types::CertificateDer<'static>>> {
    let text = std::str::from_utf8(pem).context("test PEM certificate is not UTF-8")?;
    let mut certs = Vec::new();
    let mut in_cert = false;
    let mut b64 = String::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == "-----BEGIN CERTIFICATE-----" {
            in_cert = true;
            b64.clear();
        } else if trimmed == "-----END CERTIFICATE-----" && in_cert {
            in_cert = false;
            let der = base64::engine::general_purpose::STANDARD
                .decode(b64.as_bytes())
                .context("invalid base64 in test PEM certificate")?;
            certs.push(rustls_pki_types::CertificateDer::from(der));
        } else if in_cert {
            b64.push_str(trimmed);
        }
    }
    Ok(certs)
}

fn build_verified_tls_client_config() -> Result<Arc<rustls::ClientConfig>> {
    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[cfg(test)]
    {
        if let Some(pem) = crate::verified_loopback_http::test_https_root_cert_pem() {
            for cert in decode_pem_certificates(&pem)? {
                let _ = root_store.add(cert);
            }
        }
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("failed to configure safe TLS protocol versions")?
        .with_root_certificates(root_store)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

#[cfg(test)]
type TestDnsResolverFn =
    Arc<dyn Fn(&str, u16) -> std::io::Result<Vec<SocketAddr>> + Send + Sync>;

#[cfg(test)]
static TEST_DNS_RESOLVER: std::sync::RwLock<Option<TestDnsResolverFn>> =
    std::sync::RwLock::new(None);

#[cfg(test)]
static TEST_DNS_RESOLVER_LIMIT: AtomicUsize = AtomicUsize::new(0);

#[cfg(test)]
static TEST_TCP_CONNECT_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

fn resolve_upstream_addrs_cancellable(
    host: &str,
    port: u16,
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<Vec<SocketAddr>> {
    if stop.load(Ordering::Acquire) {
        return Err(std::io::Error::new(
            ErrorKind::ConnectionAborted,
            "HTTPS DNS resolution cancelled during shutdown",
        )
        .into());
    }
    if deadline.saturating_duration_since(Instant::now()).is_zero() {
        return Err(std::io::Error::new(
            ErrorKind::TimedOut,
            format!("timed out before resolving HTTPS upstream '{host}:{port}'"),
        )
        .into());
    }
    let normalized = normalize_api_auth_host(host);
    if normalized.is_empty() {
        bail!("HTTPS upstream host must not be empty");
    }
    if port == 0 {
        bail!("HTTPS upstream port must be nonzero");
    }

    // Fast path: IP literals bypass DNS completely with zero helper thread.
    if let Ok(ip) = normalized.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }

    let is_loopback = is_loopback_host(&normalized);
    #[cfg(test)]
    let limit_override = {
        let configured = TEST_DNS_RESOLVER_LIMIT.load(Ordering::Acquire);
        (configured > 0).then_some(configured)
    };
    #[cfg(not(test))]
    let limit_override: Option<usize> = None;
    let Some(dns_permit) = DNS_RESOLVER_LIMITER.try_acquire(limit_override) else {
        return Err(anyhow::Error::new(BlockingHelperSaturatedError(
            "HTTPS DNS resolver concurrency limit reached",
        )));
    };
    let resolve_host = normalized.clone();
    let (tx, rx) = mpsc::sync_channel::<std::io::Result<Vec<SocketAddr>>>(1);
    thread::Builder::new()
        .name("fullmag-bridge-dns".to_string())
        .spawn(move || {
            let _permit = dns_permit;
            #[cfg(test)]
            let custom = TEST_DNS_RESOLVER
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            #[cfg(test)]
            let result = if let Some(resolver) = custom {
                resolver(&resolve_host, port)
            } else {
                (resolve_host.as_str(), port)
                    .to_socket_addrs()
                    .map(|iter| iter.collect())
            };
            #[cfg(not(test))]
            let result = (resolve_host.as_str(), port)
                .to_socket_addrs()
                .map(|iter| iter.collect());
            let _ = tx.send(result);
        })
        .context("failed to spawn DNS resolver thread for HTTPS upstream")?;

    let mut addrs = loop {
        if stop.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                ErrorKind::ConnectionAborted,
                "HTTPS DNS resolution cancelled during shutdown",
            )
            .into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                format!("timed out resolving HTTPS upstream '{host}:{port}'"),
            )
            .into());
        }
        let slice = remaining.min(BRIDGE_STOP_POLL_SLICE);
        match rx.recv_timeout(slice) {
            Ok(Ok(resolved)) => break resolved,
            Ok(Err(err)) => {
                return Err(anyhow::Error::new(err)
                    .context(format!("failed to resolve HTTPS upstream '{normalized}:{port}'")));
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                bail!("DNS resolver thread exited unexpectedly for HTTPS upstream '{normalized}:{port}'");
            }
        }
    };

    if is_loopback {
        addrs.retain(|addr| addr.ip().is_loopback());
        if normalized == "localhost" {
            for fallback in [
                SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), port),
                SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), port),
            ] {
                if !addrs.contains(&fallback) {
                    addrs.push(fallback);
                }
            }
        }
        addrs.sort_by_key(|addr| if addr.is_ipv4() { 0u8 } else { 1u8 });
    }
    let mut deduped = Vec::with_capacity(addrs.len());
    for addr in addrs {
        if !deduped.contains(&addr) {
            deduped.push(addr);
        }
    }
    if deduped.is_empty() {
        bail!("no address resolved for HTTPS upstream '{host}:{port}'");
    }
    Ok(deduped)
}

#[cfg(unix)]
struct OwnedFdGuard(Option<std::os::unix::io::RawFd>);

#[cfg(unix)]
impl OwnedFdGuard {
    fn take(&mut self) -> std::os::unix::io::RawFd {
        self.0.take().expect("OwnedFdGuard fd already taken")
    }
}

#[cfg(unix)]
impl Drop for OwnedFdGuard {
    fn drop(&mut self) {
        if let Some(fd) = self.0.take() {
            // SAFETY: `fd` is an owned socket FD not yet transferred to `TcpStream`.
            unsafe {
                let _ = libc::close(fd);
            }
        }
    }
}

#[cfg(unix)]
pub(crate) fn connect_tcp_addr_cancellable(
    addr: SocketAddr,
    deadline: Instant,
    stop: &AtomicBool,
) -> std::io::Result<TcpStream> {
    use std::os::unix::io::FromRawFd;

    if stop.load(Ordering::Acquire) {
        return Err(std::io::Error::new(
            ErrorKind::ConnectionAborted,
            "HTTPS TCP connect cancelled during shutdown",
        ));
    }
    if deadline.saturating_duration_since(Instant::now()).is_zero() {
        return Err(std::io::Error::new(
            ErrorKind::TimedOut,
            format!("timed out connecting to {addr}"),
        ));
    }

    let domain = match addr {
        SocketAddr::V4(_) => libc::AF_INET,
        SocketAddr::V6(_) => libc::AF_INET6,
    };
    // SAFETY: Standard POSIX `socket(2)` with validated domain and SOCK_STREAM.
    let raw_fd = unsafe { libc::socket(domain, libc::SOCK_STREAM, 0) };
    if raw_fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut guard = OwnedFdGuard(Some(raw_fd));

    // SAFETY: `raw_fd` is an open socket FD owned by `guard`.
    let fd_flags = unsafe { libc::fcntl(raw_fd, libc::F_GETFD) };
    if fd_flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: Setting FD_CLOEXEC on owned `raw_fd`.
    if unsafe { libc::fcntl(raw_fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: Reading status flags on owned `raw_fd`.
    let fl_flags = unsafe { libc::fcntl(raw_fd, libc::F_GETFL) };
    if fl_flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: Switching owned `raw_fd` to non-blocking mode for cancellable connect.
    if unsafe { libc::fcntl(raw_fd, libc::F_SETFL, fl_flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }

    let connect_rc = match addr {
        SocketAddr::V4(v4) => {
            // SAFETY: `sockaddr_in` is a POD C struct valid when zero-initialized.
            let mut sin: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            sin.sin_family = libc::AF_INET as libc::sa_family_t;
            sin.sin_port = v4.port().to_be();
            sin.sin_addr = libc::in_addr {
                s_addr: u32::from(*v4.ip()).to_be(),
            };
            // SAFETY: `sin` is initialized and matches `size_of::<sockaddr_in>()`.
            unsafe {
                libc::connect(
                    raw_fd,
                    (&sin as *const libc::sockaddr_in).cast::<libc::sockaddr>(),
                    std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                )
            }
        }
        SocketAddr::V6(v6) => {
            // SAFETY: `sockaddr_in6` is a POD C struct valid when zero-initialized.
            let mut sin6: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
            sin6.sin6_family = libc::AF_INET6 as libc::sa_family_t;
            sin6.sin6_port = v6.port().to_be();
            sin6.sin6_flowinfo = v6.flowinfo().to_be();
            sin6.sin6_addr = libc::in6_addr {
                s6_addr: v6.ip().octets(),
            };
            sin6.sin6_scope_id = v6.scope_id();
            // SAFETY: `sin6` is initialized and matches `size_of::<sockaddr_in6>()`.
            unsafe {
                libc::connect(
                    raw_fd,
                    (&sin6 as *const libc::sockaddr_in6).cast::<libc::sockaddr>(),
                    std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
                )
            }
        }
    };

    if connect_rc < 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EINPROGRESS) || err.kind() == ErrorKind::WouldBlock {
            #[cfg(test)]
            TEST_TCP_CONNECT_IN_PROGRESS.store(true, Ordering::Release);
            loop {
                if stop.load(Ordering::Acquire) {
                    return Err(std::io::Error::new(
                        ErrorKind::ConnectionAborted,
                        "HTTPS TCP connect cancelled during shutdown",
                    ));
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(std::io::Error::new(
                        ErrorKind::TimedOut,
                        format!("timed out connecting to {addr}"),
                    ));
                }
                let slice_ms = remaining
                    .min(BRIDGE_STOP_POLL_SLICE)
                    .as_millis()
                    .clamp(10, i32::MAX as u128) as libc::c_int;
                let mut pfd = libc::pollfd {
                    fd: raw_fd,
                    events: libc::POLLOUT,
                    revents: 0,
                };
                // SAFETY: `pfd` points to a valid single-element `pollfd` for live `raw_fd`.
                let poll_rc = unsafe { libc::poll(&mut pfd, 1, slice_ms) };
                if poll_rc == 0 {
                    continue;
                }
                if poll_rc < 0 {
                    let poll_err = std::io::Error::last_os_error();
                    if poll_err.kind() == ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(poll_err);
                }
                let mut so_err: libc::c_int = 0;
                let mut so_len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
                // SAFETY: `so_err` and `so_len` are valid stack outputs for `getsockopt(SO_ERROR)`.
                let gso_rc = unsafe {
                    libc::getsockopt(
                        raw_fd,
                        libc::SOL_SOCKET,
                        libc::SO_ERROR,
                        (&mut so_err as *mut libc::c_int).cast::<libc::c_void>(),
                        &mut so_len,
                    )
                };
                if gso_rc < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if so_err != 0 {
                    return Err(std::io::Error::from_raw_os_error(so_err));
                }
                if pfd.revents & libc::POLLNVAL != 0 {
                    return Err(std::io::Error::new(
                        ErrorKind::InvalidInput,
                        "invalid socket descriptor during TCP connect",
                    ));
                }
                if pfd.revents & (libc::POLLERR | libc::POLLHUP) != 0
                    && pfd.revents & libc::POLLOUT == 0
                {
                    return Err(std::io::Error::new(
                        ErrorKind::ConnectionRefused,
                        format!("TCP connect failed for {addr}"),
                    ));
                }
                break;
            }
        } else {
            return Err(err);
        }
    }

    // Restore blocking mode so downstream `CancellableTcpIo` timeout slices govern I/O.
    // SAFETY: Clearing O_NONBLOCK on owned `raw_fd`.
    if unsafe { libc::fcntl(raw_fd, libc::F_SETFL, fl_flags & !libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let connected_fd = guard.take();
    // SAFETY: `connected_fd` is an open, connected, blocking TCP socket FD exclusively owned here.
    Ok(unsafe { TcpStream::from_raw_fd(connected_fd) })
}

#[cfg(not(unix))]
pub(crate) fn connect_tcp_addr_cancellable(
    addr: SocketAddr,
    deadline: Instant,
    stop: &AtomicBool,
) -> std::io::Result<TcpStream> {
    if stop.load(Ordering::Acquire) {
        return Err(std::io::Error::new(
            ErrorKind::ConnectionAborted,
            "HTTPS TCP connect cancelled during shutdown",
        ));
    }
    let initial_remaining = deadline.saturating_duration_since(Instant::now());
    if initial_remaining.is_zero() {
        return Err(std::io::Error::new(
            ErrorKind::TimedOut,
            format!("timed out connecting to {addr}"),
        ));
    }
    let Some(connect_permit) = FALLBACK_CONNECT_LIMITER.try_acquire(None) else {
        return Err(std::io::Error::new(
            ErrorKind::WouldBlock,
            BlockingHelperSaturatedError("HTTPS TCP connect helper concurrency limit reached"),
        ));
    };
    let (tx, rx) = mpsc::sync_channel::<std::io::Result<TcpStream>>(1);
    thread::Builder::new()
        .name("fullmag-bridge-connect".to_string())
        .spawn(move || {
            let _permit = connect_permit;
            let _ = tx.send(TcpStream::connect_timeout(&addr, initial_remaining));
        })?;
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                ErrorKind::ConnectionAborted,
                "HTTPS TCP connect cancelled during shutdown",
            ));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                format!("timed out connecting to {addr}"),
            ));
        }
        let slice = remaining.min(BRIDGE_STOP_POLL_SLICE);
        match rx.recv_timeout(slice) {
            Ok(res) => return res,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(std::io::Error::new(
                    ErrorKind::Other,
                    format!("TCP connect helper exited unexpectedly for {addr}"),
                ));
            }
        }
    }
}

fn connect_upstream_tcp_for_tls_cancellable(
    host: &str,
    port: u16,
    connect_deadline: Instant,
    stop: &AtomicBool,
) -> Result<TcpStream> {
    let addrs = resolve_upstream_addrs_cancellable(host, port, connect_deadline, stop)?;
    let total = addrs.len();
    let mut last_err: Option<std::io::Error> = None;
    for (idx, addr) in addrs.into_iter().enumerate() {
        if stop.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                ErrorKind::ConnectionAborted,
                "HTTPS upstream connect cancelled during shutdown",
            )
            .into());
        }
        let remaining = connect_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                format!("timed out connecting to HTTPS upstream '{host}:{port}'"),
            )
            .into());
        }
        let attempts_left = (total - idx) as u32;
        let attempt_deadline = if attempts_left > 1 {
            let slice = (remaining / attempts_left)
                .max(Duration::from_millis(250))
                .min(remaining);
            Instant::now() + slice
        } else {
            connect_deadline
        };
        match connect_tcp_addr_cancellable(addr, attempt_deadline, stop) {
            Ok(stream) => return Ok(stream),
            Err(err) if err.kind() == ErrorKind::ConnectionAborted => return Err(err.into()),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err
        .map(anyhow::Error::from)
        .unwrap_or_else(|| anyhow::anyhow!("no address resolved for HTTPS upstream '{host}:{port}'")))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    for i in 0..buf.len() {
        if i + 4 <= buf.len() && &buf[i..i + 4] == b"\r\n\r\n" {
            return Some(i + 4);
        }
        if i + 2 <= buf.len() && &buf[i..i + 2] == b"\n\n" {
            return Some(i + 2);
        }
    }
    None
}

fn handle_https_websocket_upgrade(
    mut client_stream: TcpStream,
    client_leftover: Vec<u8>,
    request: &ParsedClientRequestHead,
    state: &WindowBridgeState,
) {
    let tls_config = match build_verified_tls_client_config() {
        Ok(cfg) => cfg,
        Err(error) => {
            write_simple_json_response(
                &mut client_stream,
                "502 Bad Gateway",
                "window_bridge_tls_config_failed",
                &format!("Failed to initialize verified TLS configuration: {error:#}"),
            );
            return;
        }
    };
    let server_name = match rustls_pki_types::ServerName::try_from(state.upstream.host.clone()) {
        Ok(name) => name,
        Err(error) => {
            write_simple_json_response(
                &mut client_stream,
                "502 Bad Gateway",
                "window_bridge_tls_server_name_invalid",
                &format!("Invalid TLS upstream server name: {error}"),
            );
            return;
        }
    };
    let mut tls_conn = match rustls::ClientConnection::new(tls_config, server_name) {
        Ok(conn) => conn,
        Err(error) => {
            write_simple_json_response(
                &mut client_stream,
                "502 Bad Gateway",
                "window_bridge_tls_init_failed",
                &format!("Failed to create TLS client connection: {error}"),
            );
            return;
        }
    };
    let connect_deadline = Instant::now() + state.timeouts.https_connect;
    let upstream_tcp = match connect_upstream_tcp_for_tls_cancellable(
        &state.upstream.host,
        state.upstream.port,
        connect_deadline,
        &state.stop,
    ) {
        Ok(stream) => stream,
        Err(error) => {
            if !state.stop.load(Ordering::Acquire) {
                let status = if is_timeout_error(&error) {
                    "504 Gateway Timeout"
                } else if is_saturated_error(&error) {
                    "503 Service Unavailable"
                } else {
                    "502 Bad Gateway"
                };
                write_simple_json_response(
                    &mut client_stream,
                    status,
                    "window_bridge_tls_connect_failed",
                    &format!("Failed to connect to HTTPS upstream for WebSocket upgrade: {error:#}"),
                );
            }
            return;
        }
    };
    let _ = upstream_tcp.set_nodelay(true);

    // Phase 1: Verified TLS handshake shares `https_connect` deadline with DNS & TCP connect.
    let mut cancellable_io =
        CancellableTcpIo::new_fixed_deadline_at(upstream_tcp, &state.stop, connect_deadline);
    if let Err(error) = complete_tls_handshake_cancellable(&mut tls_conn, &mut cancellable_io) {
        if !state.stop.load(Ordering::Acquire) {
            let status = if error.kind() == ErrorKind::TimedOut {
                "504 Gateway Timeout"
            } else {
                "502 Bad Gateway"
            };
            write_simple_json_response(
                &mut client_stream,
                status,
                "window_bridge_tls_ws_handshake_failed",
                &format!("TLS WebSocket upgrade handshake failed: {error}"),
            );
        }
        return;
    }

    // Phase 2: Transmit Bearer-authenticated WS upgrade request under renewable `https_idle`.
    let upgrade_req = build_upstream_ws_upgrade_request(request, state);
    cancellable_io.switch_to_renewable_idle(state.timeouts.https_idle);
    {
        let mut tls_stream = rustls::Stream::new(&mut tls_conn, &mut cancellable_io);
        if let Err(error) = tls_stream
            .write_all(upgrade_req.as_bytes())
            .and_then(|()| tls_stream.flush())
        {
            if !state.stop.load(Ordering::Acquire) {
                let status = if error.kind() == ErrorKind::TimedOut {
                    "504 Gateway Timeout"
                } else {
                    "502 Bad Gateway"
                };
                write_simple_json_response(
                    &mut client_stream,
                    status,
                    "window_bridge_tls_ws_write_failed",
                    &format!("TLS WebSocket upgrade request write failed: {error}"),
                );
            }
            return;
        }
    }

    // Phase 3: Read upstream HTTP upgrade response headers over verified TLS under
    // fixed `https_header` deadline started strictly AFTER request write/flush.
    cancellable_io.switch_to_fixed_deadline_at(Instant::now() + state.timeouts.https_header);
    let (resp_header_bytes, upstream_leftover) = {
        let mut tls_stream = rustls::Stream::new(&mut tls_conn, &mut cancellable_io);
        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            match tls_stream.read(&mut chunk) {
                Ok(0) => {
                    write_simple_json_response(
                        &mut client_stream,
                        "502 Bad Gateway",
                        "window_bridge_tls_ws_eof",
                        "HTTPS upstream closed connection before WebSocket upgrade response",
                    );
                    return;
                }
                Ok(n) => {
                    raw.extend_from_slice(&chunk[..n]);
                    if let Some(end) = find_header_end(&raw) {
                        break end;
                    }
                    if raw.len() > MAX_BRIDGE_REQUEST_HEADER_BYTES {
                        write_simple_json_response(
                            &mut client_stream,
                            "502 Bad Gateway",
                            "window_bridge_tls_ws_headers_too_large",
                            "HTTPS upstream WebSocket upgrade headers exceeded limit",
                        );
                        return;
                    }
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => {
                    if !state.stop.load(Ordering::Acquire) {
                        let status = if err.kind() == ErrorKind::TimedOut {
                            "504 Gateway Timeout"
                        } else {
                            "502 Bad Gateway"
                        };
                        write_simple_json_response(
                            &mut client_stream,
                            status,
                            "window_bridge_tls_ws_read_failed",
                            &format!("Failed to read HTTPS WebSocket upgrade response: {err}"),
                        );
                    }
                    return;
                }
            }
        };
        let leftover = raw.split_off(header_end);
        (raw, leftover)
    };
    let upstream_tcp = cancellable_io.into_inner();

    let status_code =
        match validate_ws_upgrade_response_headers(&resp_header_bytes, &state.expected_instance_id)
        {
            Ok(code) => code,
            Err(error) => {
                write_simple_json_response(
                    &mut client_stream,
                    "502 Bad Gateway",
                    "window_bridge_tls_ws_invalid_response",
                    &format!("{error:#}"),
                );
                return;
            }
        };

    if write_all_cancellable(
        &mut client_stream,
        &resp_header_bytes,
        &state.stop,
        BRIDGE_CLIENT_IDLE_TIMEOUT,
    )
    .is_err()
        || client_stream.flush().is_err()
    {
        return;
    }
    if status_code != 101 {
        return;
    }

    // 3. Register active relay sockets and run full-duplex non-blocking TLS relay
    //    with immediate shutdown cancellation on bridge `Drop`.
    let Some(_relay_guard) = state.active_relay_sockets.register_pair(
        &client_stream,
        &upstream_tcp,
        &state.stop,
    ) else {
        return;
    };
    relay_client_and_tls_upstream(
        client_stream,
        upstream_tcp,
        tls_conn,
        upstream_leftover,
        client_leftover,
        &state.stop,
    );
}

fn relay_client_and_tls_upstream(
    mut client: TcpStream,
    mut upstream: TcpStream,
    mut tls: rustls::ClientConnection,
    initial_to_client: Vec<u8>,
    initial_to_upstream: Vec<u8>,
    stop: &AtomicBool,
) {
    let _ = client.set_read_timeout(None);
    let _ = client.set_write_timeout(None);
    let _ = upstream.set_read_timeout(None);
    let _ = upstream.set_write_timeout(None);
    if client.set_nonblocking(true).is_err() || upstream.set_nonblocking(true).is_err() {
        return;
    }

    let mut to_client: VecDeque<u8> = initial_to_client.into();
    let mut to_upstream: VecDeque<u8> = initial_to_upstream.into();
    let mut client_eof = false;
    let mut upstream_tcp_eof = false;
    let mut upstream_write_closed = false;
    let mut tls_plaintext_eof = false;
    let mut client_write_closed = false;
    let mut close_notify_sent = false;
    let mut buf = [0u8; 8192];

    loop {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let mut progressed = false;

        // 1. Feed queued client bytes into rustls plaintext writer.
        if upstream_write_closed {
            to_upstream.clear();
        }
        while !upstream_write_closed && !to_upstream.is_empty() {
            let (head, _) = to_upstream.as_slices();
            if head.is_empty() {
                to_upstream.make_contiguous();
                continue;
            }
            match tls.writer().write(head) {
                Ok(0) => break,
                Ok(n) => {
                    to_upstream.drain(..n);
                    progressed = true;
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => {
                    client_eof = true;
                    to_upstream.clear();
                    break;
                }
            }
        }
        if client_eof && to_upstream.is_empty() && !close_notify_sent && !upstream_write_closed {
            tls.send_close_notify();
            close_notify_sent = true;
            progressed = true;
        }

        // 2. Write encrypted TLS records to upstream TCP socket.
        while !upstream_write_closed && tls.wants_write() {
            match tls.write_tls(&mut upstream) {
                Ok(0) => {
                    upstream_write_closed = true;
                    upstream_tcp_eof = true;
                    to_upstream.clear();
                    progressed = true;
                    break;
                }
                Ok(_) => progressed = true,
                Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => {
                    upstream_write_closed = true;
                    upstream_tcp_eof = true;
                    to_upstream.clear();
                    progressed = true;
                    break;
                }
            }
        }

        // 3. Read encrypted TLS records from upstream TCP socket & process packets.
        if !upstream_tcp_eof && to_client.len() < MAX_TLS_RELAY_BUFFER_BYTES {
            loop {
                match tls.read_tls(&mut upstream) {
                    Ok(0) => {
                        upstream_tcp_eof = true;
                        progressed = true;
                        break;
                    }
                    Ok(_) => {
                        progressed = true;
                        match tls.process_new_packets() {
                            Ok(io_state) => {
                                if io_state.peer_has_closed() {
                                    upstream_tcp_eof = true;
                                }
                            }
                            Err(_) => {
                                upstream_tcp_eof = true;
                                tls_plaintext_eof = true;
                                break;
                            }
                        }
                        if upstream_tcp_eof || to_client.len() >= MAX_TLS_RELAY_BUFFER_BYTES {
                            break;
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => {
                        upstream_tcp_eof = true;
                        progressed = true;
                        break;
                    }
                }
            }
        }

        // 4. Drain decrypted upstream plaintext into to_client queue until either
        //    the queue fills, rustls needs more ciphertext, or plaintext EOF is reached.
        while !tls_plaintext_eof && to_client.len() < MAX_TLS_RELAY_BUFFER_BYTES {
            let max_read = (MAX_TLS_RELAY_BUFFER_BYTES - to_client.len()).min(buf.len());
            match tls.reader().read(&mut buf[..max_read]) {
                Ok(0) => {
                    tls_plaintext_eof = true;
                    upstream_tcp_eof = true;
                    progressed = true;
                    break;
                }
                Ok(n) => {
                    to_client.extend(&buf[..n]);
                    progressed = true;
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => {
                    if upstream_tcp_eof {
                        // Peer closed TCP without TLS close_notify and no more plaintext remains.
                        tls_plaintext_eof = true;
                        progressed = true;
                    }
                    break;
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => {
                    tls_plaintext_eof = true;
                    upstream_tcp_eof = true;
                    progressed = true;
                    break;
                }
            }
        }

        // 5. Write queued upstream plaintext to client TCP socket.
        while !client_write_closed && !to_client.is_empty() {
            let (head, _) = to_client.as_slices();
            if head.is_empty() {
                to_client.make_contiguous();
                continue;
            }
            match client.write(head) {
                Ok(0) => {
                    client_eof = true;
                    client_write_closed = true;
                    upstream_tcp_eof = true;
                    tls_plaintext_eof = true;
                    to_client.clear();
                    progressed = true;
                    break;
                }
                Ok(n) => {
                    to_client.drain(..n);
                    progressed = true;
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => {
                    client_eof = true;
                    client_write_closed = true;
                    upstream_tcp_eof = true;
                    tls_plaintext_eof = true;
                    to_client.clear();
                    progressed = true;
                    break;
                }
            }
        }
        if tls_plaintext_eof && to_client.is_empty() && !client_write_closed {
            let _ = client.shutdown(Shutdown::Write);
            client_write_closed = true;
            progressed = true;
        }

        // 6. Read plaintext frames from client TCP socket into to_upstream queue.
        if !client_eof && !upstream_write_closed && to_upstream.len() < MAX_TLS_RELAY_BUFFER_BYTES {
            loop {
                let max_read = (MAX_TLS_RELAY_BUFFER_BYTES - to_upstream.len()).min(buf.len());
                if max_read == 0 {
                    break;
                }
                match client.read(&mut buf[..max_read]) {
                    Ok(0) => {
                        client_eof = true;
                        progressed = true;
                        break;
                    }
                    Ok(n) => {
                        to_upstream.extend(&buf[..n]);
                        progressed = true;
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => {
                        client_eof = true;
                        progressed = true;
                        break;
                    }
                }
            }
        }

        // Check clean termination: all decrypted upstream bytes delivered and TLS writes drained.
        if tls_plaintext_eof && to_client.is_empty() && (upstream_write_closed || !tls.wants_write())
        {
            break;
        }
        if client_eof && to_upstream.is_empty() && tls_plaintext_eof && to_client.is_empty() {
            break;
        }

        if progressed {
            continue;
        }

        // Wait for socket readiness without busy-spinning.
        let want_client_read =
            !client_eof && !upstream_write_closed && to_upstream.len() < MAX_TLS_RELAY_BUFFER_BYTES;
        let want_client_write = !client_write_closed && !to_client.is_empty();
        let want_upstream_read = !upstream_tcp_eof && to_client.len() < MAX_TLS_RELAY_BUFFER_BYTES;
        let want_upstream_write = !upstream_write_closed && tls.wants_write();

        if !want_client_read && !want_client_write && !want_upstream_read && !want_upstream_write {
            break;
        }

        wait_relay_readiness(
            &client,
            want_client_read,
            want_client_write,
            &upstream,
            want_upstream_read,
            want_upstream_write,
        );
    }

    let _ = client.shutdown(Shutdown::Both);
    let _ = upstream.shutdown(Shutdown::Both);
}

#[cfg(unix)]
fn wait_relay_readiness(
    client: &TcpStream,
    client_read: bool,
    client_write: bool,
    upstream: &TcpStream,
    upstream_read: bool,
    upstream_write: bool,
) {
    use std::os::unix::io::AsRawFd;
    let mut client_events: libc::c_short = 0;
    if client_read {
        client_events |= libc::POLLIN;
    }
    if client_write {
        client_events |= libc::POLLOUT;
    }
    let mut upstream_events: libc::c_short = 0;
    if upstream_read {
        upstream_events |= libc::POLLIN;
    }
    if upstream_write {
        upstream_events |= libc::POLLOUT;
    }
    let mut fds = [
        libc::pollfd {
            fd: if client_events != 0 {
                client.as_raw_fd()
            } else {
                -1
            },
            events: client_events,
            revents: 0,
        },
        libc::pollfd {
            fd: if upstream_events != 0 {
                upstream.as_raw_fd()
            } else {
                -1
            },
            events: upstream_events,
            revents: 0,
        },
    ];
    // SAFETY: `fds` points to a valid 2-element array of `libc::pollfd` with live socket FDs (or -1).
    unsafe {
        let _ = libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 100);
    }
}

#[cfg(not(unix))]
fn wait_relay_readiness(
    _client: &TcpStream,
    _client_read: bool,
    _client_write: bool,
    _upstream: &TcpStream,
    _upstream_read: bool,
    _upstream_write: bool,
) {
    thread::sleep(Duration::from_millis(2));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verified_loopback_http::{
        probe_loopback_health_matches_instance, DEFAULT_MAX_API_RESPONSE_BYTES,
        TEST_HTTPS_ROOT_CERT_PEM,
    };
    use std::process::{Command as ProcessCommand, Stdio};

    static TEST_TLS_ROOT_LOCK: Mutex<()> = Mutex::new(());

    struct TestTlsMaterial {
        _tempdir: tempfile::TempDir,
        ca_cert_pem: Vec<u8>,
        server_tls_config: Arc<rustls::ServerConfig>,
    }

    struct ResetTestCert;
    impl Drop for ResetTestCert {
        fn drop(&mut self) {
            *TEST_HTTPS_ROOT_CERT_PEM
                .write()
                .unwrap_or_else(|p| p.into_inner()) = None;
        }
    }

    fn generate_test_tls_material() -> TestTlsMaterial {
        let tempdir = tempfile::tempdir().expect("tempdir for TLS cert");
        let ca_key_path = tempdir.path().join("ca.key.pem");
        let ca_cert_path = tempdir.path().join("ca.cert.pem");
        let leaf_key_path = tempdir.path().join("leaf.key.pem");
        let leaf_csr_path = tempdir.path().join("leaf.csr.pem");
        let leaf_ext_path = tempdir.path().join("leaf.ext");
        let leaf_cert_path = tempdir.path().join("leaf.cert.pem");
        let leaf_cert_der_path = tempdir.path().join("leaf.cert.der");
        let leaf_key_der_path = tempdir.path().join("leaf.key.der");
        assert!(ProcessCommand::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-keyout",
                ca_key_path.to_str().unwrap(),
                "-out",
                ca_cert_path.to_str().unwrap(),
                "-days",
                "1",
                "-nodes",
                "-subj",
                "/CN=FullmagWindowBridgeTestCA",
                "-addext",
                "basicConstraints=critical,CA:TRUE",
                "-addext",
                "keyUsage=critical,keyCertSign,cRLSign",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success()));
        assert!(ProcessCommand::new("openssl")
            .args([
                "req",
                "-newkey",
                "rsa:2048",
                "-keyout",
                leaf_key_path.to_str().unwrap(),
                "-out",
                leaf_csr_path.to_str().unwrap(),
                "-nodes",
                "-subj",
                "/CN=127.0.0.1",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success()));
        std::fs::write(
            &leaf_ext_path,
            "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=IP:127.0.0.1\n",
        )
        .unwrap();
        assert!(ProcessCommand::new("openssl")
            .args([
                "x509",
                "-req",
                "-in",
                leaf_csr_path.to_str().unwrap(),
                "-CA",
                ca_cert_path.to_str().unwrap(),
                "-CAkey",
                ca_key_path.to_str().unwrap(),
                "-CAcreateserial",
                "-out",
                leaf_cert_path.to_str().unwrap(),
                "-days",
                "1",
                "-extfile",
                leaf_ext_path.to_str().unwrap(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success()));
        assert!(ProcessCommand::new("openssl")
            .args([
                "x509",
                "-in",
                leaf_cert_path.to_str().unwrap(),
                "-outform",
                "DER",
                "-out",
                leaf_cert_der_path.to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .success());
        assert!(ProcessCommand::new("openssl")
            .args([
                "pkcs8",
                "-topk8",
                "-nocrypt",
                "-in",
                leaf_key_path.to_str().unwrap(),
                "-outform",
                "DER",
                "-out",
                leaf_key_der_path.to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .success());

        let ca_cert_pem = std::fs::read(&ca_cert_path).unwrap();
        let leaf_cert_der =
            rustls_pki_types::CertificateDer::from(std::fs::read(&leaf_cert_der_path).unwrap());
        let leaf_key_der = rustls_pki_types::PrivateKeyDer::Pkcs8(
            rustls_pki_types::PrivatePkcs8KeyDer::from(
                std::fs::read(&leaf_key_der_path).unwrap(),
            ),
        );
        let server_tls_config = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![leaf_cert_der], leaf_key_der)
            .unwrap(),
        );
        TestTlsMaterial {
            _tempdir: tempdir,
            ca_cert_pem,
            server_tls_config,
        }
    }

    fn read_http_req_on_socket(reader: &mut BufReader<&mut TcpStream>) -> Option<String> {
        let mut head = Vec::new();
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = reader.read_until(b'\n', &mut line).ok()?;
            if n == 0 {
                return None;
            }
            head.extend_from_slice(&line);
            if head.ends_with(b"\r\n\r\n") || head.ends_with(b"\n\n") {
                break;
            }
        }
        let head_str = String::from_utf8_lossy(&head).into_owned();
        let content_len = head_str
            .lines()
            .skip(1)
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                if k.trim().eq_ignore_ascii_case("content-length") {
                    v.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        if content_len > 0 {
            let mut body = vec![0u8; content_len];
            reader.read_exact(&mut body).ok()?;
        }
        Some(head_str)
    }

    #[test]
    fn bridge_splits_static_cookie_from_api_ws_capability_and_never_leaks_secrets() {
        let uuid = "44444444-4444-4444-8444-444444444444";
        let secret = "p0-bridge-bearer-secret";

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock upstream");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let upstream_calls = Arc::new(AtomicUsize::new(0));
        let upstream_calls_srv = Arc::clone(&upstream_calls);
        let upstream_cookies = Arc::new(Mutex::new(Vec::<String>::new()));
        let upstream_cookies_srv = Arc::clone(&upstream_cookies);
        let upstream_ws_protocols = Arc::new(Mutex::new(Vec::<String>::new()));
        let upstream_ws_protocols_srv = Arc::clone(&upstream_ws_protocols);
        let upstream_seen_headers = Arc::new(Mutex::new(Vec::<String>::new()));
        let upstream_seen_headers_srv = Arc::clone(&upstream_seen_headers);

        let server = thread::spawn(move || {
            while !stop_srv.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let upstream_calls_conn = Arc::clone(&upstream_calls_srv);
                        let upstream_cookies_conn = Arc::clone(&upstream_cookies_srv);
                        let upstream_ws_protocols_conn = Arc::clone(&upstream_ws_protocols_srv);
                        let upstream_seen_headers_conn = Arc::clone(&upstream_seen_headers_srv);
                        thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                            let mut reader = BufReader::new(&mut stream);
                            while let Some(req) = read_http_req_on_socket(&mut reader) {
                                let first = req.lines().next().unwrap_or_default();
                                if first.starts_with("GET /healthz ") {
                                    let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                                    let resp = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                        body.len()
                                    );
                                    if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                        break;
                                    }
                                    continue;
                                }
                                upstream_calls_conn.fetch_add(1, Ordering::AcqRel);
                                upstream_seen_headers_conn.lock().unwrap().push(req.clone());
                                for line in req.lines().skip(1) {
                                    let lower_line = line.to_ascii_lowercase();
                                    if lower_line.starts_with("cookie:") {
                                        upstream_cookies_conn
                                            .lock()
                                            .unwrap()
                                            .push(line.to_string());
                                    }
                                    if lower_line.starts_with("sec-websocket-protocol:") {
                                        upstream_ws_protocols_conn
                                            .lock()
                                            .unwrap()
                                            .push(line.to_string());
                                    }
                                }
                                let lower = req.to_ascii_lowercase();
                                let authorized =
                                    lower.contains(&format!("authorization: bearer {secret}"))
                                        && lower.contains(&format!("x-fullmag-api-instance: {uuid}"));
                                if !authorized {
                                    let _ = reader.get_mut().write_all(
                                        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                                    );
                                    break;
                                }
                                if first.starts_with("GET /v2/sessions/s1/events/ws ")
                                    && lower.contains("upgrade: websocket")
                                {
                                    let upgrade_resp = format!(
                                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: dummy\r\nSec-WebSocket-Protocol: fullmag.live.v1\r\nx-fullmag-api-instance: {uuid}\r\n\r\n"
                                    );
                                    if reader.get_mut().write_all(upgrade_resp.as_bytes()).is_err()
                                    {
                                        break;
                                    }
                                    let mut ping = [0u8; 4];
                                    if reader.read_exact(&mut ping).is_ok() && &ping == b"ping" {
                                        let _ = reader.get_mut().write_all(b"pong");
                                        let _ = reader.get_mut().flush();
                                    }
                                    break;
                                }
                                let body = if first.starts_with("GET /workspace/ ")
                                    || first.starts_with("GET / ")
                                {
                                    "<html><body>Fullmag Control Room</body></html>"
                                } else {
                                    r#"{"sessions":[{"session_id":"s1"}]}"#
                                };
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                    body.len()
                                );
                                if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                    break;
                                }
                            }
                        });
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let bridge = LocalAuthorizedWindowBridge::start(
            ApiEndpoint {
                scheme: "http".to_string(),
                host: "127.0.0.1".to_string(),
                port,
            },
            uuid.to_string(),
            secret.to_string(),
        )
        .expect("start bridge");

        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        let bootstrap = bridge.session_bootstrap();
        assert!(bootstrap
            .validate_for_url(&format!(
                "{}/workspace/?fullmag_api_instance={uuid}",
                bridge.base_url()
            ))
            .is_ok());
        assert_ne!(bootstrap.static_cookie_value, bootstrap.api_capability_token);
        let static_cookie = bootstrap.to_static_cookie_header_value();
        let api_bearer = bootstrap.to_bearer_header_value();
        let ws_auth_proto = bootstrap.to_ws_auth_subprotocol();

        // 1. Unauthenticated visits to /, /workspace/, /v2/sessions, AND WS ALL get 403
        //    and NEVER receive Set-Cookie or reach the upstream API!
        for path in ["/", "/workspace/", "/v2/sessions"] {
            let resp = http
                .get(format!("{}{path}", bridge.base_url()))
                .send()
                .expect("unauth request");
            assert_eq!(
                resp.status().as_u16(),
                403,
                "unauthenticated {path} must fail closed"
            );
            assert!(
                resp.headers().get(reqwest::header::SET_COOKIE).is_none(),
                "bridge MUST NEVER emit Set-Cookie on {path}"
            );
        }

        // 2. P0.1 CRITICAL: Valid static_cookie ALONE MUST return 403 for ALL API routes,
        //    traversal attempts, percent-encoded /%762, non-GET/HEAD methods, and WS upgrades!
        for forbidden_with_cookie_only in [
            "/v2/sessions",
            "/v1/legacy",
            "/openapi.json",
            "/healthz",
            "/readyz",
            "/workspace/../v2/sessions",
            "/workspace/%2e%2e/v2/sessions",
            "/%762/sessions",
        ] {
            let mut raw = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
            raw.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            raw.write_all(
                format!(
                    "GET {forbidden_with_cookie_only} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nCookie: {static_cookie}\r\nConnection: close\r\n\r\n",
                    bridge.port()
                )
                .as_bytes(),
            )
            .unwrap();
            let mut resp_text = String::new();
            raw.read_to_string(&mut resp_text).unwrap();
            assert!(
                resp_text.starts_with("HTTP/1.1 403 "),
                "static_cookie alone MUST fail closed (403) on {forbidden_with_cookie_only}: {resp_text}"
            );
        }
        // POST even on /workspace/ with static_cookie alone MUST get 403!
        let post_static_only = http
            .post(format!("{}/workspace/", bridge.base_url()))
            .header(reqwest::header::COOKIE, &static_cookie)
            .send()
            .unwrap();
        assert_eq!(post_static_only.status().as_u16(), 403);

        // WS upgrade with valid static_cookie ONLY (no capability subprotocol) MUST get 403!
        let mut cookie_only_ws = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        cookie_only_ws
            .write_all(
                format!(
                    "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nCookie: {static_cookie}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: fullmag.live.v1\r\n\r\n",
                    bridge.port(),
                    bridge.port()
                )
                .as_bytes(),
            )
            .unwrap();
        let mut cookie_only_ws_resp = String::new();
        cookie_only_ws
            .read_to_string(&mut cookie_only_ws_resp)
            .unwrap();
        assert!(
            cookie_only_ws_resp.starts_with("HTTP/1.1 403 "),
            "WS with static_cookie only must return 403: {cookie_only_ws_resp}"
        );
        assert_eq!(
            upstream_calls.load(Ordering::Acquire),
            0,
            "cookie-only API/WS probes must NEVER reach upstream API"
        );

        // 3. Static cookie unlocks read-only GET / and GET /workspace/ (and verify_static_root_ready).
        assert!(bridge.verify_static_root_ready(Duration::from_secs(5)));
        let shell_resp = http
            .get(format!("{}/workspace/", bridge.base_url()))
            .header(reqwest::header::COOKIE, &static_cookie)
            .send()
            .unwrap();
        assert_eq!(shell_resp.status().as_u16(), 200);
        assert!(shell_resp.headers().get(reqwest::header::SET_COOKIE).is_none());

        // 4. Origin-bound api_capability_token unlocks REST /v2/... (without needing any cookie!)
        let api_resp = http
            .get(format!("{}/v2/sessions", bridge.base_url()))
            .header(reqwest::header::AUTHORIZATION, &api_bearer)
            .send()
            .unwrap();
        assert_eq!(api_resp.status().as_u16(), 200);
        assert!(api_resp.text().unwrap().contains("\"session_id\":\"s1\""));

        // Cross-origin request with valid api_capability_token STILL gets 403!
        let evil_origin = http
            .get(format!("{}/v2/sessions", bridge.base_url()))
            .header(reqwest::header::AUTHORIZATION, &api_bearer)
            .header(reqwest::header::ORIGIN, "https://evil.example")
            .send()
            .unwrap();
        assert_eq!(evil_origin.status().as_u16(), 403);

        // Duplicate/ambiguous Sec-Fetch-Site header STILL gets 403!
        let mut dup_sfs = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        dup_sfs
            .write_all(
                format!(
                    "GET /v2/sessions HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: {api_bearer}\r\nSec-Fetch-Site: same-origin\r\nSec-Fetch-Site: cross-site\r\nConnection: close\r\n\r\n",
                    bridge.port()
                )
                .as_bytes(),
            )
            .unwrap();
        let mut dup_sfs_resp = String::new();
        dup_sfs.read_to_string(&mut dup_sfs_resp).unwrap();
        assert!(
            dup_sfs_resp.starts_with("HTTP/1.1 403 "),
            "duplicate Sec-Fetch-Site must fail closed with 403: {dup_sfs_resp}"
        );

        // 5. Authorized WS upgrade with fullmag.auth.b64.<b64url> + fullmag.live.v1 + api-instance
        //    succeeds, relays frames, preserves fullmag.live.v1 / api-instance, and strips fullmag.auth.*!
        let mut ws_stream = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        ws_stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        ws_stream
            .write_all(
                format!(
                    "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: fullmag.live.v1, fullmag.api-instance.{uuid}, {ws_auth_proto}\r\n\r\n",
                    bridge.port(),
                    bridge.port()
                )
                .as_bytes(),
            )
            .unwrap();
        let mut ws_reader = BufReader::new(ws_stream);
        let mut ws_head = String::new();
        loop {
            let mut line = String::new();
            let n = ws_reader.read_line(&mut line).unwrap();
            assert!(n > 0);
            ws_head.push_str(&line);
            if ws_head.ends_with("\r\n\r\n") {
                break;
            }
        }
        assert!(ws_head.starts_with("HTTP/1.1 101 "), "{ws_head}");
        ws_reader.get_mut().write_all(b"ping").unwrap();
        ws_reader.get_mut().flush().unwrap();
        let mut pong = [0u8; 4];
        ws_reader.read_exact(&mut pong).unwrap();
        assert_eq!(&pong, b"pong");

        drop(bridge);
        stop.store(true, Ordering::Release);
        server.join().unwrap();

        assert!(
            upstream_cookies.lock().unwrap().is_empty(),
            "bridge static cookie must NEVER leak to upstream API"
        );
        let ws_protos = upstream_ws_protocols.lock().unwrap();
        assert_eq!(ws_protos.len(), 1);
        assert!(ws_protos[0].contains("fullmag.live.v1"));
        assert!(ws_protos[0].contains(&format!("fullmag.api-instance.{uuid}")));
        assert!(
            !ws_protos[0].contains("fullmag.auth."),
            "bridge WS auth capability subprotocol must NEVER leak upstream: {}",
            ws_protos[0]
        );
        for req in upstream_seen_headers.lock().unwrap().iter() {
            assert!(
                !req.contains(&bootstrap.api_capability_token),
                "bridge api_capability_token must NEVER leak upstream"
            );
            assert!(
                !req.contains(&bootstrap.static_cookie_value),
                "bridge static_cookie_value must NEVER leak upstream"
            );
        }
    }

    #[test]
    fn bootstrap_stdin_parser_validates_origin_independent_secrets_and_fails_closed() {
        let valid = WindowBridgeSessionBootstrap {
            schema: WINDOW_BRIDGE_BOOTSTRAP_SCHEMA.to_string(),
            origin: "http://127.0.0.1:45123".to_string(),
            static_cookie_name: "fullmag_window_static_45123".to_string(),
            static_cookie_value:
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            api_capability_token:
                "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210".to_string(),
        };
        let payload = format!("{}\n", serde_json::to_string(&valid).unwrap());
        let parsed = WindowBridgeSessionBootstrap::parse_from_reader(payload.as_bytes())
            .expect("valid bootstrap payload must parse");
        assert_eq!(parsed, valid);
        assert!(parsed
            .validate_for_url("http://127.0.0.1:45123/workspace/?fullmag_api_instance=11111111-1111-4111-8111-111111111111")
            .is_ok());
        let set_cookie = parsed.to_static_set_cookie_string().unwrap();
        assert!(set_cookie.contains("fullmag_window_static_45123="));
        assert!(set_cookie.contains("Domain=127.0.0.1; Path=/; HttpOnly; SameSite=Strict"));
        assert!(!set_cookie.contains(&valid.api_capability_token));

        // Identical static cookie and API capability token MUST fail closed.
        let mut duplicate_secret = valid.clone();
        duplicate_secret.api_capability_token = valid.static_cookie_value.clone();
        assert!(WindowBridgeSessionBootstrap::parse_from_reader(
            serde_json::to_string(&duplicate_secret)
                .unwrap()
                .as_bytes()
        )
        .is_err());

        // Origin port mismatch fails closed.
        assert!(parsed
            .validate_for_url("http://127.0.0.1:45124/workspace/")
            .is_err());
        // Host mismatch (localhost vs 127.0.0.1 or remote) fails closed.
        assert!(parsed
            .validate_for_url("http://localhost:45123/workspace/")
            .is_err());
        assert!(parsed
            .validate_for_url("https://evil.example:45123/workspace/")
            .is_err());
        // Empty stdin fails closed.
        assert!(WindowBridgeSessionBootstrap::parse_from_reader(&b""[..]).is_err());
        // Bad schema fails closed.
        let mut bad_schema = valid.clone();
        bad_schema.schema = "fullmag.wrong.v1".to_string();
        assert!(WindowBridgeSessionBootstrap::parse_from_reader(
            serde_json::to_string(&bad_schema).unwrap().as_bytes()
        )
        .is_err());
        // Cookie name port mismatch fails closed.
        let mut bad_cookie_name = valid.clone();
        bad_cookie_name.static_cookie_name = "fullmag_window_static_99999".to_string();
        assert!(WindowBridgeSessionBootstrap::parse_from_reader(
            serde_json::to_string(&bad_cookie_name).unwrap().as_bytes()
        )
        .is_err());

        // Local authoring/operator headers are stripped on non-loopback upstreams,
        // while preserved on local loopback sidecar upstreams.
        assert!(should_strip_local_secret_header(
            "x-fullmag-authoring-pin",
            false
        ));
        assert!(should_strip_local_secret_header(
            "x-fullmag-operator-token",
            false
        ));
        assert!(should_strip_local_secret_header(
            "x-fullmag-compute-operator-token",
            false
        ));
        assert!(!should_strip_local_secret_header(
            "x-fullmag-authoring-pin",
            true
        ));
        assert!(!should_strip_local_secret_header(
            "x-fullmag-operator-token",
            true
        ));
        assert!(!should_strip_local_secret_header(
            "x-fullmag-compute-operator-token",
            true
        ));
        assert!(is_bridge_set_cookie_header(
            "set-cookie",
            "fullmag_window_static_12345=spoof; Path=/"
        ));
        assert!(is_bridge_set_cookie_header(
            "set-cookie",
            "fullmag_window_bridge_session_12345=spoof; Path=/"
        ));
        assert!(is_bridge_set_cookie_header(
            "set-cookie",
            "fullmag_window_bridge_session=spoof; Path=/"
        ));
        assert!(!is_bridge_set_cookie_header(
            "set-cookie",
            "other_cookie=1; Path=/"
        ));
    }

    #[test]
    fn verified_loopback_client_never_replays_post_on_reused_eof_or_timeout_but_retries_get() {
        let uuid = "66666666-6666-4666-8666-666666666666";
        let secret = "p1-2-no-post-replay-secret";

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock API");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let post_eof_calls = Arc::new(AtomicUsize::new(0));
        let post_eof_calls_srv = Arc::clone(&post_eof_calls);
        let post_timeout_calls = Arc::new(AtomicUsize::new(0));
        let post_timeout_calls_srv = Arc::clone(&post_timeout_calls);
        let get_retry_calls = Arc::new(AtomicUsize::new(0));
        let get_retry_calls_srv = Arc::clone(&get_retry_calls);

        let server = thread::spawn(move || {
            while !stop_srv.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                        let mut reader = BufReader::new(&mut stream);
                        while let Some(req) = read_http_req_on_socket(&mut reader) {
                            let first = req.lines().next().unwrap_or_default();
                            if first.starts_with("GET /healthz ") {
                                let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                    body.len()
                                );
                                if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                    break;
                                }
                            } else if first.starts_with("GET /v2/warm ") {
                                let body = r#"{"ok":true}"#;
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                    body.len()
                                );
                                if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                    break;
                                }
                            } else if first.starts_with("POST /v2/sessions-eof ") {
                                // Simulate server committing POST then dropping TCP before headers!
                                post_eof_calls_srv.fetch_add(1, Ordering::AcqRel);
                                break;
                            } else if first.starts_with("POST /v2/sessions-slow ") {
                                post_timeout_calls_srv.fetch_add(1, Ordering::AcqRel);
                                thread::sleep(Duration::from_millis(600));
                                break;
                            } else if first.starts_with("GET /v2/retry-get ") {
                                let attempt = get_retry_calls_srv.fetch_add(1, Ordering::AcqRel) + 1;
                                if attempt == 1 {
                                    // Close reused socket before headers -> safe GET retries once!
                                    break;
                                }
                                let body = r#"{"retried":true}"#;
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                    body.len()
                                );
                                if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let client = VerifiedLoopbackHttpClient::new();

        // 1. Warm keep-alive socket, then POST hits pre-header EOF -> MUST NOT REPLAY!
        let warm = client
            .send(
                "GET",
                &format!("http://127.0.0.1:{port}/v2/warm"),
                &[],
                None,
                secret,
                uuid,
                Duration::from_secs(2),
                DEFAULT_MAX_API_RESPONSE_BYTES,
            )
            .expect("warm keep-alive GET");
        assert_eq!(warm.status, 200);

        let post_eof = client.send(
            "POST",
            &format!("http://127.0.0.1:{port}/v2/sessions-eof"),
            &[("Content-Type".to_string(), "application/json".to_string())],
            Some(br#"{"create_new_slot":true}"#),
            secret,
            uuid,
            Duration::from_secs(2),
            DEFAULT_MAX_API_RESPONSE_BYTES,
        );
        assert!(
            post_eof.is_err(),
            "POST with pre-header EOF on reused socket must fail closed"
        );
        assert_eq!(
            post_eof_calls.load(Ordering::Acquire),
            1,
            "mutating POST MUST NEVER be replayed on reused-socket EOF"
        );

        // 2. Warm keep-alive socket, then POST times out -> MUST NOT REPLAY!
        assert_eq!(
            client
                .send(
                    "GET",
                    &format!("http://127.0.0.1:{port}/v2/warm"),
                    &[],
                    None,
                    secret,
                    uuid,
                    Duration::from_secs(2),
                    DEFAULT_MAX_API_RESPONSE_BYTES,
                )
                .unwrap()
                .status,
            200
        );
        let post_slow = client.send(
            "POST",
            &format!("http://127.0.0.1:{port}/v2/sessions-slow"),
            &[("Content-Type".to_string(), "application/json".to_string())],
            Some(br#"{"create_new_slot":true}"#),
            secret,
            uuid,
            Duration::from_millis(200),
            DEFAULT_MAX_API_RESPONSE_BYTES,
        );
        assert!(post_slow.is_err());
        assert_eq!(post_timeout_calls.load(Ordering::Acquire), 1);

        // 3. Warm keep-alive socket, then safe GET hits pre-header EOF -> RETRIES ONCE seamlessly!
        assert_eq!(
            client
                .send(
                    "GET",
                    &format!("http://127.0.0.1:{port}/v2/warm"),
                    &[],
                    None,
                    secret,
                    uuid,
                    Duration::from_secs(2),
                    DEFAULT_MAX_API_RESPONSE_BYTES,
                )
                .unwrap()
                .status,
            200
        );
        let retried = client
            .send(
                "GET",
                &format!("http://127.0.0.1:{port}/v2/retry-get"),
                &[],
                None,
                secret,
                uuid,
                Duration::from_secs(2),
                DEFAULT_MAX_API_RESPONSE_BYTES,
            )
            .expect("safe GET must retry once after reused-socket pre-header EOF");
        assert_eq!(retried.status, 200);
        assert_eq!(get_retry_calls.load(Ordering::Acquire), 2);

        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn bridge_streams_66_mib_response_and_returns_413_above_128_mib_request() {
        let uuid = "77777777-7777-4777-8777-777777777777";
        let secret = "p1-6-stream-secret";
        let total_stream_bytes: usize = 66 * 1024 * 1024; // 66 MiB (> old 64 MiB cap!)

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind streaming upstream");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let server = thread::spawn(move || {
            let pattern_chunk = vec![0xA5u8; 64 * 1024];
            while !stop_srv.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                        let mut reader = BufReader::new(&mut stream);
                        while let Some(req) = read_http_req_on_socket(&mut reader) {
                            let first = req.lines().next().unwrap_or_default();
                            if first.starts_with("GET /healthz ") {
                                let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                    body.len()
                                );
                                if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                    break;
                                }
                            } else if first.starts_with("GET /v2/archive-chunked ") {
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nx-fullmag-api-instance: {uuid}\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\n"
                                );
                                if reader.get_mut().write_all(head.as_bytes()).is_err() {
                                    break;
                                }
                                let mut remaining = total_stream_bytes;
                                let mut ok = true;
                                while remaining > 0 {
                                    let n = remaining.min(pattern_chunk.len());
                                    let chunk_head = format!("{n:x}\r\n");
                                    if reader.get_mut().write_all(chunk_head.as_bytes()).is_err()
                                        || reader.get_mut().write_all(&pattern_chunk[..n]).is_err()
                                        || reader.get_mut().write_all(b"\r\n").is_err()
                                    {
                                        ok = false;
                                        break;
                                    }
                                    remaining -= n;
                                }
                                if !ok || reader.get_mut().write_all(b"0\r\n\r\n").is_err() {
                                    break;
                                }
                                let _ = reader.get_mut().flush();
                            } else if first.starts_with("GET /v2/archive-fixed ") {
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {total_stream_bytes}\r\nConnection: keep-alive\r\n\r\n"
                                );
                                if reader.get_mut().write_all(head.as_bytes()).is_err() {
                                    break;
                                }
                                let mut remaining = total_stream_bytes;
                                let mut ok = true;
                                while remaining > 0 {
                                    let n = remaining.min(pattern_chunk.len());
                                    if reader.get_mut().write_all(&pattern_chunk[..n]).is_err() {
                                        ok = false;
                                        break;
                                    }
                                    remaining -= n;
                                }
                                if !ok {
                                    break;
                                }
                                let _ = reader.get_mut().flush();
                            } else {
                                let resp = format!(
                                    "HTTP/1.1 404 Not Found\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\n{{}}"
                                );
                                if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let bridge = LocalAuthorizedWindowBridge::start(
            ApiEndpoint {
                scheme: "http".to_string(),
                host: "127.0.0.1".to_string(),
                port,
            },
            uuid.to_string(),
            secret.to_string(),
        )
        .expect("start streaming bridge");
        let api_bearer = bridge.session_bootstrap().to_bearer_header_value();

        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();

        let mut expected_hasher = Sha256::new();
        let pattern_chunk = vec![0xA5u8; 64 * 1024];
        for _ in 0..(total_stream_bytes / pattern_chunk.len()) {
            expected_hasher.update(&pattern_chunk);
        }
        let expected_sha = expected_hasher.finalize();

        for path in ["/v2/archive-chunked", "/v2/archive-fixed"] {
            let mut resp = http
                .get(format!("{}{path}", bridge.base_url()))
                .header(reqwest::header::AUTHORIZATION, &api_bearer)
                .send()
                .expect("stream 66 MiB response");
            assert_eq!(resp.status().as_u16(), 200, "path {path} must succeed");
            let mut actual_hasher = Sha256::new();
            let mut total_read = 0usize;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = resp.read(&mut buf).expect("read streamed chunk");
                if n == 0 {
                    break;
                }
                actual_hasher.update(&buf[..n]);
                total_read += n;
            }
            assert_eq!(
                total_read, total_stream_bytes,
                "exact 66 MiB count for {path}"
            );
            assert_eq!(
                actual_hasher.finalize().as_slice(),
                expected_sha.as_slice(),
                "exact 66 MiB SHA-256 checksum for {path}"
            );
        }

        // Request with Content-Length > 128 MiB MUST return 413 Payload Too Large immediately!
        let oversized = (MAX_BRIDGE_REQUEST_BODY_BYTES as u64) + 1;
        let mut raw_413 = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        raw_413
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        raw_413
            .write_all(
                format!(
                    "POST /v2/sessions/import HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: {api_bearer}\r\nContent-Length: {oversized}\r\nConnection: close\r\n\r\n",
                    bridge.port()
                )
                .as_bytes(),
            )
            .unwrap();
        let mut raw_413_resp = String::new();
        raw_413.read_to_string(&mut raw_413_resp).unwrap();
        assert!(
            raw_413_resp.starts_with("HTTP/1.1 413 Payload Too Large\r\n"),
            "oversized upload must return 413 Payload Too Large: {raw_413_resp}"
        );
        assert!(raw_413_resp.contains("window_bridge_payload_too_large"));

        drop(bridge);
        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn bridge_handles_304_204_safe_relative_redirects_and_rejects_external_redirects() {
        let uuid = "77777777-7777-4777-8777-777777777778";
        let secret = "bridge-304-redirect-secret";

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock upstream");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let server = thread::spawn(move || {
            while !stop_srv.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut reader = BufReader::new(&mut stream);
                        while let Some(req) = read_http_req_on_socket(&mut reader) {
                            let first = req.lines().next().unwrap_or_default();
                            let resp = if first.starts_with("GET /healthz ") {
                                let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                    body.len()
                                )
                            } else if first.starts_with("GET /workspace?x=1 ") {
                                format!(
                                    "HTTP/1.1 307 Temporary Redirect\r\nLocation: /workspace/?x=1\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n"
                                )
                            } else if first.starts_with("GET /v2/etag-resource ") {
                                format!(
                                    "HTTP/1.1 304 Not Modified\r\nETag: \"v1\"\r\nx-fullmag-api-instance: {uuid}\r\nConnection: keep-alive\r\n\r\n"
                                )
                            } else if first.starts_with("DELETE /v2/sessions/s1 ") {
                                format!(
                                    "HTTP/1.1 204 No Content\r\nx-fullmag-api-instance: {uuid}\r\nConnection: keep-alive\r\n\r\n"
                                )
                            } else if first.starts_with("GET /v2/evil-abs ") {
                                format!(
                                    "HTTP/1.1 302 Found\r\nLocation: https://evil.example/steal\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n"
                                )
                            } else if first.starts_with("GET /v2/evil-proto-rel ") {
                                format!(
                                    "HTTP/1.1 302 Found\r\nLocation: //evil.example/steal\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n"
                                )
                            } else {
                                format!(
                                    "HTTP/1.1 404 Not Found\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\n{{}}"
                                )
                            };
                            if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                break;
                            }
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let bridge = LocalAuthorizedWindowBridge::start(
            ApiEndpoint {
                scheme: "http".to_string(),
                host: "127.0.0.1".to_string(),
                port,
            },
            uuid.to_string(),
            secret.to_string(),
        )
        .expect("start bridge");
        let bootstrap = bridge.session_bootstrap();
        let static_cookie = bootstrap.to_static_cookie_header_value();
        let api_bearer = bootstrap.to_bearer_header_value();

        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        let redir_resp = http
            .get(format!("{}/workspace?x=1", bridge.base_url()))
            .header(reqwest::header::COOKIE, &static_cookie)
            .send()
            .unwrap();
        assert_eq!(redir_resp.status().as_u16(), 307);
        assert_eq!(
            redir_resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some("/workspace/?x=1")
        );
        assert!(redir_resp.headers().get(reqwest::header::SET_COOKIE).is_none());

        let mut raw_304 = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        raw_304
            .write_all(
                format!(
                    "GET /v2/etag-resource HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: {api_bearer}\r\nIf-None-Match: \"v1\"\r\nConnection: close\r\n\r\n",
                    bridge.port()
                )
                .as_bytes(),
            )
            .unwrap();
        let mut raw_304_resp = String::new();
        raw_304.read_to_string(&mut raw_304_resp).unwrap();
        assert!(
            raw_304_resp.starts_with("HTTP/1.1 304 Not Modified\r\n"),
            "{raw_304_resp}"
        );
        assert!(!raw_304_resp.to_ascii_lowercase().contains("content-length:"));

        let mut raw_204 = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        raw_204
            .write_all(
                format!(
                    "DELETE /v2/sessions/s1 HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: {api_bearer}\r\nConnection: close\r\n\r\n",
                    bridge.port()
                )
                .as_bytes(),
            )
            .unwrap();
        let mut raw_204_resp = String::new();
        raw_204.read_to_string(&mut raw_204_resp).unwrap();
        assert!(
            raw_204_resp.starts_with("HTTP/1.1 204 No Content\r\n"),
            "{raw_204_resp}"
        );
        assert!(!raw_204_resp.to_ascii_lowercase().contains("content-length:"));

        for evil in ["/v2/evil-abs", "/v2/evil-proto-rel"] {
            assert_eq!(
                http.get(format!("{}{evil}", bridge.base_url()))
                    .header(reqwest::header::AUTHORIZATION, &api_bearer)
                    .send()
                    .unwrap()
                    .status()
                    .as_u16(),
                502
            );
        }

        drop(bridge);
        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn bridge_tunnels_verified_https_websocket_and_polls_static_readiness() {
        let _lock = TEST_TLS_ROOT_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let uuid = "99999999-9999-4999-8999-999999999999";
        let secret = "https-ws-bridge-secret";

        // Part 1: verify_static_root_ready polls through transient 503 startup responses until ready.
        let flaky_listener = TcpListener::bind("127.0.0.1:0").expect("bind flaky static server");
        let flaky_port = flaky_listener.local_addr().unwrap().port();
        flaky_listener.set_nonblocking(true).unwrap();
        let flaky_stop = Arc::new(AtomicBool::new(false));
        let flaky_stop_srv = Arc::clone(&flaky_stop);
        let root_attempts = Arc::new(AtomicUsize::new(0));
        let root_attempts_srv = Arc::clone(&root_attempts);
        let flaky_server = thread::spawn(move || {
            while !flaky_stop_srv.load(Ordering::Acquire) {
                match flaky_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut reader = BufReader::new(&mut stream);
                        while let Some(req) = read_http_req_on_socket(&mut reader) {
                            let first = req.lines().next().unwrap_or_default();
                            let resp = if first.starts_with("GET /healthz ") {
                                let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                    body.len()
                                )
                            } else {
                                let attempt = root_attempts_srv.fetch_add(1, Ordering::AcqRel) + 1;
                                if attempt < 3 {
                                    format!(
                                        "HTTP/1.1 503 Service Unavailable\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n"
                                    )
                                } else {
                                    let body = "<html>ready</html>";
                                    format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                        body.len()
                                    )
                                }
                            };
                            if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                break;
                            }
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        let flaky_bridge = LocalAuthorizedWindowBridge::start(
            ApiEndpoint {
                scheme: "http".to_string(),
                host: "127.0.0.1".to_string(),
                port: flaky_port,
            },
            uuid.to_string(),
            secret.to_string(),
        )
        .expect("start flaky bridge");
        assert!(flaky_bridge.verify_static_root_ready(Duration::from_secs(5)));
        assert!(root_attempts.load(Ordering::Acquire) >= 3);
        drop(flaky_bridge);
        flaky_stop.store(true, Ordering::Release);
        flaky_server.join().unwrap();

        // Part 2: Real verified TLS (rustls) HTTP + WebSocket upgrade + bidirectional frame relay!
        let tls_material = generate_test_tls_material();
        let _cert_reset = ResetTestCert;
        *TEST_HTTPS_ROOT_CERT_PEM.write().unwrap() = Some(tls_material.ca_cert_pem);

        let tls_listener = TcpListener::bind("127.0.0.1:0").expect("bind TLS server");
        let tls_port = tls_listener.local_addr().unwrap().port();
        tls_listener.set_nonblocking(true).unwrap();
        let tls_stop = Arc::new(AtomicBool::new(false));
        let tls_stop_srv = Arc::clone(&tls_stop);
        let tls_seen_auth = Arc::new(AtomicBool::new(false));
        let tls_seen_auth_srv = Arc::clone(&tls_seen_auth);
        let server_tls_config = Arc::clone(&tls_material.server_tls_config);
        let tls_server = thread::spawn(move || {
            while !tls_stop_srv.load(Ordering::Acquire) {
                match tls_listener.accept() {
                    Ok((mut stream, _)) => {
                        let cfg = Arc::clone(&server_tls_config);
                        let seen_auth = Arc::clone(&tls_seen_auth_srv);
                        thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
                            let Ok(mut conn) = rustls::ServerConnection::new(cfg) else {
                                return;
                            };
                            let mut tls = rustls::Stream::new(&mut conn, &mut stream);
                            let mut raw = Vec::new();
                            let mut buf = [0u8; 4096];
                            let header_end = loop {
                                match tls.read(&mut buf) {
                                    Ok(0) | Err(_) => return,
                                    Ok(n) => {
                                        raw.extend_from_slice(&buf[..n]);
                                        if let Some(pos) =
                                            raw.windows(4).position(|w| w == b"\r\n\r\n")
                                        {
                                            break pos + 4;
                                        }
                                    }
                                }
                            };
                            let req_head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                            let lower = req_head.to_ascii_lowercase();
                            let authorized = lower
                                .contains(&format!("authorization: bearer {secret}"))
                                && lower.contains(&format!("x-fullmag-api-instance: {uuid}"));
                            if authorized {
                                seen_auth.store(true, Ordering::Release);
                            }
                            if !authorized {
                                let _ = tls.write_all(
                                    b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                                );
                                let _ = tls.flush();
                                return;
                            }
                            if req_head.starts_with("GET /v2/sessions/s1/events/ws ")
                                && lower.contains("upgrade: websocket")
                            {
                                let upgrade_resp = format!(
                                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: tls-accept\r\nSec-WebSocket-Protocol: fullmag.live.v1\r\nx-fullmag-api-instance: {uuid}\r\n\r\n"
                                );
                                if tls.write_all(upgrade_resp.as_bytes()).is_err()
                                    || tls.flush().is_err()
                                {
                                    return;
                                }
                                let mut ping = Vec::from(&raw[header_end..]);
                                while ping.len() < b"tls-ws-ping".len() {
                                    match tls.read(&mut buf) {
                                        Ok(0) | Err(_) => return,
                                        Ok(n) => ping.extend_from_slice(&buf[..n]),
                                    }
                                }
                                if ping.starts_with(b"tls-ws-ping") {
                                    let _ = tls.write_all(b"tls-ws-pong");
                                    let _ = tls.flush();
                                }
                            } else {
                                let body = "<html>tls-ok</html>";
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                                let _ = tls.write_all(resp.as_bytes());
                                let _ = tls.flush();
                            }
                        });
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let tls_bridge = LocalAuthorizedWindowBridge::start(
            ApiEndpoint {
                scheme: "https".to_string(),
                host: "127.0.0.1".to_string(),
                port: tls_port,
            },
            uuid.to_string(),
            secret.to_string(),
        )
        .expect("start HTTPS window bridge");
        assert!(tls_bridge.verify_static_root_ready(Duration::from_secs(5)));
        let ws_auth_proto = tls_bridge.session_bootstrap().to_ws_auth_subprotocol();

        let mut ws_stream =
            TcpStream::connect(("127.0.0.1", tls_bridge.port())).expect("connect TLS bridge WS");
        ws_stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        ws_stream
            .write_all(
                format!(
                    "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: fullmag.live.v1, {ws_auth_proto}\r\n\r\n",
                    tls_bridge.port(),
                    tls_bridge.port()
                )
                .as_bytes(),
            )
            .unwrap();
        let mut ws_reader = BufReader::new(ws_stream);
        let mut ws_head = String::new();
        loop {
            let mut line = String::new();
            let n = ws_reader.read_line(&mut line).unwrap();
            assert!(n > 0);
            ws_head.push_str(&line);
            if ws_head.ends_with("\r\n\r\n") {
                break;
            }
        }
        assert!(ws_head.starts_with("HTTP/1.1 101 "), "{ws_head}");
        ws_reader.get_mut().write_all(b"tls-ws-ping").unwrap();
        ws_reader.get_mut().flush().unwrap();
        let mut pong = [0u8; 11];
        ws_reader.read_exact(&mut pong).unwrap();
        assert_eq!(&pong, b"tls-ws-pong");
        assert!(tls_seen_auth.load(Ordering::Acquire));

        // Removing trusted test CA fails TLS verification with 502 and NEVER transmits Bearer!
        tls_seen_auth.store(false, Ordering::Release);
        *TEST_HTTPS_ROOT_CERT_PEM.write().unwrap() = None;
        let mut untrusted_ws = TcpStream::connect(("127.0.0.1", tls_bridge.port())).unwrap();
        untrusted_ws
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        untrusted_ws
            .write_all(
                format!(
                    "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: fullmag.live.v1, {ws_auth_proto}\r\n\r\n",
                    tls_bridge.port(),
                    tls_bridge.port()
                )
                .as_bytes(),
            )
            .unwrap();
        let mut untrusted_resp = String::new();
        untrusted_ws.read_to_string(&mut untrusted_resp).unwrap();
        assert!(untrusted_resp.starts_with("HTTP/1.1 502 "), "{untrusted_resp}");
        assert!(!tls_seen_auth.load(Ordering::Acquire));

        drop(tls_bridge);
        tls_stop.store(true, Ordering::Release);
        tls_server.join().unwrap();
    }

    #[test]
    fn https_bridge_enforces_header_timeout_renewable_idle_and_drop_cancellation() {
        let _lock = TEST_TLS_ROOT_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let uuid = "abababab-abab-4bab-8bab-abababababab";
        let secret = "p1-5-https-timeout-secret";

        let tls_material = generate_test_tls_material();
        let _cert_reset = ResetTestCert;
        *TEST_HTTPS_ROOT_CERT_PEM.write().unwrap() = Some(tls_material.ca_cert_pem);

        let tls_listener = TcpListener::bind("127.0.0.1:0").expect("bind HTTPS timeout server");
        let tls_port = tls_listener.local_addr().unwrap().port();
        tls_listener.set_nonblocking(true).unwrap();

        let srv_stop = Arc::new(AtomicBool::new(false));
        let srv_stop_bg = Arc::clone(&srv_stop);
        let server_tls_config = Arc::clone(&tls_material.server_tls_config);
        let drop_stall_entered = Arc::new(AtomicBool::new(false));
        let drop_stall_entered_srv = Arc::clone(&drop_stall_entered);

        let server = thread::spawn(move || {
            while !srv_stop_bg.load(Ordering::Acquire) {
                match tls_listener.accept() {
                    Ok((mut stream, _)) => {
                        let cfg = Arc::clone(&server_tls_config);
                        let stop_conn = Arc::clone(&srv_stop_bg);
                        let entered = Arc::clone(&drop_stall_entered_srv);
                        thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                            let Ok(mut conn) = rustls::ServerConnection::new(cfg) else {
                                return;
                            };
                            let mut tls = rustls::Stream::new(&mut conn, &mut stream);
                            let mut raw = Vec::new();
                            let mut buf = [0u8; 4096];
                            let header_end = loop {
                                match tls.read(&mut buf) {
                                    Ok(0) | Err(_) => return,
                                    Ok(n) => {
                                        raw.extend_from_slice(&buf[..n]);
                                        if let Some(pos) =
                                            raw.windows(4).position(|w| w == b"\r\n\r\n")
                                        {
                                            break pos + 4;
                                        }
                                    }
                                }
                            };
                            let req_head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                            let first = req_head.lines().next().unwrap_or_default();
                            if first.starts_with("GET /v2/stall-before-headers ") {
                                // Hold connection open past https_header without replying.
                                let wait_until = Instant::now() + Duration::from_secs(4);
                                while !stop_conn.load(Ordering::Acquire)
                                    && Instant::now() < wait_until
                                {
                                    thread::sleep(Duration::from_millis(25));
                                }
                            } else if first.starts_with("GET /v2/stall-mid-body ") {
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nx-fullmag-api-instance: {uuid}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nhello\r\n"
                                );
                                if tls.write_all(head.as_bytes()).is_err() || tls.flush().is_err() {
                                    return;
                                }
                                let wait_until = Instant::now() + Duration::from_secs(4);
                                while !stop_conn.load(Ordering::Acquire)
                                    && Instant::now() < wait_until
                                {
                                    thread::sleep(Duration::from_millis(25));
                                }
                            } else if first.starts_with("GET /v2/stall-for-drop ") {
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nx-fullmag-api-instance: {uuid}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nstart\r\n"
                                );
                                if tls.write_all(head.as_bytes()).is_err() || tls.flush().is_err() {
                                    return;
                                }
                                entered.store(true, Ordering::Release);
                                let wait_until = Instant::now() + Duration::from_secs(10);
                                while !stop_conn.load(Ordering::Acquire)
                                    && Instant::now() < wait_until
                                {
                                    thread::sleep(Duration::from_millis(25));
                                }
                            } else if first.starts_with("GET /v2/slow-making-progress ") {
                                // Stream 5 chunks spaced 140ms apart (total ~700ms > 350ms idle timeout!)
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nx-fullmag-api-instance: {uuid}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                                );
                                if tls.write_all(head.as_bytes()).is_err() || tls.flush().is_err() {
                                    return;
                                }
                                for idx in 0..5 {
                                    thread::sleep(Duration::from_millis(140));
                                    let payload = format!("chunk-{idx}|");
                                    let frame = format!("{:x}\r\n{payload}\r\n", payload.len());
                                    if tls.write_all(frame.as_bytes()).is_err()
                                        || tls.flush().is_err()
                                    {
                                        return;
                                    }
                                }
                                let _ = tls.write_all(b"0\r\n\r\n");
                                let _ = tls.flush();
                            }
                        });
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let timeouts = WindowBridgeTimeouts {
            https_connect: Duration::from_secs(2),
            https_header: Duration::from_millis(350),
            https_idle: Duration::from_millis(350),
        };
        let bridge = LocalAuthorizedWindowBridge::start_with_timeouts(
            ApiEndpoint {
                scheme: "https".to_string(),
                host: "127.0.0.1".to_string(),
                port: tls_port,
            },
            uuid.to_string(),
            secret.to_string(),
            timeouts,
        )
        .expect("start HTTPS timeout bridge");
        let api_bearer = bridge.session_bootstrap().to_bearer_header_value();

        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        // (a) Stalled HTTPS upstream before headers -> 504 Gateway Timeout promptly.
        let t0 = Instant::now();
        let pre_head_resp = http
            .get(format!("{}/v2/stall-before-headers", bridge.base_url()))
            .header(reqwest::header::AUTHORIZATION, &api_bearer)
            .send()
            .expect("stall-before-headers should return 504");
        assert_eq!(pre_head_resp.status().as_u16(), 504);
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "504 header timeout took too long: {:?}",
            t0.elapsed()
        );

        // (b) Stalled HTTPS upstream mid-body -> aborts promptly within https_idle.
        let t1 = Instant::now();
        let mut mid_resp = http
            .get(format!("{}/v2/stall-mid-body", bridge.base_url()))
            .header(reqwest::header::AUTHORIZATION, &api_bearer)
            .send()
            .expect("headers should arrive before mid-body stall");
        assert_eq!(mid_resp.status().as_u16(), 200);
        let mut mid_body = Vec::new();
        let mid_read_res = mid_resp.read_to_end(&mut mid_body);
        assert!(
            mid_read_res.is_err(),
            "mid-body stalled chunked response must terminate with error instead of hanging"
        );
        assert!(
            t1.elapsed() < Duration::from_secs(2),
            "mid-body idle abort took too long: {:?}",
            t1.elapsed()
        );

        // (c) Multi-chunk HTTPS transfer whose TOTAL duration (~700ms) exceeds https_idle (350ms),
        //     while each chunk arrives within https_idle -> completes 200 OK with exact bytes!
        let slow_resp = http
            .get(format!("{}/v2/slow-making-progress", bridge.base_url()))
            .header(reqwest::header::AUTHORIZATION, &api_bearer)
            .send()
            .expect("progressive multi-chunk HTTPS transfer must succeed");
        assert_eq!(slow_resp.status().as_u16(), 200);
        assert_eq!(
            slow_resp.text().unwrap(),
            "chunk-0|chunk-1|chunk-2|chunk-3|chunk-4|"
        );

        // (d) Dropping bridge while an HTTPS worker is stalled mid-body cancels & joins in < 1s!
        let long_bridge = LocalAuthorizedWindowBridge::start_with_timeouts(
            ApiEndpoint {
                scheme: "https".to_string(),
                host: "127.0.0.1".to_string(),
                port: tls_port,
            },
            uuid.to_string(),
            secret.to_string(),
            WindowBridgeTimeouts {
                https_connect: Duration::from_secs(2),
                https_header: Duration::from_secs(5),
                https_idle: Duration::from_secs(30),
            },
        )
        .expect("start long-idle HTTPS bridge");
        let long_url = format!("{}/v2/stall-for-drop", long_bridge.base_url());
        let long_bearer = long_bridge.session_bootstrap().to_bearer_header_value();
        let client_handle = thread::spawn(move || {
            let client = reqwest::blocking::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap();
            if let Ok(mut resp) = client
                .get(long_url)
                .header(reqwest::header::AUTHORIZATION, long_bearer)
                .send()
            {
                let mut sink = Vec::new();
                let _ = resp.read_to_end(&mut sink);
            }
        });
        let wait_enter = Instant::now() + Duration::from_secs(3);
        while !drop_stall_entered.load(Ordering::Acquire) && Instant::now() < wait_enter {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            drop_stall_entered.load(Ordering::Acquire),
            "in-flight HTTPS request should reach mid-body stall before drop"
        );
        let drop_start = Instant::now();
        drop(long_bridge);
        assert!(
            drop_start.elapsed() < Duration::from_secs(1),
            "dropping bridge must cancel stalled HTTPS worker and join in < 1s, took {:?}",
            drop_start.elapsed()
        );
        client_handle.join().unwrap();

        drop(bridge);
        srv_stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn standalone_sidecar_and_script_run_flows_reject_rogue_uuid_and_serve_bridged_windows() {
        // Exercises BOTH P0.2 (standalone sidecar pre-generated UUID) AND P1.4 (script_run
        // authenticated verify_api_identity_for_target + second bridged window):
        // 1. Rogue listener returning a DIFFERENT valid UUID on /healthz is rejected by
        //    probe_loopback_health_matches_instance AND prepare_for_authoring_with_target AND
        //    verify_api_identity_for_target with ZERO Bearer ever transmitted!
        // 2. Legitimate listener matching the pre-generated UUID requires Bearer on OpenAPI
        //    (401 without Bearer is detected as persistent auth error), succeeds with Bearer,
        //    and serves BOTH main and script-run LocalAuthorizedWindowBridge instances cleanly
        //    with static cookie for /workspace/ and api_capability_token for REST & WS.
        let expected_uuid = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let rogue_uuid = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let secret = "standalone-desktop-sidecar-bearer-secret";
        let identity = fullmag_build_info::identity();
        let openapi_body = serde_json::json!({
            "openapi": "3.1.0",
            "paths": {
                "/v2/sessions/current/model/scene": {},
                "/v2/sessions/current/data/mesh-region-memberships": {},
                "/v2/sessions/current/simulation/objects/{object_id}/metrics": {}
            },
            "x-fullmag-build-identity": {
                "built_at_utc": identity.built_at_utc,
                "git_commit": identity.git_commit,
                "worktree_state": identity.worktree_state,
                "source_snapshot_sha256": identity.source_snapshot_sha256
            }
        })
        .to_string();

        // Rogue listener returning a valid canonical UUID that does NOT match expected_uuid.
        let rogue_listener = TcpListener::bind("127.0.0.1:0").expect("bind rogue API");
        let rogue_port = rogue_listener.local_addr().unwrap().port();
        rogue_listener.set_nonblocking(true).unwrap();
        let rogue_stop = Arc::new(AtomicBool::new(false));
        let rogue_stop_srv = Arc::clone(&rogue_stop);
        let rogue_saw_bearer = Arc::new(AtomicBool::new(false));
        let rogue_saw_bearer_srv = Arc::clone(&rogue_saw_bearer);
        let rogue_server = thread::spawn(move || {
            while !rogue_stop_srv.load(Ordering::Acquire) {
                match rogue_listener.accept() {
                    Ok((mut stream, _)) => {
                        let saw_bearer = Arc::clone(&rogue_saw_bearer_srv);
                        thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                            let mut reader = BufReader::new(&mut stream);
                            while let Some(req) = read_http_req_on_socket(&mut reader) {
                                if req.to_ascii_lowercase().contains("authorization:") {
                                    saw_bearer.store(true, Ordering::Release);
                                }
                                let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {rogue_uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                    body.len()
                                );
                                if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                    break;
                                }
                            }
                        });
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        assert!(
            !probe_loopback_health_matches_instance(
                rogue_port,
                expected_uuid,
                Duration::from_secs(1)
            ),
            "sidecar health probe MUST reject rogue UUID instead of adopting it"
        );
        let rogue_target = crate::application_attach::ApiConnectionTarget::loopback_http(rogue_port)
            .with_expected_instance_id(Some(expected_uuid.to_string()))
            .with_bearer_token(Some(secret.to_string()));
        let rogue_verify_err =
            crate::runtime_service_client::verify_api_identity_for_target(&rogue_target)
                .expect_err("verify_api_identity_for_target MUST reject rogue UUID");
        assert!(
            crate::runtime_service_client::is_persistent_api_auth_or_identity_error(
                &rogue_verify_err
            ),
            "UUID mismatch must classify as persistent error: {rogue_verify_err:#}"
        );
        let rogue_root = tempfile::tempdir().unwrap();
        let rogue_state = rogue_root.path().join(".fullmag");
        std::fs::create_dir_all(&rogue_state).unwrap();
        assert!(
            crate::application_attach::prepare_for_authoring_with_target(
                rogue_root.path(),
                &rogue_state,
                rogue_target,
            )
            .is_err(),
            "prepare_for_authoring_with_target MUST reject rogue UUID"
        );
        assert!(
            !rogue_saw_bearer.load(Ordering::Acquire),
            "ZERO Authorization/Bearer header may ever be sent to rogue listener"
        );
        rogue_stop.store(true, Ordering::Release);
        rogue_server.join().unwrap();

        // Legitimate Bearer-protected API matching expected_uuid.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock bearer API");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let openapi_srv = openapi_body.clone();
        let server = thread::spawn(move || {
            while !stop_srv.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let openapi_conn = openapi_srv.clone();
                        thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                            let mut reader = BufReader::new(&mut stream);
                            while let Some(req) = read_http_req_on_socket(&mut reader) {
                                let first = req.lines().next().unwrap_or_default();
                                if first.starts_with("GET /healthz ") {
                                    let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                                    let resp = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {expected_uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                        body.len()
                                    );
                                    if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                        break;
                                    }
                                    continue;
                                }
                                let lower = req.to_ascii_lowercase();
                                let authorized =
                                    lower.contains(&format!("authorization: bearer {secret}"))
                                        && lower.contains(&format!(
                                            "x-fullmag-api-instance: {expected_uuid}"
                                        ));
                                if !authorized {
                                    let resp = format!(
                                        "HTTP/1.1 401 Unauthorized\r\nx-fullmag-api-instance: {expected_uuid}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                                    );
                                    let _ = reader.get_mut().write_all(resp.as_bytes());
                                    break;
                                }
                                if first.starts_with("GET /v2/platform/openapi.json ") {
                                    let resp = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {expected_uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{openapi_conn}",
                                        openapi_conn.len()
                                    );
                                    if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                        break;
                                    }
                                } else if first.starts_with("GET /v2/sessions/s1/events/ws ")
                                    && lower.contains("upgrade: websocket")
                                {
                                    let resp = format!(
                                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ok\r\nSec-WebSocket-Protocol: fullmag.live.v1\r\nx-fullmag-api-instance: {expected_uuid}\r\n\r\n"
                                    );
                                    if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                        break;
                                    }
                                    let mut buf = [0u8; 4];
                                    if reader.read_exact(&mut buf).is_ok() && &buf == b"ping" {
                                        let _ = reader.get_mut().write_all(b"pong");
                                        let _ = reader.get_mut().flush();
                                    }
                                    break;
                                } else if first.starts_with("POST /v2/sessions/current/model/script/bind ") {
                                    let has_pin =
                                        lower.contains("x-fullmag-authoring-pin: desktop-pin-77");
                                    let has_scope =
                                        lower.contains("x-fullmag-session-scope: s1|s1@1|api:1");
                                    let no_bridge_cookie = !lower.contains("fullmag_window_static")
                                        && !lower.contains("fullmag_window_bridge_session");
                                    let (status, body) = if has_pin && has_scope && no_bridge_cookie
                                    {
                                        ("200 OK", r#"{"bound":true}"#)
                                    } else {
                                        ("400 Bad Request", r#"{"code":"missing_headers"}"#)
                                    };
                                    let resp = format!(
                                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nSet-Cookie: fullmag_window_static_1=evil; Path=/\r\nx-fullmag-api-instance: {expected_uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                        body.len()
                                    );
                                    if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                        break;
                                    }
                                } else {
                                    let body = if first.starts_with("GET /workspace/")
                                        || first.starts_with("GET / ")
                                    {
                                        "<html>standalone-control-room</html>"
                                    } else {
                                        r#"{"sessions":[]}"#
                                    };
                                    let resp = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nx-fullmag-api-instance: {expected_uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                        body.len()
                                    );
                                    if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                        break;
                                    }
                                }
                            }
                        });
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        assert!(probe_loopback_health_matches_instance(
            port,
            expected_uuid,
            Duration::from_secs(2)
        ));

        let root = tempfile::tempdir().unwrap();
        let state = root.path().join(".fullmag");
        std::fs::create_dir_all(&state).unwrap();

        // Tokenless prepare_for_authoring and verify_api_identity fail with 401 (classified persistent).
        assert!(
            crate::application_attach::prepare_for_authoring(root.path(), &state, port).is_err(),
            "tokenless prepare_for_authoring must fail against Bearer-protected API"
        );
        let unauth_err = crate::runtime_service_client::verify_api_identity(port)
            .expect_err("tokenless verify_api_identity must fail with 401");
        assert!(
            crate::runtime_service_client::is_persistent_api_auth_or_identity_error(&unauth_err),
            "401 must classify as persistent auth error: {unauth_err:#}"
        );

        // Authenticated target succeeds for BOTH sidecar prepare_for_authoring_with_target
        // AND authenticated OpenAPI identity verification (on keep-alive /healthz socket)!
        let target = crate::application_attach::ApiConnectionTarget::loopback_http(port)
            .with_expected_instance_id(Some(expected_uuid.to_string()))
            .with_bearer_token(Some(secret.to_string()));
        let (openapi_doc, doc_instance_id) =
            crate::runtime_service_client::read_api_document_for_target(&target)
                .expect("authenticated read_api_document_for_target must succeed");
        assert_eq!(doc_instance_id, expected_uuid);
        assert!(openapi_doc["paths"]["/v2/sessions/current/model/scene"].is_object());
        let verified_id =
            crate::runtime_service_client::verify_api_identity_for_authoring_target(&target)
                .expect("authenticated verify_api_identity_for_authoring_target must succeed");
        assert_eq!(verified_id, expected_uuid);
        if identity.source_snapshot_sha256 != "unknown" {
            assert_eq!(
                crate::runtime_service_client::verify_api_identity_for_target(&target)
                    .expect("authenticated verify_api_identity_for_target must succeed on stamped builds"),
                expected_uuid
            );
        } else {
            // On unstamped dev builds without FULLMAG_SOURCE_SNAPSHOT_SHA256, strict
            // verify_api_identity_for_target rejects the unknown snapshot as persistent.
            let snap_err = crate::runtime_service_client::verify_api_identity_for_target(&target)
                .expect_err("unstamped build rejects unknown snapshot");
            assert!(
                crate::runtime_service_client::is_persistent_api_auth_or_identity_error(&snap_err)
            );
        }

        let binding = crate::application_attach::prepare_for_authoring_with_target(
            root.path(),
            &state,
            target,
        )
        .expect("prepare_for_authoring_with_target with Bearer must succeed");
        assert_eq!(binding.api_instance_id(), expected_uuid);

        // Two independent bridged windows (main + script-run) work simultaneously against the API.
        let main_bridge = LocalAuthorizedWindowBridge::start(
            ApiEndpoint {
                scheme: "http".to_string(),
                host: "127.0.0.1".to_string(),
                port,
            },
            binding.api_instance_id().to_string(),
            secret.to_string(),
        )
        .expect("start standalone sidecar window bridge");
        let script_bridge = LocalAuthorizedWindowBridge::start(
            ApiEndpoint {
                scheme: "http".to_string(),
                host: "127.0.0.1".to_string(),
                port,
            },
            verified_id,
            secret.to_string(),
        )
        .expect("start script-run window bridge");
        assert!(main_bridge.verify_static_root_ready(Duration::from_secs(5)));
        assert!(script_bridge.verify_static_root_ready(Duration::from_secs(5)));

        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        for bridge in [&main_bridge, &script_bridge] {
            let ui_url = format!(
                "{}workspace/?fullmag_api_instance={expected_uuid}",
                bridge.web_url()
            );
            let bootstrap = bridge.session_bootstrap();
            bootstrap
                .validate_for_url(&ui_url)
                .expect("bridge bootstrap must validate against ui_url");

            // External client without pre-seeded cookie gets 403.
            assert_eq!(http.get(&ui_url).send().unwrap().status().as_u16(), 403);
            let static_cookie = bootstrap.to_static_cookie_header_value();
            let api_bearer = bootstrap.to_bearer_header_value();
            let ws_auth = bootstrap.to_ws_auth_subprotocol();

            // Static cookie unlocks /workspace/ ONLY; REST /v2/sessions rejects static cookie alone!
            assert_eq!(
                http.get(&ui_url)
                    .header(reqwest::header::COOKIE, &static_cookie)
                    .send()
                    .unwrap()
                    .status()
                    .as_u16(),
                200
            );
            assert_eq!(
                http.get(format!("{}/v2/sessions", bridge.base_url()))
                    .header(reqwest::header::COOKIE, &static_cookie)
                    .send()
                    .unwrap()
                    .status()
                    .as_u16(),
                403
            );
            assert_eq!(
                http.get(format!("{}/v2/sessions", bridge.base_url()))
                    .header(reqwest::header::AUTHORIZATION, &api_bearer)
                    .send()
                    .unwrap()
                    .status()
                    .as_u16(),
                200
            );

            // Desktop script_save_and_bind uses Authorization: Bearer <api_capability_token> (no cookie)!
            assert_eq!(
                http.post(format!(
                    "{}/v2/sessions/current/model/script/bind",
                    bridge.base_url()
                ))
                .header(reqwest::header::COOKIE, &static_cookie)
                .header("X-Fullmag-Authoring-Pin", "desktop-pin-77")
                .header("x-fullmag-session-scope", "s1|s1@1|api:1")
                .body(r#"{"workspace_item_id":"1"}"#)
                .send()
                .unwrap()
                .status()
                .as_u16(),
                403
            );
            let bind_ok = http
                .post(format!(
                    "{}/v2/sessions/current/model/script/bind",
                    bridge.base_url()
                ))
                .header(reqwest::header::AUTHORIZATION, &api_bearer)
                .header("X-Fullmag-Authoring-Pin", "desktop-pin-77")
                .header("x-fullmag-session-scope", "s1|s1@1|api:1")
                .body(r#"{"workspace_item_id":"1"}"#)
                .send()
                .unwrap();
            assert_eq!(bind_ok.status().as_u16(), 200);
            assert!(
                bind_ok.headers().get(reqwest::header::SET_COOKIE).is_none(),
                "bridge must strip upstream Set-Cookie targeting bridge cookie names"
            );

            // WS succeeds ONLY with capability subprotocol!
            let mut ws = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
            ws.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            ws.write_all(
                format!(
                    "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: fullmag.live.v1, {ws_auth}\r\n\r\n",
                    bridge.port(),
                    bridge.port()
                )
                .as_bytes(),
            )
            .unwrap();
            let mut ws_reader = BufReader::new(ws);
            let mut ws_head = String::new();
            loop {
                let mut line = String::new();
                assert!(ws_reader.read_line(&mut line).unwrap() > 0);
                ws_head.push_str(&line);
                if ws_head.ends_with("\r\n\r\n") {
                    break;
                }
            }
            assert!(ws_head.starts_with("HTTP/1.1 101 "), "{ws_head}");
            ws_reader.get_mut().write_all(b"ping").unwrap();
            ws_reader.get_mut().flush().unwrap();
            let mut pong = [0u8; 4];
            ws_reader.read_exact(&mut pong).unwrap();
            assert_eq!(&pong, b"pong");
        }

        drop(script_bridge);
        drop(main_bridge);
        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn https_bridge_cancels_blocked_dns_and_tcp_connect_on_drop_and_enforces_connect_timeout() {
        let _lock = TEST_TLS_ROOT_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let uuid = "cdcdcdcd-cdcd-4dcd-8dcd-cdcdcdcdcdcd";
        let secret = "p1-6-dns-tcp-cancel-secret";

        struct ResetTestDnsResolver;
        impl Drop for ResetTestDnsResolver {
            fn drop(&mut self) {
                *TEST_DNS_RESOLVER
                    .write()
                    .unwrap_or_else(|p| p.into_inner()) = None;
            }
        }
        let _dns_reset = ResetTestDnsResolver;

        let dns_entered = Arc::new(AtomicBool::new(false));
        let dns_release = Arc::new(AtomicBool::new(false));
        {
            let entered = Arc::clone(&dns_entered);
            let release = Arc::clone(&dns_release);
            *TEST_DNS_RESOLVER.write().unwrap() = Some(Arc::new(move |_host, _port| {
                entered.store(true, Ordering::Release);
                let limit = Instant::now() + Duration::from_secs(20);
                while !release.load(Ordering::Acquire) && Instant::now() < limit {
                    thread::sleep(Duration::from_millis(15));
                }
                Err(std::io::Error::new(
                    ErrorKind::TimedOut,
                    "synthetic blocked DNS released",
                ))
            }));
        }

        // 1A. Blocked DNS obeys the shared `https_connect` timeout and returns 504 promptly.
        let dns_timeout_bridge = LocalAuthorizedWindowBridge::start_with_timeouts(
            ApiEndpoint {
                scheme: "https".to_string(),
                host: "blocked-dns.example".to_string(),
                port: 443,
            },
            uuid.to_string(),
            secret.to_string(),
            WindowBridgeTimeouts {
                https_connect: Duration::from_millis(350),
                https_header: Duration::from_secs(5),
                https_idle: Duration::from_secs(5),
            },
        )
        .expect("start DNS timeout bridge");
        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let t_dns = Instant::now();
        let dns_resp = http
            .get(format!("{}/v2/sessions", dns_timeout_bridge.base_url()))
            .header(
                reqwest::header::AUTHORIZATION,
                dns_timeout_bridge
                    .session_bootstrap()
                    .to_bearer_header_value(),
            )
            .send()
            .expect("blocked DNS should return 504");
        assert_eq!(dns_resp.status().as_u16(), 504);
        assert!(
            t_dns.elapsed() < Duration::from_secs(2),
            "blocked DNS 504 took too long: {:?}",
            t_dns.elapsed()
        );
        drop(dns_timeout_bridge);

        // 1B. Bridge Drop cancels a worker blocked in DNS resolution in < 1s (with 15s connect timeout).
        dns_entered.store(false, Ordering::Release);
        let dns_drop_bridge = LocalAuthorizedWindowBridge::start_with_timeouts(
            ApiEndpoint {
                scheme: "https".to_string(),
                host: "blocked-dns.example".to_string(),
                port: 443,
            },
            uuid.to_string(),
            secret.to_string(),
            WindowBridgeTimeouts {
                https_connect: Duration::from_secs(15),
                https_header: Duration::from_secs(15),
                https_idle: Duration::from_secs(15),
            },
        )
        .expect("start DNS drop-cancel bridge");
        let dns_drop_url = format!("{}/v2/sessions", dns_drop_bridge.base_url());
        let dns_drop_bearer = dns_drop_bridge.session_bootstrap().to_bearer_header_value();
        let dns_client = thread::spawn(move || {
            let client = reqwest::blocking::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap();
            let _ = client
                .get(dns_drop_url)
                .header(reqwest::header::AUTHORIZATION, dns_drop_bearer)
                .send();
        });
        let wait_dns = Instant::now() + Duration::from_secs(3);
        while !dns_entered.load(Ordering::Acquire) && Instant::now() < wait_dns {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            dns_entered.load(Ordering::Acquire),
            "worker should have entered blocked DNS lookup before drop"
        );
        let drop_dns_start = Instant::now();
        drop(dns_drop_bridge);
        assert!(
            drop_dns_start.elapsed() < Duration::from_secs(1),
            "dropping bridge during blocked DNS must finish in < 1s, took {:?}",
            drop_dns_start.elapsed()
        );
        dns_client.join().unwrap();
        dns_release.store(true, Ordering::Release);
        *TEST_DNS_RESOLVER.write().unwrap() = None;

        // 1C & 1D (Unix): Real kernel non-blocking TCP connect stalled in EINPROGRESS/poll()
        // via a non-accepting listen(fd, 1) loopback socket with a full backlog.
        #[cfg(unix)]
        {
            use std::os::unix::io::FromRawFd;

            let srv_fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
            assert!(srv_fd >= 0);
            let _srv_guard = OwnedFdGuard(Some(srv_fd));
            let mut sin: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            sin.sin_family = libc::AF_INET as libc::sa_family_t;
            sin.sin_port = 0;
            sin.sin_addr = libc::in_addr {
                s_addr: u32::from(std::net::Ipv4Addr::LOCALHOST).to_be(),
            };
            assert_eq!(
                unsafe {
                    libc::bind(
                        srv_fd,
                        (&sin as *const libc::sockaddr_in).cast::<libc::sockaddr>(),
                        std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                    )
                },
                0
            );
            let mut bound: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            let mut bound_len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            assert_eq!(
                unsafe {
                    libc::getsockname(
                        srv_fd,
                        (&mut bound as *mut libc::sockaddr_in).cast::<libc::sockaddr>(),
                        &mut bound_len,
                    )
                },
                0
            );
            let blackhole_port = u16::from_be(bound.sin_port);
            assert_ne!(blackhole_port, 0);
            assert_eq!(unsafe { libc::listen(srv_fd, 1) }, 0);

            // Fill the listen(1) accept queue so subsequent connects stall in SYN_SENT/EINPROGRESS.
            let mut backlog_holders: Vec<TcpStream> = Vec::new();
            let mut queue_full = false;
            for _ in 0..16 {
                let probe_fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
                assert!(probe_fd >= 0);
                let mut probe_guard = OwnedFdGuard(Some(probe_fd));
                let fl = unsafe { libc::fcntl(probe_fd, libc::F_GETFL) };
                assert!(fl >= 0);
                assert_eq!(
                    unsafe { libc::fcntl(probe_fd, libc::F_SETFL, fl | libc::O_NONBLOCK) },
                    0
                );
                let mut target: libc::sockaddr_in = unsafe { std::mem::zeroed() };
                target.sin_family = libc::AF_INET as libc::sa_family_t;
                target.sin_port = blackhole_port.to_be();
                target.sin_addr = libc::in_addr {
                    s_addr: u32::from(std::net::Ipv4Addr::LOCALHOST).to_be(),
                };
                let rc = unsafe {
                    libc::connect(
                        probe_fd,
                        (&target as *const libc::sockaddr_in).cast::<libc::sockaddr>(),
                        std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                    )
                };
                if rc < 0 {
                    let mut pfd = libc::pollfd {
                        fd: probe_fd,
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    let ready = unsafe { libc::poll(&mut pfd, 1, 200) };
                    if ready == 0 {
                        // Confirmed: listen backlog is full and new connects block in EINPROGRESS!
                        queue_full = true;
                        break;
                    }
                }
                backlog_holders.push(unsafe { TcpStream::from_raw_fd(probe_guard.take()) });
            }
            assert!(
                queue_full,
                "expected listen(1) loopback socket backlog to block further TCP connects"
            );

            // 1C. Blocked TCP connect obeys `https_connect` timeout -> 504 Gateway Timeout promptly.
            TEST_TCP_CONNECT_IN_PROGRESS.store(false, Ordering::Release);
            let tcp_timeout_bridge = LocalAuthorizedWindowBridge::start_with_timeouts(
                ApiEndpoint {
                    scheme: "https".to_string(),
                    host: "127.0.0.1".to_string(),
                    port: blackhole_port,
                },
                uuid.to_string(),
                secret.to_string(),
                WindowBridgeTimeouts {
                    https_connect: Duration::from_millis(350),
                    https_header: Duration::from_secs(5),
                    https_idle: Duration::from_secs(5),
                },
            )
            .expect("start TCP connect timeout bridge");
            let t_tcp = Instant::now();
            let tcp_resp = http
                .get(format!("{}/v2/sessions", tcp_timeout_bridge.base_url()))
                .header(
                    reqwest::header::AUTHORIZATION,
                    tcp_timeout_bridge
                        .session_bootstrap()
                        .to_bearer_header_value(),
                )
                .send()
                .expect("blocked TCP connect should return 504");
            assert_eq!(tcp_resp.status().as_u16(), 504);
            assert!(
                TEST_TCP_CONNECT_IN_PROGRESS.load(Ordering::Acquire),
                "TCP connect should have entered real kernel EINPROGRESS/poll loop"
            );
            assert!(
                t_tcp.elapsed() < Duration::from_secs(2),
                "blocked TCP connect 504 took too long: {:?}",
                t_tcp.elapsed()
            );
            drop(tcp_timeout_bridge);

            // 1D. Bridge Drop cancels a worker blocked in TCP connect in < 1s (with 15s connect timeout).
            TEST_TCP_CONNECT_IN_PROGRESS.store(false, Ordering::Release);
            let tcp_drop_bridge = LocalAuthorizedWindowBridge::start_with_timeouts(
                ApiEndpoint {
                    scheme: "https".to_string(),
                    host: "127.0.0.1".to_string(),
                    port: blackhole_port,
                },
                uuid.to_string(),
                secret.to_string(),
                WindowBridgeTimeouts {
                    https_connect: Duration::from_secs(15),
                    https_header: Duration::from_secs(15),
                    https_idle: Duration::from_secs(15),
                },
            )
            .expect("start TCP drop-cancel bridge");
            let tcp_drop_url = format!("{}/v2/sessions", tcp_drop_bridge.base_url());
            let tcp_drop_bearer = tcp_drop_bridge.session_bootstrap().to_bearer_header_value();
            let tcp_client = thread::spawn(move || {
                let client = reqwest::blocking::Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(10))
                    .build()
                    .unwrap();
                let _ = client
                    .get(tcp_drop_url)
                    .header(reqwest::header::AUTHORIZATION, tcp_drop_bearer)
                    .send();
            });
            let wait_tcp = Instant::now() + Duration::from_secs(3);
            while !TEST_TCP_CONNECT_IN_PROGRESS.load(Ordering::Acquire) && Instant::now() < wait_tcp
            {
                thread::sleep(Duration::from_millis(10));
            }
            assert!(
                TEST_TCP_CONNECT_IN_PROGRESS.load(Ordering::Acquire),
                "worker should have entered blocked TCP connect before drop"
            );
            let drop_tcp_start = Instant::now();
            drop(tcp_drop_bridge);
            assert!(
                drop_tcp_start.elapsed() < Duration::from_secs(1),
                "dropping bridge during blocked TCP connect must finish in < 1s, took {:?}",
                drop_tcp_start.elapsed()
            );
            tcp_client.join().unwrap();
            drop(backlog_holders);
        }
    }

    #[test]
    fn https_bridge_allows_steady_upload_exceeding_header_timeout_while_enforcing_post_upload_header_timeout() {
        let _lock = TEST_TLS_ROOT_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let uuid = "dededede-dede-4ede-8ede-dededededede";
        let secret = "p1-6-steady-upload-secret";

        let tls_material = generate_test_tls_material();
        let _cert_reset = ResetTestCert;
        *TEST_HTTPS_ROOT_CERT_PEM.write().unwrap() = Some(tls_material.ca_cert_pem);

        let tls_listener = TcpListener::bind("127.0.0.1:0").expect("bind steady upload TLS server");
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let rcvbuf: libc::c_int = 4096;
            unsafe {
                let _ = libc::setsockopt(
                    tls_listener.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_RCVBUF,
                    (&rcvbuf as *const libc::c_int).cast::<libc::c_void>(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
            }
        }
        let tls_port = tls_listener.local_addr().unwrap().port();
        tls_listener.set_nonblocking(true).unwrap();

        let srv_stop = Arc::new(AtomicBool::new(false));
        let srv_stop_bg = Arc::clone(&srv_stop);
        let server_tls_config = Arc::clone(&tls_material.server_tls_config);
        let measured_upload_ms = Arc::new(AtomicUsize::new(0));
        let measured_upload_ms_srv = Arc::clone(&measured_upload_ms);

        let server = thread::spawn(move || {
            while !srv_stop_bg.load(Ordering::Acquire) {
                match tls_listener.accept() {
                    Ok((mut stream, _)) => {
                        let cfg = Arc::clone(&server_tls_config);
                        let stop_conn = Arc::clone(&srv_stop_bg);
                        let upload_ms = Arc::clone(&measured_upload_ms_srv);
                        thread::spawn(move || {
                            #[cfg(unix)]
                            {
                                use std::os::unix::io::AsRawFd;
                                let rcvbuf: libc::c_int = 4096;
                                unsafe {
                                    let _ = libc::setsockopt(
                                        stream.as_raw_fd(),
                                        libc::SOL_SOCKET,
                                        libc::SO_RCVBUF,
                                        (&rcvbuf as *const libc::c_int).cast::<libc::c_void>(),
                                        std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                                    );
                                }
                            }
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                            let Ok(mut conn) = rustls::ServerConnection::new(cfg) else {
                                return;
                            };
                            let mut tls = rustls::Stream::new(&mut conn, &mut stream);
                            let mut raw = Vec::new();
                            let mut buf = [0u8; 16 * 1024];
                            let header_end = loop {
                                match tls.read(&mut buf) {
                                    Ok(0) | Err(_) => return,
                                    Ok(n) => {
                                        raw.extend_from_slice(&buf[..n]);
                                        if let Some(pos) =
                                            raw.windows(4).position(|w| w == b"\r\n\r\n")
                                        {
                                            break pos + 4;
                                        }
                                    }
                                }
                            };
                            let req_head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                            let first = req_head.lines().next().unwrap_or_default();
                            let content_len = req_head
                                .lines()
                                .skip(1)
                                .find_map(|line| {
                                    let (k, v) = line.split_once(':')?;
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        v.trim().parse::<usize>().ok()
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or(0);

                            let upload_start = Instant::now();
                            let mut hasher = Sha256::new();
                            let initial_body = &raw[header_end..];
                            let mut received = initial_body.len().min(content_len);
                            hasher.update(&initial_body[..received]);

                            // Pace reading the first ~85% of a large upload so TCP flow control
                            // forces the bridge's Phase 2 upload to span > https_header (250ms)
                            // while making steady progress well within https_idle (800ms), then
                            // drain the tail immediately so Phase 3 header wait receives 200 OK.
                            let pace_threshold = (content_len * 85) / 100;
                            let mut paced_since_sleep = 0usize;
                            while received < content_len {
                                let want = (content_len - received).min(buf.len());
                                match tls.read(&mut buf[..want]) {
                                    Ok(0) | Err(_) => return,
                                    Ok(n) => {
                                        hasher.update(&buf[..n]);
                                        received += n;
                                        if first.starts_with("POST /v2/steady-upload ")
                                            && received < pace_threshold
                                        {
                                            paced_since_sleep += n;
                                            if paced_since_sleep >= 64 * 1024 {
                                                paced_since_sleep = 0;
                                                thread::sleep(Duration::from_millis(15));
                                            }
                                        }
                                    }
                                }
                            }
                            let elapsed_ms = upload_start.elapsed().as_millis() as usize;

                            if first.starts_with("POST /v2/steady-upload ") {
                                upload_ms.store(elapsed_ms, Ordering::Release);
                                let digest_hex: String = hasher
                                    .finalize()
                                    .iter()
                                    .map(|b| format!("{b:02x}"))
                                    .collect();
                                let body = serde_json::json!({
                                    "bytes": received,
                                    "sha256": digest_hex,
                                })
                                .to_string();
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                                let _ = tls.write_all(resp.as_bytes());
                                let _ = tls.flush();
                            } else if first.starts_with("POST /v2/upload-then-stall-headers ") {
                                // Upload succeeded; now stall before response headers -> Phase 3 must 504!
                                let wait_until = Instant::now() + Duration::from_secs(4);
                                while !stop_conn.load(Ordering::Acquire)
                                    && Instant::now() < wait_until
                                {
                                    thread::sleep(Duration::from_millis(20));
                                }
                            }
                        });
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let bridge = LocalAuthorizedWindowBridge::start_with_timeouts(
            ApiEndpoint {
                scheme: "https".to_string(),
                host: "127.0.0.1".to_string(),
                port: tls_port,
            },
            uuid.to_string(),
            secret.to_string(),
            WindowBridgeTimeouts {
                https_connect: Duration::from_secs(2),
                https_header: Duration::from_millis(450),
                https_idle: Duration::from_millis(1500),
            },
        )
        .expect("start steady upload bridge");
        let api_bearer = bridge.session_bootstrap().to_bearer_header_value();

        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap();

        // 1. Steady 4 MiB upload whose write phase exceeds `https_header` (450ms) MUST succeed!
        let payload_len = 4 * 1024 * 1024;
        let payload: Vec<u8> = (0..payload_len).map(|i| ((i * 31) & 0xff) as u8).collect();
        let expected_sha: String = Sha256::digest(&payload)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();

        let upload_resp = http
            .post(format!("{}/v2/steady-upload", bridge.base_url()))
            .header(reqwest::header::AUTHORIZATION, &api_bearer)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(payload)
            .send()
            .expect("steady upload exceeding https_header timeout must succeed");
        assert_eq!(upload_resp.status().as_u16(), 200);
        let doc: serde_json::Value = upload_resp.json().expect("JSON upload receipt");
        assert_eq!(doc["bytes"].as_u64(), Some(payload_len as u64));
        assert_eq!(doc["sha256"].as_str(), Some(expected_sha.as_str()));
        let actual_upload_ms = measured_upload_ms.load(Ordering::Acquire);
        assert!(
            actual_upload_ms > 500,
            "expected steady upload write phase to exceed 450ms https_header timeout (got {actual_upload_ms}ms)"
        );

        // 2. Post-upload stall before response headers MUST still trigger Phase 3 `504 Gateway Timeout`!
        let t_stall = Instant::now();
        let stall_resp = http
            .post(format!(
                "{}/v2/upload-then-stall-headers",
                bridge.base_url()
            ))
            .header(reqwest::header::AUTHORIZATION, &api_bearer)
            .body(vec![0x5Au8; 16 * 1024])
            .send()
            .expect("post-upload stalled headers should return 504");
        assert_eq!(stall_resp.status().as_u16(), 504);
        assert!(
            t_stall.elapsed() < Duration::from_secs(2),
            "post-upload 504 took too long: {:?}",
            t_stall.elapsed()
        );

        drop(bridge);
        srv_stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn loopback_ws_upgrade_preserves_fragmented_101_headers_across_slice_timeout() {
        let uuid = "efefefef-efef-4fef-8fef-efefefefefef";
        let secret = "p2-2-fragmented-ws-secret";

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fragmented WS upstream");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let server = thread::spawn(move || {
            while !stop_srv.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
                            let _ = stream.set_nodelay(true);
                            let mut reader = BufReader::new(&mut stream);
                            while let Some(req) = read_http_req_on_socket(&mut reader) {
                                let first = req.lines().next().unwrap_or_default();
                                if first.starts_with("GET /healthz ") {
                                    let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                                    let resp = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                        body.len()
                                    );
                                    if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                        break;
                                    }
                                    continue;
                                }
                                if first.starts_with("GET /v2/sessions/s1/events/ws ")
                                    && req.to_ascii_lowercase().contains("upgrade: websocket")
                                {
                                    // Split BOTH the status line AND a header line across >150ms delays
                                    // (strictly exceeding the 100ms BRIDGE_STOP_POLL_SLICE read timeout).
                                    let tail = format!(
                                        "socket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: frag-ok\r\nSec-WebSocket-Protocol: fullmag.live.v1\r\nx-fullmag-api-instance: {uuid}\r\n\r\n"
                                    );
                                    let segments: &[&[u8]] = &[
                                        b"HTTP/1.1 101 Switching ",
                                        b"Protocols\r\nUpgrade: web",
                                        tail.as_bytes(),
                                    ];
                                    for (idx, seg) in segments.iter().enumerate() {
                                        if reader.get_mut().write_all(seg).is_err()
                                            || reader.get_mut().flush().is_err()
                                        {
                                            return;
                                        }
                                        if idx + 1 < segments.len() {
                                            thread::sleep(Duration::from_millis(160));
                                        }
                                    }
                                    let mut ping = [0u8; 4];
                                    if reader.read_exact(&mut ping).is_ok() && &ping == b"ping" {
                                        let _ = reader.get_mut().write_all(b"pong");
                                        let _ = reader.get_mut().flush();
                                    }
                                    break;
                                }
                            }
                        });
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let bridge = LocalAuthorizedWindowBridge::start(
            ApiEndpoint {
                scheme: "http".to_string(),
                host: "127.0.0.1".to_string(),
                port,
            },
            uuid.to_string(),
            secret.to_string(),
        )
        .expect("start fragmented WS bridge");
        let ws_auth = bridge.session_bootstrap().to_ws_auth_subprotocol();

        let mut ws = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        ws.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        ws.write_all(
            format!(
                "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: fullmag.live.v1, {ws_auth}\r\n\r\n",
                bridge.port(),
                bridge.port()
            )
            .as_bytes(),
        )
        .unwrap();
        let mut ws_reader = BufReader::new(ws);
        let mut ws_head = String::new();
        loop {
            let mut line = String::new();
            assert!(ws_reader.read_line(&mut line).unwrap() > 0);
            ws_head.push_str(&line);
            if ws_head.ends_with("\r\n\r\n") {
                break;
            }
        }
        assert!(
            ws_head.starts_with("HTTP/1.1 101 Switching Protocols\r\n"),
            "fragmented 101 status line must be preserved intact: {ws_head}"
        );
        assert!(ws_head.contains("Upgrade: websocket\r\n"), "{ws_head}");
        assert!(ws_head.contains("Sec-WebSocket-Accept: frag-ok\r\n"), "{ws_head}");

        ws_reader.get_mut().write_all(b"ping").unwrap();
        ws_reader.get_mut().flush().unwrap();
        let mut pong = [0u8; 4];
        ws_reader.read_exact(&mut pong).unwrap();
        assert_eq!(&pong, b"pong");

        // Also confirm oversized partial lines without `\n` across timeouts fail closed.
        struct OversizedDribbleReader {
            emitted: usize,
            yield_timeout_next: bool,
        }
        impl Read for OversizedDribbleReader {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                if self.yield_timeout_next {
                    self.yield_timeout_next = false;
                    return Err(std::io::Error::new(ErrorKind::TimedOut, "slice timeout"));
                }
                self.yield_timeout_next = true;
                let n = out.len().min(4096);
                out[..n].fill(b'A');
                self.emitted += n;
                Ok(n)
            }
        }
        let mut dribble = BufReader::new(OversizedDribbleReader {
            emitted: 0,
            yield_timeout_next: false,
        });
        let never_stop = AtomicBool::new(false);
        assert!(matches!(
            read_ws_upgrade_response_headers_cancellable(
                &mut dribble,
                Instant::now() + Duration::from_secs(5),
                &never_stop,
            ),
            Err(WsUpgradeHeaderReadError::HeadersTooLarge)
        ));

        drop(bridge);
        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn bridge_drop_interrupts_ws_relay_with_full_outgoing_send_buffer_promptly() {
        let _lock = TEST_TLS_ROOT_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let uuid = "f0f0f0f0-f0f0-40f0-80f0-f0f0f0f0f0f0";
        let secret = "p2-1-ws-full-buffer-drop-secret";

        TEST_WS_RELAY_WRITE_BLOCKED.store(false, Ordering::Release);

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind flood WS upstream");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let server = thread::spawn(move || {
            while !stop_srv.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let stop_conn = Arc::clone(&stop_srv);
                        thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                            let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
                            let mut reader = BufReader::new(&mut stream);
                            while let Some(req) = read_http_req_on_socket(&mut reader) {
                                let first = req.lines().next().unwrap_or_default();
                                if first.starts_with("GET /healthz ") {
                                    let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                                    let resp = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                        body.len()
                                    );
                                    if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                        break;
                                    }
                                    continue;
                                }
                                if first.starts_with("GET /v2/sessions/s1/events/ws ")
                                    && req.to_ascii_lowercase().contains("upgrade: websocket")
                                {
                                    let resp = format!(
                                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: flood-ok\r\nSec-WebSocket-Protocol: fullmag.live.v1\r\nx-fullmag-api-instance: {uuid}\r\n\r\n"
                                    );
                                    if reader.get_mut().write_all(resp.as_bytes()).is_err()
                                        || reader.get_mut().flush().is_err()
                                    {
                                        return;
                                    }
                                    // Continuously flood downstream bytes to completely saturate
                                    // the bridge's outgoing client TCP send buffer while the client
                                    // deliberately never reads post-upgrade data.
                                    let flood = vec![0x5Au8; 64 * 1024];
                                    while !stop_conn.load(Ordering::Acquire) {
                                        match reader.get_mut().write(&flood) {
                                            Ok(0) => break,
                                            Ok(_) => {}
                                            Err(err)
                                                if matches!(
                                                    err.kind(),
                                                    ErrorKind::WouldBlock
                                                        | ErrorKind::TimedOut
                                                        | ErrorKind::Interrupted
                                                ) =>
                                            {
                                                continue;
                                            }
                                            Err(_) => break,
                                        }
                                    }
                                    break;
                                }
                            }
                        });
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let bridge = LocalAuthorizedWindowBridge::start(
            ApiEndpoint {
                scheme: "http".to_string(),
                host: "127.0.0.1".to_string(),
                port,
            },
            uuid.to_string(),
            secret.to_string(),
        )
        .expect("start flood WS bridge");
        let ws_auth = bridge.session_bootstrap().to_ws_auth_subprotocol();

        // Connect WS client with a small receive buffer and STOP reading right after
        // the 101 headers so the bridge's relay write path hits a full send buffer.
        let mut ws = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let rcvbuf: libc::c_int = 4096;
            // SAFETY: Valid socket FD and `libc::c_int` buffer size option.
            unsafe {
                let _ = libc::setsockopt(
                    ws.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_RCVBUF,
                    (&rcvbuf as *const libc::c_int).cast::<libc::c_void>(),
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
            }
        }
        ws.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        ws.write_all(
            format!(
                "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: fullmag.live.v1, {ws_auth}\r\n\r\n",
                bridge.port(),
                bridge.port()
            )
            .as_bytes(),
        )
        .unwrap();
        let mut ws_reader = BufReader::new(ws);
        let mut ws_head = String::new();
        loop {
            let mut line = String::new();
            assert!(ws_reader.read_line(&mut line).unwrap() > 0);
            ws_head.push_str(&line);
            if ws_head.ends_with("\r\n\r\n") {
                break;
            }
        }
        assert!(ws_head.starts_with("HTTP/1.1 101 "), "{ws_head}");

        // Wait until the bridge's relay writer genuinely blocks on the full send buffer.
        let wait_blocked = Instant::now() + Duration::from_secs(5);
        while !TEST_WS_RELAY_WRITE_BLOCKED.load(Ordering::Acquire) && Instant::now() < wait_blocked
        {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            TEST_WS_RELAY_WRITE_BLOCKED.load(Ordering::Acquire),
            "WS relay should have encountered full outgoing send buffer backpressure before Drop"
        );

        // Drop MUST interrupt the blocked relay write and join all workers far below
        // the 10s WS_RELAY_WRITE_STALL_TIMEOUT!
        let drop_start = Instant::now();
        drop(bridge);
        assert!(
            drop_start.elapsed() < Duration::from_secs(1),
            "bridge Drop blocked on full WS relay send buffer: took {:?}",
            drop_start.elapsed()
        );

        drop(ws_reader);
        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn https_bridge_bounds_concurrent_dns_resolver_helpers_under_cancelled_lookups() {
        let _lock = TEST_TLS_ROOT_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let uuid = "f1f1f1f1-f1f1-41f1-81f1-f1f1f1f1f1f1";
        let secret = "p2-1-dns-limiter-secret";

        struct ResetDnsTestHooks;
        impl Drop for ResetDnsTestHooks {
            fn drop(&mut self) {
                TEST_DNS_RESOLVER_LIMIT.store(0, Ordering::Release);
                *TEST_DNS_RESOLVER
                    .write()
                    .unwrap_or_else(|p| p.into_inner()) = None;
            }
        }
        let _hooks_reset = ResetDnsTestHooks;

        // Wait briefly in case any prior test's detached DNS thread is still releasing its permit.
        let wait_idle = Instant::now() + Duration::from_secs(2);
        while DNS_RESOLVER_LIMITER.in_flight() > 0 && Instant::now() < wait_idle {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(DNS_RESOLVER_LIMITER.in_flight(), 0);

        TEST_DNS_RESOLVER_LIMIT.store(2, Ordering::Release);
        let started_count = Arc::new(AtomicUsize::new(0));
        let release_dns = Arc::new(AtomicBool::new(false));
        {
            let started = Arc::clone(&started_count);
            let release = Arc::clone(&release_dns);
            *TEST_DNS_RESOLVER.write().unwrap() = Some(Arc::new(move |_host, _port| {
                started.fetch_add(1, Ordering::AcqRel);
                let limit = Instant::now() + Duration::from_secs(15);
                while !release.load(Ordering::Acquire) && Instant::now() < limit {
                    thread::sleep(Duration::from_millis(15));
                }
                Err(std::io::Error::new(
                    ErrorKind::TimedOut,
                    "blocked DNS helper released",
                ))
            }));
        }

        let bridge = LocalAuthorizedWindowBridge::start_with_timeouts(
            ApiEndpoint {
                scheme: "https".to_string(),
                host: "saturated-dns.example".to_string(),
                port: 443,
            },
            uuid.to_string(),
            secret.to_string(),
            WindowBridgeTimeouts {
                https_connect: Duration::from_millis(200),
                https_header: Duration::from_secs(5),
                https_idle: Duration::from_secs(5),
            },
        )
        .expect("start DNS limiter bridge");
        let api_bearer = bridge.session_bootstrap().to_bearer_header_value();
        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        // First two timed-out requests occupy both DNS resolver permits (cap = 2).
        for _ in 0..2 {
            let resp = http
                .get(format!("{}/v2/sessions", bridge.base_url()))
                .header(reqwest::header::AUTHORIZATION, &api_bearer)
                .send()
                .expect("timed-out DNS lookup should return 504");
            assert_eq!(resp.status().as_u16(), 504);
        }
        assert_eq!(started_count.load(Ordering::Acquire), 2);
        assert_eq!(DNS_RESOLVER_LIMITER.in_flight(), 2);

        // Subsequent requests MUST fail closed immediately with 503 WITHOUT spawning
        // additional detached resolver threads!
        for _ in 0..3 {
            let t0 = Instant::now();
            let resp = http
                .get(format!("{}/v2/sessions", bridge.base_url()))
                .header(reqwest::header::AUTHORIZATION, &api_bearer)
                .send()
                .expect("saturated DNS limiter should fail closed with 503");
            assert_eq!(resp.status().as_u16(), 503);
            assert!(
                t0.elapsed() < Duration::from_millis(150),
                "saturated DNS rejection should fail immediately, took {:?}",
                t0.elapsed()
            );
        }
        assert_eq!(
            started_count.load(Ordering::Acquire),
            2,
            "DNS limiter must never spawn more helper threads than its cap"
        );
        assert_eq!(DNS_RESOLVER_LIMITER.in_flight(), 2);

        let drop_start = Instant::now();
        drop(bridge);
        assert!(
            drop_start.elapsed() < Duration::from_secs(1),
            "bridge Drop with saturated DNS limiter must complete in < 1s, took {:?}",
            drop_start.elapsed()
        );

        // Releasing the blocked test lookups cleanly restores all permits to 0.
        release_dns.store(true, Ordering::Release);
        let wait_released = Instant::now() + Duration::from_secs(3);
        while DNS_RESOLVER_LIMITER.in_flight() > 0 && Instant::now() < wait_released {
            thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(
            DNS_RESOLVER_LIMITER.in_flight(),
            0,
            "all DNS resolver permits must be returned once helper threads exit"
        );
    }

    #[test]
    fn bridge_drop_aborts_stalled_loopback_healthz_verification_promptly() {
        let uuid = "12121212-3434-4567-89ab-1234567890ef";
        let secret = "loopback-healthz-drop-secret-123456";

        // Subcase 1: Loopback HTTP proxy stalled waiting for upstream /healthz response.
        {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind stalled http /healthz");
            let upstream_port = listener.local_addr().unwrap().port();
            let healthz_entered = Arc::new(AtomicBool::new(false));
            let leaked_bearer = Arc::new(AtomicBool::new(false));
            let srv_stop = Arc::new(AtomicBool::new(false));

            let healthz_entered_srv = Arc::clone(&healthz_entered);
            let leaked_bearer_srv = Arc::clone(&leaked_bearer);
            let srv_stop_thread = Arc::clone(&srv_stop);
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("accept loopback http probe");
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                assert!(
                    req.starts_with("GET /healthz HTTP/1.1"),
                    "expected /healthz probe before HTTP proxy request, got: {req}"
                );
                if req.to_ascii_lowercase().contains("authorization:")
                    || req.contains(secret)
                {
                    leaked_bearer_srv.store(true, Ordering::Release);
                }
                healthz_entered_srv.store(true, Ordering::Release);
                // Hold the TCP connection silently without answering /healthz for 10s.
                let hold_until = Instant::now() + Duration::from_secs(10);
                while !srv_stop_thread.load(Ordering::Acquire) && Instant::now() < hold_until {
                    thread::sleep(Duration::from_millis(20));
                }
            });

            let bridge = LocalAuthorizedWindowBridge::start(
                ApiEndpoint {
                    scheme: "http".to_string(),
                    host: "127.0.0.1".to_string(),
                    port: upstream_port,
                },
                uuid.to_string(),
                secret.to_string(),
            )
            .expect("start loopback HTTP bridge");
            let bridge_url = format!("{}/v2/sessions", bridge.base_url());
            let api_bearer = bridge.session_bootstrap().to_bearer_header_value();

            let client_handle = thread::spawn(move || {
                let http = reqwest::blocking::Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(6))
                    .build()
                    .unwrap();
                let _ = http
                    .get(bridge_url)
                    .header(reqwest::header::AUTHORIZATION, api_bearer)
                    .send();
            });

            let wait_until = Instant::now() + Duration::from_secs(2);
            while !healthz_entered.load(Ordering::Acquire) && Instant::now() < wait_until {
                thread::sleep(Duration::from_millis(10));
            }
            assert!(
                healthz_entered.load(Ordering::Acquire),
                "loopback HTTP bridge worker should be blocked inside /healthz verification"
            );
            assert!(
                !leaked_bearer.load(Ordering::Acquire),
                "must never transmit Bearer before /healthz succeeds"
            );

            let drop_start = Instant::now();
            drop(bridge);
            let drop_elapsed = drop_start.elapsed();
            assert!(
                drop_elapsed < Duration::from_secs(1),
                "bridge Drop blocked on stalled loopback HTTP /healthz verification: {drop_elapsed:?}"
            );

            let _ = client_handle.join();
            srv_stop.store(true, Ordering::Release);
            server.join().unwrap();
        }

        // Subcase 2: Loopback WebSocket upgrade stalled waiting for upstream /healthz response.
        {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind stalled ws /healthz");
            let upstream_port = listener.local_addr().unwrap().port();
            let healthz_entered = Arc::new(AtomicBool::new(false));
            let leaked_secret = Arc::new(AtomicBool::new(false));
            let srv_stop = Arc::new(AtomicBool::new(false));

            let healthz_entered_srv = Arc::clone(&healthz_entered);
            let leaked_secret_srv = Arc::clone(&leaked_secret);
            let srv_stop_thread = Arc::clone(&srv_stop);
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("accept loopback ws probe");
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                assert!(
                    req.starts_with("GET /healthz HTTP/1.1"),
                    "expected /healthz probe before WS upgrade, got: {req}"
                );
                if req.to_ascii_lowercase().contains("authorization:")
                    || req.to_ascii_lowercase().contains("upgrade: websocket")
                    || req.contains(secret)
                {
                    leaked_secret_srv.store(true, Ordering::Release);
                }
                healthz_entered_srv.store(true, Ordering::Release);
                // Hold the TCP connection silently without answering /healthz for 10s.
                let hold_until = Instant::now() + Duration::from_secs(10);
                while !srv_stop_thread.load(Ordering::Acquire) && Instant::now() < hold_until {
                    thread::sleep(Duration::from_millis(20));
                }
            });

            let bridge = LocalAuthorizedWindowBridge::start(
                ApiEndpoint {
                    scheme: "http".to_string(),
                    host: "127.0.0.1".to_string(),
                    port: upstream_port,
                },
                uuid.to_string(),
                secret.to_string(),
            )
            .expect("start loopback WS bridge");
            let bridge_port = bridge.port();
            let ws_subprotocol = bridge.session_bootstrap().to_ws_auth_subprotocol();

            let client_handle = thread::spawn(move || {
                let Ok(mut client) = TcpStream::connect(("127.0.0.1", bridge_port)) else {
                    return;
                };
                let _ = client.set_read_timeout(Some(Duration::from_secs(6)));
                let upgrade = format!(
                    "GET /v2/sessions/live/events HTTP/1.1\r\n\
                     Host: 127.0.0.1:{bridge_port}\r\n\
                     Origin: http://127.0.0.1:{bridge_port}\r\n\
                     Upgrade: websocket\r\n\
                     Connection: Upgrade\r\n\
                     Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                     Sec-WebSocket-Version: 13\r\n\
                     Sec-WebSocket-Protocol: {ws_subprotocol}\r\n\r\n"
                );
                let _ = client.write_all(upgrade.as_bytes());
                let _ = client.flush();
                let mut resp = [0u8; 256];
                let _ = client.read(&mut resp);
            });

            let wait_until = Instant::now() + Duration::from_secs(2);
            while !healthz_entered.load(Ordering::Acquire) && Instant::now() < wait_until {
                thread::sleep(Duration::from_millis(10));
            }
            assert!(
                healthz_entered.load(Ordering::Acquire),
                "loopback WS bridge worker should be blocked inside /healthz verification"
            );
            assert!(
                !leaked_secret.load(Ordering::Acquire),
                "must never transmit Bearer or WS upgrade before /healthz succeeds"
            );

            let drop_start = Instant::now();
            drop(bridge);
            let drop_elapsed = drop_start.elapsed();
            assert!(
                drop_elapsed < Duration::from_secs(1),
                "bridge Drop blocked on stalled loopback WS /healthz verification: {drop_elapsed:?}"
            );

            let _ = client_handle.join();
            srv_stop.store(true, Ordering::Release);
            server.join().unwrap();
        }
    }
}
