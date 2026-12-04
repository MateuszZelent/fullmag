//! Local, window-scoped HTTP & WebSocket bridge bound strictly to `127.0.0.1:0`
//! for packaged/static Control Room launches against a Bearer-protected Fullmag API.
//!
//! Security guarantees:
//! - Never puts the Bearer token in any URL, query string, or browser JS.
//! - NEVER mints or refreshes `Set-Cookie` on any HTTP route (zero HTTP session
//!   establishment). Only the Rust launcher / Tauri host receives the session
//!   cookie via `LocalAuthorizedWindowBridge::session_cookie()` and seeds it into
//!   the native WebView BEFORE first navigation.
//! - Enforces strict `Host`, `Origin` (when present), `Sec-Fetch-Site` (when
//!   present), and constant-time SHA-256 cookie validation on EVERY request
//!   (HTML, static assets, REST `/v2/...`, and WebSocket upgrades).
//! - Streams upstream HTTP responses in 64 KiB chunks with no 64 MiB buffering
//!   cap (supporting multi-hundred-MiB / 2 GiB archive downloads) while enforcing
//!   a 128 MiB input body limit with explicit `413 Payload Too Large`.
//! - Strips all bridge session cookies before forwarding upstream, and strips
//!   `x-fullmag-authoring-pin` / `x-fullmag-operator-token` on non-loopback upstreams.
//! - On loopback `http://` upstreams, confirms unauthenticated `GET /healthz`
//!   matches `expected_instance_id` on every newly opened upstream TCP socket
//!   BEFORE transmitting `Authorization: Bearer` (HTTP and WebSocket upgrades).
//! - On `https://` upstreams, verifies TLS certificates via `rustls` + `webpki-roots`
//!   for both HTTP streaming and full-duplex WebSocket upgrades.

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::verified_loopback_http::{
    build_verified_https_client_for_host, connect_and_verify_loopback_socket, connect_loopback_tcp,
    format_http_host_header, is_loopback_host, normalize_api_auth_host, optional_single_header,
    parse_header_lines, validate_non_followed_redirect_status, ApiEndpoint,
    VerifiedLoopbackHttpClient,
};

pub const WINDOW_BRIDGE_BOOTSTRAP_SCHEMA: &str = "fullmag.window-bridge-bootstrap.v1";
pub const WINDOW_BRIDGE_BOOTSTRAP_STDIN_ENV: &str = "FULLMAG_WINDOW_BRIDGE_BOOTSTRAP_STDIN";

const WINDOW_BRIDGE_COOKIE_PREFIX: &str = "fullmag_window_bridge_session_";
const LEGACY_WINDOW_BRIDGE_COOKIE_NAME: &str = "fullmag_window_bridge_session";
const MAX_BRIDGE_BOOTSTRAP_STDIN_BYTES: usize = 8 * 1024;
const MAX_BRIDGE_REQUEST_HEADER_BYTES: usize = 64 * 1024;
pub const MAX_BRIDGE_REQUEST_BODY_BYTES: usize = 128 * 1024 * 1024;
const STREAM_COPY_CHUNK_BYTES: usize = 64 * 1024;
const BRIDGE_UPSTREAM_TIMEOUT: Duration = Duration::from_secs(60);
const BRIDGE_HTTPS_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_TLS_RELAY_BUFFER_BYTES: usize = 64 * 1024;

/// Private launcher-to-WebView session credential for `LocalAuthorizedWindowBridge`.
/// Passed exclusively in-process (standalone Tauri `ApiSidecar`) or over a private
/// `Stdio::piped()` stdin pipe (`fullmag ui` -> `fullmag-ui`); never in URL/argv/env/disk.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WindowBridgeSessionBootstrap {
    pub schema: String,
    pub cookie_name: String,
    pub cookie_value: String,
    pub origin: String,
}

impl WindowBridgeSessionBootstrap {
    /// Validate schema, port-scoped cookie name, opaque cookie secret, and
    /// loopback `http://127.0.0.1:<port>` origin. Returns the validated bridge port.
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
        let expected_cookie_name = format!("{WINDOW_BRIDGE_COOKIE_PREFIX}{port}");
        if self.cookie_name != expected_cookie_name {
            bail!("window bridge bootstrap cookie name does not match bridge port");
        }
        let value = self.cookie_value.as_str();
        if value.len() < 32
            || value.len() > 256
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            bail!("window bridge bootstrap cookie value is invalid");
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

    /// Format `Cookie` request header pair (`<name>=<value>`).
    pub fn to_cookie_header_value(&self) -> String {
        format!("{}={}", self.cookie_name, self.cookie_value)
    }

    /// Format a `Set-Cookie`-syntax string suitable for `tauri::webview::Cookie::parse`.
    pub fn to_set_cookie_string(&self) -> Result<String> {
        let _ = self.validate_fields()?;
        Ok(format!(
            "{}={}; Domain=127.0.0.1; Path=/; HttpOnly; SameSite=Strict",
            self.cookie_name, self.cookie_value
        ))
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

struct WindowBridgeState {
    bridge_port: u16,
    upstream: ApiEndpoint,
    expected_instance_id: String,
    bearer_token: String,
    cookie_name: String,
    cookie_secret_sha256: [u8; 32],
    loopback_client: VerifiedLoopbackHttpClient,
}

pub struct LocalAuthorizedWindowBridge {
    port: u16,
    cookie_name: String,
    cookie_secret: String,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl LocalAuthorizedWindowBridge {
    pub fn start(
        upstream: ApiEndpoint,
        expected_instance_id: String,
        bearer_token: String,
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

        let cookie_name = format!("{WINDOW_BRIDGE_COOKIE_PREFIX}{port}");
        let cookie_secret = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let cookie_secret_sha256: [u8; 32] = Sha256::digest(cookie_secret.as_bytes()).into();
        let state = Arc::new(WindowBridgeState {
            bridge_port: port,
            upstream: ApiEndpoint {
                scheme,
                host: normalize_api_auth_host(&upstream.host),
                port: upstream.port,
            },
            expected_instance_id,
            bearer_token,
            cookie_name: cookie_name.clone(),
            cookie_secret_sha256,
            loopback_client: VerifiedLoopbackHttpClient::new(),
        });

        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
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
                            let _ = thread::Builder::new()
                                .name("fullmag-window-bridge-conn".to_string())
                                .spawn(move || {
                                    handle_bridge_connection(stream, &conn_state);
                                });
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
            cookie_name,
            cookie_secret,
            stop,
            accept_thread: Some(accept_thread),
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

    /// Return the private pre-seeded session cookie credential strictly to the
    /// owning Rust launcher / Tauri host process.
    pub fn session_cookie(&self) -> WindowBridgeSessionBootstrap {
        WindowBridgeSessionBootstrap {
            schema: WINDOW_BRIDGE_BOOTSTRAP_SCHEMA.to_string(),
            cookie_name: self.cookie_name.clone(),
            cookie_value: self.cookie_secret.clone(),
            origin: self.base_url(),
        }
    }

    /// Poll static Control Room readiness THROUGH the authorized window bridge
    /// (`GET http://127.0.0.1:<bridge_port>/`) authenticated with this bridge's
    /// own private session cookie, with no proxy and no redirects, until `timeout`
    /// expires so transient startup races recover cleanly while external
    /// unauthenticated `GET /` ALWAYS receives `403 Forbidden`.
    pub fn verify_static_root_ready(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let url = self.web_url();
        let cookie_header = self.session_cookie().to_cookie_header_value();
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
        let _ = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], self.port)),
            Duration::from_millis(50),
        );
        if let Some(handle) = self.accept_thread.take() {
            if handle.thread().id() != thread::current().id() {
                let _ = handle.join();
            }
        }
    }
}

fn constant_time_eq_32(left: &[u8; 32], right: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= left[i] ^ right[i];
    }
    diff == 0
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
    key == LEGACY_WINDOW_BRIDGE_COOKIE_NAME || key.starts_with(WINDOW_BRIDGE_COOKIE_PREFIX)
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

struct ParsedClientRequestHead {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

enum ClientBodyError {
    PayloadTooLarge,
    MalformedOrClosed,
}

fn read_client_request_head(reader: &mut BufReader<TcpStream>) -> Result<ParsedClientRequestHead> {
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

fn read_client_request_body(
    reader: &mut BufReader<TcpStream>,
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
        _ => "OK",
    }
}

fn status_forbids_content_length_and_body(status: u16) -> bool {
    (100..200).contains(&status) || status == 204 || status == 304
}

fn handle_bridge_connection(stream: TcpStream, state: &WindowBridgeState) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_nodelay(true);

    let mut client_reader = BufReader::new(stream);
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
            client_reader.get_mut(),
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
                client_reader.get_mut(),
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
                client_reader.get_mut(),
                "403 Forbidden",
                "window_bridge_cross_site_forbidden",
                "Cross-site or malformed Sec-Fetch-Site request rejected by local authorized window bridge",
            );
            return;
        }
    }

    // 4. Mandatory pre-seeded per-window HttpOnly; SameSite=Strict cookie check on
    //    EVERY request (HTML, static assets, REST, and WebSocket upgrades).
    //    This bridge NEVER mints or refreshes Set-Cookie over HTTP.
    let presented_cookie = extract_bridge_cookie(&head.headers, &state.cookie_name);
    let cookie_valid = presented_cookie.is_some_and(|cookie| {
        let digest: [u8; 32] = Sha256::digest(cookie.as_bytes()).into();
        constant_time_eq_32(&digest, &state.cookie_secret_sha256)
    });
    if !cookie_valid {
        write_simple_json_response(
            client_reader.get_mut(),
            "403 Forbidden",
            "window_bridge_session_required",
            "Pre-seeded window bridge session cookie is required for all Control Room resources",
        );
        return;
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

    if is_ws_upgrade {
        handle_websocket_upgrade(client_reader, &head, state);
        return;
    }

    let body = match read_client_request_body(&mut client_reader, &head.headers) {
        Ok(body) => body,
        Err(ClientBodyError::PayloadTooLarge) => {
            write_simple_json_response(
                client_reader.get_mut(),
                "413 Payload Too Large",
                "window_bridge_payload_too_large",
                "Request body exceeds 128 MiB local authorized window bridge limit",
            );
            return;
        }
        Err(ClientBodyError::MalformedOrClosed) => return,
    };

    handle_http_forward(client_reader.get_mut(), &head, &body, state);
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

fn write_streamed_bridge_response(
    client_stream: &mut TcpStream,
    request_method: &str,
    status: u16,
    upstream_headers: &[(String, String)],
    known_content_length: Option<u64>,
    body_reader: &mut dyn Read,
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

    client_stream
        .write_all(head.as_bytes())
        .context("failed to write bridge HTTP response headers")?;

    if no_body_status || is_head {
        client_stream.flush()?;
        return Ok(());
    }

    let mut buf = vec![0u8; STREAM_COPY_CHUNK_BYTES];
    let mut total_copied: u64 = 0;
    loop {
        match body_reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                total_copied = total_copied.saturating_add(n as u64);
                if use_chunked_output {
                    let chunk_head = format!("{n:x}\r\n");
                    client_stream.write_all(chunk_head.as_bytes())?;
                    client_stream.write_all(&buf[..n])?;
                    client_stream.write_all(b"\r\n")?;
                } else {
                    client_stream.write_all(&buf[..n])?;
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
        client_stream.write_all(b"0\r\n\r\n")?;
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

    let body_slice = (!request_body.is_empty()).then_some(request_body);
    let mut response_started = false;
    let forward_res = if state.upstream.scheme == "http" {
        state.loopback_client.send_streaming_with_redirect_policy(
            &request.method,
            &upstream_url,
            &forward_headers,
            body_slice,
            &state.bearer_token,
            &state.expected_instance_id,
            BRIDGE_UPSTREAM_TIMEOUT,
            true,
            |status, headers, known_len, body_reader| {
                response_started = true;
                write_streamed_bridge_response(
                    client_stream,
                    &request.method,
                    status,
                    headers,
                    known_len,
                    body_reader,
                )
            },
        )
    } else {
        send_verified_https_bridge_request_streaming(
            &request.method,
            &upstream_url,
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
                )
            },
        )
    };

    if let Err(error) = forward_res {
        if !response_started {
            write_simple_json_response(
                client_stream,
                "502 Bad Gateway",
                "window_bridge_upstream_failed",
                &format!("Pinned Fullmag API verification or forwarding failed: {error}"),
            );
        }
    }
}

fn send_verified_https_bridge_request_streaming<F>(
    method: &str,
    url: &str,
    extra_headers: &[(String, String)],
    body: Option<&[u8]>,
    state: &WindowBridgeState,
    on_response: F,
) -> Result<()>
where
    F: FnOnce(u16, &[(String, String)], Option<u64>, &mut dyn Read) -> Result<()>,
{
    let client = build_verified_https_client_for_host(
        &state.upstream.host,
        BRIDGE_HTTPS_CONNECT_TIMEOUT,
        None,
    )
    .context("failed to build verified HTTPS client for window bridge")?;
    let reqwest_method = reqwest::Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes())
        .with_context(|| format!("invalid HTTP method '{method}'"))?;
    let mut req = client
        .request(reqwest_method, url)
        .bearer_auth(&state.bearer_token)
        .header("x-fullmag-api-instance", &state.expected_instance_id);
    for (name, value) in extra_headers {
        req = req.header(name.as_str(), value.as_str());
    }
    if let Some(payload) = body {
        req = req.body(payload.to_vec());
    }
    let mut resp = req
        .send()
        .with_context(|| format!("HTTPS window bridge request failed for {url}"))?;
    let status = resp.status().as_u16();
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|val| (k.as_str().to_string(), val.trim().to_string()))
        })
        .collect();
    validate_non_followed_redirect_status(status, &headers, true)?;
    if let Some(observed) = optional_single_header(&headers, "x-fullmag-api-instance")? {
        if observed != state.expected_instance_id {
            bail!(
                "HTTPS upstream x-fullmag-api-instance '{observed}' differs from expected '{}'",
                state.expected_instance_id
            );
        }
    }
    let known_len = if status_forbids_content_length_and_body(status) {
        None
    } else if method.eq_ignore_ascii_case("HEAD") {
        optional_single_header(&headers, "content-length")?
            .and_then(|v| v.parse::<u64>().ok())
    } else {
        resp.content_length()
    };
    on_response(status, &headers, known_len, &mut resp)
}

fn build_upstream_ws_upgrade_request(
    request: &ParsedClientRequestHead,
    state: &WindowBridgeState,
) -> String {
    let host_header = format_http_host_header(&state.upstream.host, state.upstream.port);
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
        if matches!(
            lower.as_str(),
            "sec-websocket-key"
                | "sec-websocket-version"
                | "sec-websocket-protocol"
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
    client_reader: BufReader<TcpStream>,
    request: &ParsedClientRequestHead,
    state: &WindowBridgeState,
) {
    if state.upstream.scheme == "https" {
        handle_https_websocket_upgrade(client_reader, request, state);
        return;
    }
    handle_loopback_http_websocket_upgrade(client_reader, request, state);
}

fn handle_loopback_http_websocket_upgrade(
    mut client_reader: BufReader<TcpStream>,
    request: &ParsedClientRequestHead,
    state: &WindowBridgeState,
) {
    // 1. Confirm unauthenticated GET /healthz matches expected_instance_id on
    //    the EXACT TCP socket before sending the Bearer-authenticated WS upgrade!
    let mut upstream_reader = match connect_and_verify_loopback_socket(
        &state.upstream.host,
        state.upstream.port,
        &state.expected_instance_id,
        Duration::from_secs(5),
    ) {
        Ok(reader) => reader,
        Err(error) => {
            write_simple_json_response(
                client_reader.get_mut(),
                "502 Bad Gateway",
                "window_bridge_ws_identity_failed",
                &format!(
                    "Pinned Fullmag API /healthz verification failed before WebSocket upgrade: {error}"
                ),
            );
            return;
        }
    };

    let upgrade_req = build_upstream_ws_upgrade_request(request, state);
    let _ = upstream_reader
        .get_mut()
        .set_write_timeout(Some(Duration::from_secs(10)));
    let _ = upstream_reader
        .get_mut()
        .set_read_timeout(Some(Duration::from_secs(10)));
    if upstream_reader
        .get_mut()
        .write_all(upgrade_req.as_bytes())
        .is_err()
        || upstream_reader.get_mut().flush().is_err()
    {
        write_simple_json_response(
            client_reader.get_mut(),
            "502 Bad Gateway",
            "window_bridge_ws_upgrade_write_failed",
            "Failed to send WebSocket upgrade request to verified upstream",
        );
        return;
    }

    // 2. Read upstream WebSocket upgrade response headers.
    let mut resp_header_buf = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        match upstream_reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => {
                write_simple_json_response(
                    client_reader.get_mut(),
                    "502 Bad Gateway",
                    "window_bridge_ws_upgrade_read_failed",
                    "Upstream closed connection during WebSocket upgrade",
                );
                return;
            }
            Ok(_) => {
                resp_header_buf.extend_from_slice(&line);
                if resp_header_buf.len() > MAX_BRIDGE_REQUEST_HEADER_BYTES {
                    write_simple_json_response(
                        client_reader.get_mut(),
                        "502 Bad Gateway",
                        "window_bridge_ws_upgrade_headers_too_large",
                        "Upstream WebSocket upgrade headers exceeded limit",
                    );
                    return;
                }
                if resp_header_buf.ends_with(b"\r\n\r\n") || resp_header_buf.ends_with(b"\n\n") {
                    break;
                }
            }
        }
    }

    let status_code =
        match validate_ws_upgrade_response_headers(&resp_header_buf, &state.expected_instance_id) {
            Ok(code) => code,
            Err(error) => {
                write_simple_json_response(
                    client_reader.get_mut(),
                    "502 Bad Gateway",
                    "window_bridge_ws_invalid_response",
                    &format!("{error:#}"),
                );
                return;
            }
        };

    let client_leftover = client_reader.buffer().to_vec();
    let upstream_leftover = upstream_reader.buffer().to_vec();
    let mut client_stream = client_reader.into_inner();
    let mut upstream_stream = upstream_reader.into_inner();

    if client_stream.write_all(&resp_header_buf).is_err() || client_stream.flush().is_err() {
        return;
    }
    if status_code != 101 {
        return;
    }

    // 3. Flush any already-buffered post-upgrade bytes in both directions, then
    //    relay raw WebSocket frames bidirectionally until either peer closes.
    if !upstream_leftover.is_empty() && client_stream.write_all(&upstream_leftover).is_err() {
        return;
    }
    if !client_leftover.is_empty() && upstream_stream.write_all(&client_leftover).is_err() {
        return;
    }

    let _ = client_stream.set_read_timeout(None);
    let _ = client_stream.set_write_timeout(None);
    let _ = upstream_stream.set_read_timeout(None);
    let _ = upstream_stream.set_write_timeout(None);

    let (Ok(mut c_read), Ok(mut u_write)) =
        (client_stream.try_clone(), upstream_stream.try_clone())
    else {
        return;
    };

    let c2u = thread::spawn(move || {
        let _ = std::io::copy(&mut c_read, &mut u_write);
        let _ = u_write.shutdown(Shutdown::Write);
    });
    let _ = std::io::copy(&mut upstream_stream, &mut client_stream);
    let _ = client_stream.shutdown(Shutdown::Both);
    let _ = upstream_stream.shutdown(Shutdown::Both);
    let _ = c2u.join();
}

#[cfg(test)]
fn decode_pem_certificates(pem: &[u8]) -> Result<Vec<rustls_pki_types::CertificateDer<'static>>> {
    use base64::Engine as _;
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

fn connect_upstream_tcp_for_tls(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    if is_loopback_host(host) {
        return connect_loopback_tcp(host, port, timeout);
    }
    let normalized = normalize_api_auth_host(host);
    let addrs: Vec<SocketAddr> = (normalized.as_str(), port)
        .to_socket_addrs()
        .with_context(|| format!("failed to resolve HTTPS upstream '{normalized}:{port}'"))?
        .collect();
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => return Ok(stream),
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
    mut client_reader: BufReader<TcpStream>,
    request: &ParsedClientRequestHead,
    state: &WindowBridgeState,
) {
    let tls_config = match build_verified_tls_client_config() {
        Ok(cfg) => cfg,
        Err(error) => {
            write_simple_json_response(
                client_reader.get_mut(),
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
                client_reader.get_mut(),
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
                client_reader.get_mut(),
                "502 Bad Gateway",
                "window_bridge_tls_init_failed",
                &format!("Failed to create TLS client connection: {error}"),
            );
            return;
        }
    };
    let mut upstream_tcp = match connect_upstream_tcp_for_tls(
        &state.upstream.host,
        state.upstream.port,
        Duration::from_secs(10),
    ) {
        Ok(stream) => stream,
        Err(error) => {
            write_simple_json_response(
                client_reader.get_mut(),
                "502 Bad Gateway",
                "window_bridge_tls_connect_failed",
                &format!("Failed to connect to HTTPS upstream for WebSocket upgrade: {error:#}"),
            );
            return;
        }
    };
    let _ = upstream_tcp.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = upstream_tcp.set_write_timeout(Some(Duration::from_secs(10)));
    let _ = upstream_tcp.set_nodelay(true);

    // 1. Perform verified TLS handshake & transmit Bearer-authenticated WS upgrade.
    let upgrade_req = build_upstream_ws_upgrade_request(request, state);
    let (resp_header_bytes, upstream_leftover) = {
        let mut tls_stream = rustls::Stream::new(&mut tls_conn, &mut upstream_tcp);
        if let Err(error) = tls_stream
            .write_all(upgrade_req.as_bytes())
            .and_then(|()| tls_stream.flush())
        {
            write_simple_json_response(
                client_reader.get_mut(),
                "502 Bad Gateway",
                "window_bridge_tls_ws_handshake_failed",
                &format!("TLS WebSocket upgrade handshake or write failed: {error}"),
            );
            return;
        }

        // 2. Read upstream HTTP upgrade response headers over verified TLS.
        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            match tls_stream.read(&mut chunk) {
                Ok(0) => {
                    write_simple_json_response(
                        client_reader.get_mut(),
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
                            client_reader.get_mut(),
                            "502 Bad Gateway",
                            "window_bridge_tls_ws_headers_too_large",
                            "HTTPS upstream WebSocket upgrade headers exceeded limit",
                        );
                        return;
                    }
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => {
                    write_simple_json_response(
                        client_reader.get_mut(),
                        "502 Bad Gateway",
                        "window_bridge_tls_ws_read_failed",
                        &format!("Failed to read HTTPS WebSocket upgrade response: {err}"),
                    );
                    return;
                }
            }
        };
        let leftover = raw.split_off(header_end);
        (raw, leftover)
    };

    let status_code =
        match validate_ws_upgrade_response_headers(&resp_header_bytes, &state.expected_instance_id)
        {
            Ok(code) => code,
            Err(error) => {
                write_simple_json_response(
                    client_reader.get_mut(),
                    "502 Bad Gateway",
                    "window_bridge_tls_ws_invalid_response",
                    &format!("{error:#}"),
                );
                return;
            }
        };

    let client_leftover = client_reader.buffer().to_vec();
    let mut client_stream = client_reader.into_inner();
    if client_stream.write_all(&resp_header_bytes).is_err() || client_stream.flush().is_err() {
        return;
    }
    if status_code != 101 {
        return;
    }

    // 3. Full-duplex non-blocking TLS relay (single-thread poll loop; never clones ClientConnection).
    relay_client_and_tls_upstream(
        client_stream,
        upstream_tcp,
        tls_conn,
        upstream_leftover,
        client_leftover,
    );
}

fn relay_client_and_tls_upstream(
    mut client: TcpStream,
    mut upstream: TcpStream,
    mut tls: rustls::ClientConnection,
    initial_to_client: Vec<u8>,
    initial_to_upstream: Vec<u8>,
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
        DEFAULT_MAX_API_RESPONSE_BYTES, TEST_HTTPS_ROOT_CERT_PEM,
    };
    use std::process::{Command as ProcessCommand, Stdio};
    use std::sync::atomic::AtomicUsize;
    use std::sync::Mutex;

    static TEST_TLS_ROOT_LOCK: Mutex<()> = Mutex::new(());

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
    fn bridge_never_mints_cookie_over_http_and_requires_pre_seeded_cookie_for_rest_and_ws() {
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

        let server = thread::spawn(move || {
            while !stop_srv.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let upstream_calls_conn = Arc::clone(&upstream_calls_srv);
                        let upstream_cookies_conn = Arc::clone(&upstream_cookies_srv);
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
                                for line in req.lines().skip(1) {
                                    if line.to_ascii_lowercase().starts_with("cookie:") {
                                        upstream_cookies_conn.lock().unwrap().push(line.to_string());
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
                                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: dummy\r\nx-fullmag-api-instance: {uuid}\r\n\r\n"
                                    );
                                    if reader.get_mut().write_all(upgrade_resp.as_bytes()).is_err() {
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

        // 1. Unauthenticated external visits to /, /workspace/, /v2/sessions, AND WS MUST ALL get 403
        //    and NEVER receive Set-Cookie or reach the upstream API!
        for path in ["/", "/workspace/", "/v2/sessions"] {
            let resp = http
                .get(format!("{}{path}", bridge.base_url()))
                .send()
                .expect("unauth request");
            assert_eq!(resp.status().as_u16(), 403, "unauthenticated {path} must fail closed");
            assert!(
                resp.headers().get(reqwest::header::SET_COOKIE).is_none(),
                "bridge MUST NEVER emit Set-Cookie on {path}"
            );
        }
        // Invalid/stale cookie on /workspace/ ALSO gets 403 and NEVER refreshes Set-Cookie!
        let stale_cookie = format!("fullmag_window_bridge_session_{}=deadbeef", bridge.port());
        let stale_resp = http
            .get(format!("{}/workspace/", bridge.base_url()))
            .header(reqwest::header::COOKIE, &stale_cookie)
            .send()
            .unwrap();
        assert_eq!(stale_resp.status().as_u16(), 403);
        assert!(stale_resp.headers().get(reqwest::header::SET_COOKIE).is_none());

        // Unauthenticated WS upgrade MUST get 403!
        let mut unauth_ws = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        unauth_ws
            .write_all(
                format!(
                    "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
                    bridge.port(),
                    bridge.port()
                )
                .as_bytes(),
            )
            .unwrap();
        let mut unauth_ws_resp = String::new();
        unauth_ws.read_to_string(&mut unauth_ws_resp).unwrap();
        assert!(
            unauth_ws_resp.starts_with("HTTP/1.1 403 "),
            "unauth WS must return 403: {unauth_ws_resp}"
        );
        assert_eq!(
            upstream_calls.load(Ordering::Acquire),
            0,
            "unauthenticated clients must NEVER trigger upstream API requests"
        );

        // 2. Internal verify_static_root_ready authenticates with its private cookie and succeeds!
        assert!(bridge.verify_static_root_ready(Duration::from_secs(5)));

        // 3. Client holding the private launcher-supplied cookie succeeds for HTML, REST, and WS,
        //    and NEVER receives Set-Cookie or leaks the bridge cookie to upstream!
        let bootstrap = bridge.session_cookie();
        assert!(bootstrap
            .validate_for_url(&format!("{}/workspace/?fullmag_api_instance={uuid}", bridge.base_url()))
            .is_ok());
        let cookie_header = bootstrap.to_cookie_header_value();

        let shell_resp = http
            .get(format!("{}/workspace/", bridge.base_url()))
            .header(reqwest::header::COOKIE, &cookie_header)
            .send()
            .unwrap();
        assert_eq!(shell_resp.status().as_u16(), 200);
        assert!(shell_resp.headers().get(reqwest::header::SET_COOKIE).is_none());

        let api_resp = http
            .get(format!("{}/v2/sessions", bridge.base_url()))
            .header(reqwest::header::COOKIE, &cookie_header)
            .send()
            .unwrap();
        assert_eq!(api_resp.status().as_u16(), 200);
        assert!(api_resp.text().unwrap().contains("\"session_id\":\"s1\""));

        // Cross-origin request with valid cookie STILL gets 403!
        let evil_origin = http
            .get(format!("{}/v2/sessions", bridge.base_url()))
            .header(reqwest::header::COOKIE, &cookie_header)
            .header(reqwest::header::ORIGIN, "https://evil.example")
            .send()
            .unwrap();
        assert_eq!(evil_origin.status().as_u16(), 403);

        // Duplicate/ambiguous Sec-Fetch-Site header MUST fail closed with 403!
        let mut dup_sfs = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        dup_sfs
            .write_all(
                format!(
                    "GET /v2/sessions HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nCookie: {cookie_header}\r\nSec-Fetch-Site: same-origin\r\nSec-Fetch-Site: cross-site\r\nConnection: close\r\n\r\n",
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

        // Authorized WS upgrade succeeds and relays frames!
        let mut ws_stream = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        ws_stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        ws_stream
            .write_all(
                format!(
                    "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nCookie: {cookie_header}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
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
            "bridge session cookie must NEVER leak to upstream API"
        );
    }

    #[test]
    fn bootstrap_stdin_parser_validates_origin_and_fails_closed() {
        let valid = WindowBridgeSessionBootstrap {
            schema: WINDOW_BRIDGE_BOOTSTRAP_SCHEMA.to_string(),
            cookie_name: "fullmag_window_bridge_session_45123".to_string(),
            cookie_value: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                .to_string(),
            origin: "http://127.0.0.1:45123".to_string(),
        };
        let payload = format!("{}\n", serde_json::to_string(&valid).unwrap());
        let parsed = WindowBridgeSessionBootstrap::parse_from_reader(payload.as_bytes())
            .expect("valid bootstrap payload must parse");
        assert_eq!(parsed, valid);
        assert!(parsed
            .validate_for_url("http://127.0.0.1:45123/workspace/?fullmag_api_instance=11111111-1111-4111-8111-111111111111")
            .is_ok());
        assert!(parsed
            .to_set_cookie_string()
            .unwrap()
            .contains("Domain=127.0.0.1; Path=/; HttpOnly; SameSite=Strict"));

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
        bad_cookie_name.cookie_name = "fullmag_window_bridge_session_99999".to_string();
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
            "fullmag_window_bridge_session_12345=spoof; Path=/"
        ));
        assert!(is_bridge_set_cookie_header(
            "set-cookie",
            "fullmag_window_bridge_session=spoof; Path=/"
        ));
        assert!(!is_bridge_set_cookie_header("set-cookie", "other_cookie=1; Path=/"));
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
                                // Stream 66 MiB via Transfer-Encoding: chunked (just like workspace ZIP streaming!)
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
        let cookie_header = bridge.session_cookie().to_cookie_header_value();

        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();

        // 1. Stream 66 MiB chunked archive through bridge and verify exact length + SHA-256!
        let mut expected_hasher = Sha256::new();
        let pattern_chunk = vec![0xA5u8; 64 * 1024];
        for _ in 0..(total_stream_bytes / pattern_chunk.len()) {
            expected_hasher.update(&pattern_chunk);
        }
        let expected_sha = expected_hasher.finalize();

        for path in ["/v2/archive-chunked", "/v2/archive-fixed"] {
            let mut resp = http
                .get(format!("{}{path}", bridge.base_url()))
                .header(reqwest::header::COOKIE, &cookie_header)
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
            assert_eq!(total_read, total_stream_bytes, "exact 66 MiB count for {path}");
            assert_eq!(
                actual_hasher.finalize().as_slice(),
                expected_sha.as_slice(),
                "exact 66 MiB SHA-256 checksum for {path}"
            );
        }

        // 2. Request with Content-Length > 128 MiB MUST return 413 Payload Too Large immediately!
        let oversized = (MAX_BRIDGE_REQUEST_BODY_BYTES as u64) + 1;
        let mut raw_413 = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        raw_413
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        raw_413
            .write_all(
                format!(
                    "POST /v2/sessions/import HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nCookie: {cookie_header}\r\nContent-Length: {oversized}\r\nConnection: close\r\n\r\n",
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
        let cookie_pair = bridge.session_cookie().to_cookie_header_value();

        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        let redir_resp = http
            .get(format!("{}/workspace?x=1", bridge.base_url()))
            .header(reqwest::header::COOKIE, &cookie_pair)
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
                    "GET /v2/etag-resource HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nCookie: {cookie_pair}\r\nIf-None-Match: \"v1\"\r\nConnection: close\r\n\r\n",
                    bridge.port()
                )
                .as_bytes(),
            )
            .unwrap();
        let mut raw_304_resp = String::new();
        raw_304.read_to_string(&mut raw_304_resp).unwrap();
        assert!(raw_304_resp.starts_with("HTTP/1.1 304 Not Modified\r\n"), "{raw_304_resp}");
        assert!(!raw_304_resp.to_ascii_lowercase().contains("content-length:"));

        let mut raw_204 = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        raw_204
            .write_all(
                format!(
                    "DELETE /v2/sessions/s1 HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nCookie: {cookie_pair}\r\nConnection: close\r\n\r\n",
                    bridge.port()
                )
                .as_bytes(),
            )
            .unwrap();
        let mut raw_204_resp = String::new();
        raw_204.read_to_string(&mut raw_204_resp).unwrap();
        assert!(raw_204_resp.starts_with("HTTP/1.1 204 No Content\r\n"), "{raw_204_resp}");
        assert!(!raw_204_resp.to_ascii_lowercase().contains("content-length:"));

        for evil in ["/v2/evil-abs", "/v2/evil-proto-rel"] {
            assert_eq!(
                http.get(format!("{}{evil}", bridge.base_url()))
                    .header(reqwest::header::COOKIE, &cookie_pair)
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

        // Part 2: Real verified TLS (rustls) WebSocket upgrade + bidirectional frame relay!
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

        struct ResetTestCert;
        impl Drop for ResetTestCert {
            fn drop(&mut self) {
                *TEST_HTTPS_ROOT_CERT_PEM
                    .write()
                    .unwrap_or_else(|p| p.into_inner()) = None;
            }
        }
        let _cert_reset = ResetTestCert;
        *TEST_HTTPS_ROOT_CERT_PEM.write().unwrap() = Some(ca_cert_pem);

        let tls_listener = TcpListener::bind("127.0.0.1:0").expect("bind TLS server");
        let tls_port = tls_listener.local_addr().unwrap().port();
        tls_listener.set_nonblocking(true).unwrap();
        let tls_stop = Arc::new(AtomicBool::new(false));
        let tls_stop_srv = Arc::clone(&tls_stop);
        let tls_seen_auth = Arc::new(AtomicBool::new(false));
        let tls_seen_auth_srv = Arc::clone(&tls_seen_auth);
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
                                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: tls-accept\r\nx-fullmag-api-instance: {uuid}\r\n\r\n"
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
        let cookie_pair = tls_bridge.session_cookie().to_cookie_header_value();

        let mut ws_stream =
            TcpStream::connect(("127.0.0.1", tls_bridge.port())).expect("connect TLS bridge WS");
        ws_stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        ws_stream
            .write_all(
                format!(
                    "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nCookie: {cookie_pair}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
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
                    "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nCookie: {cookie_pair}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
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
    fn standalone_sidecar_bearer_flow_prepares_authoring_and_serves_pre_seeded_bridge() {
        // Exercises the exact P1 #7 standalone Tauri ApiSidecar startup flow:
        // 1. Mock API requires Bearer on /v2/platform/openapi.json, /workspace/, REST, and WS,
        //    returning 401 without Bearer (so legacy tokenless prepare_for_authoring fails!).
        // 2. prepare_for_authoring_with_target with expected_instance_id + bearer_token succeeds!
        // 3. LocalAuthorizedWindowBridge serves /workspace/, REST, and WS ONLY with pre-seeded cookie!
        let uuid = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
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
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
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
                                        && lower.contains(&format!("x-fullmag-api-instance: {uuid}"));
                                if !authorized {
                                    let resp = format!(
                                        "HTTP/1.1 401 Unauthorized\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                                    );
                                    let _ = reader.get_mut().write_all(resp.as_bytes());
                                    break;
                                }
                                if first.starts_with("GET /v2/platform/openapi.json ") {
                                    let resp = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{openapi_conn}",
                                        openapi_conn.len()
                                    );
                                    if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                        break;
                                    }
                                } else if first.starts_with("GET /v2/sessions/s1/events/ws ")
                                    && lower.contains("upgrade: websocket")
                                {
                                    let resp = format!(
                                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ok\r\nx-fullmag-api-instance: {uuid}\r\n\r\n"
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
                                    // Verify desktop save-and-bind forwards authoring pin + scope + Bearer
                                    // without leaking bridge cookies, and confirm upstream bridge Set-Cookie is stripped!
                                    let has_pin = lower.contains("x-fullmag-authoring-pin: desktop-pin-77");
                                    let has_scope = lower.contains("x-fullmag-session-scope: s1|s1@1|api:1");
                                    let no_bridge_cookie = !lower.contains("fullmag_window_bridge_session");
                                    let (status, body) = if has_pin && has_scope && no_bridge_cookie {
                                        ("200 OK", r#"{"bound":true}"#)
                                    } else {
                                        ("400 Bad Request", r#"{"code":"missing_headers"}"#)
                                    };
                                    let resp = format!(
                                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nSet-Cookie: fullmag_window_bridge_session_1=evil; Path=/\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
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
                                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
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

        let root = tempfile::tempdir().unwrap();
        let state = root.path().join(".fullmag");
        std::fs::create_dir_all(&state).unwrap();

        // Tokenless prepare_for_authoring fails with 401 against a Bearer-protected API.
        assert!(
            crate::application_attach::prepare_for_authoring(root.path(), &state, port).is_err(),
            "tokenless prepare_for_authoring must fail against Bearer-protected API"
        );

        // Standalone sidecar flow: target with expected_instance_id + bearer_token succeeds!
        let target = crate::application_attach::ApiConnectionTarget::loopback_http(port)
            .with_expected_instance_id(Some(uuid.to_string()))
            .with_bearer_token(Some(secret.to_string()));
        let binding = crate::application_attach::prepare_for_authoring_with_target(
            root.path(),
            &state,
            target,
        )
        .expect("prepare_for_authoring_with_target with Bearer must succeed");
        assert_eq!(binding.api_instance_id(), uuid);

        let bridge = LocalAuthorizedWindowBridge::start(
            ApiEndpoint {
                scheme: "http".to_string(),
                host: "127.0.0.1".to_string(),
                port,
            },
            binding.api_instance_id().to_string(),
            secret.to_string(),
        )
        .expect("start standalone sidecar window bridge");
        assert!(bridge.verify_static_root_ready(Duration::from_secs(5)));

        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let ui_url = format!(
            "{}workspace/?fullmag_api_instance={}",
            bridge.web_url(),
            binding.api_instance_id()
        );
        let bootstrap = bridge.session_cookie();
        bootstrap
            .validate_for_url(&ui_url)
            .expect("sidecar bootstrap must validate against ui_url");

        // External client without pre-seeded cookie gets 403.
        assert_eq!(http.get(&ui_url).send().unwrap().status().as_u16(), 403);
        // Pre-seeded Tauri WebView cookie gets 200 for /workspace/, REST, and 101 for WS!
        let cookie = bootstrap.to_cookie_header_value();
        assert_eq!(
            http.get(&ui_url)
                .header(reqwest::header::COOKIE, &cookie)
                .send()
                .unwrap()
                .status()
                .as_u16(),
            200
        );
        assert_eq!(
            http.get(format!("{}/v2/sessions", bridge.base_url()))
                .header(reqwest::header::COOKIE, &cookie)
                .send()
                .unwrap()
                .status()
                .as_u16(),
            200
        );

        // Desktop script_save_and_bind POST /v2/sessions/current/model/script/bind:
        // fails closed (403) without bridge cookie, succeeds (200) WITH bridge cookie,
        // and strips any spoofed upstream Set-Cookie targeting bridge cookie names!
        assert_eq!(
            http.post(format!(
                "{}/v2/sessions/current/model/script/bind",
                bridge.base_url()
            ))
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
            .header(reqwest::header::COOKIE, &cookie)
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

        let mut ws = TcpStream::connect(("127.0.0.1", bridge.port())).unwrap();
        ws.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        ws.write_all(
            format!(
                "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nCookie: {cookie}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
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

        drop(bridge);
        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }
}
