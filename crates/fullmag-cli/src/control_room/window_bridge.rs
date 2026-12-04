use anyhow::{bail, Context, Result};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::verified_loopback_http::{
    connect_and_verify_loopback_socket, connect_loopback_tcp, optional_single_header,
    parse_header_lines, validate_non_followed_redirect_status, VerifiedLoopbackHttpClient,
    DEFAULT_MAX_API_RESPONSE_BYTES,
};
use super::ApiEndpoint;

const WINDOW_BRIDGE_COOKIE_PREFIX: &str = "fullmag_window_bridge_session_";
const LEGACY_WINDOW_BRIDGE_COOKIE_NAME: &str = "fullmag_window_bridge_session";
const MAX_BRIDGE_REQUEST_HEADER_BYTES: usize = 64 * 1024;
const MAX_BRIDGE_REQUEST_BODY_BYTES: usize = 64 * 1024 * 1024;
const BRIDGE_UPSTREAM_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_TLS_RELAY_BUFFER_BYTES: usize = 64 * 1024;

struct WindowBridgeState {
    bridge_port: u16,
    upstream: ApiEndpoint,
    expected_instance_id: String,
    bearer_token: String,
    cookie_name: String,
    cookie_secret: String,
    loopback_client: VerifiedLoopbackHttpClient,
}

/// Local, window-scoped HTTP & WebSocket bridge bound strictly to `127.0.0.1:0`
/// for packaged/static Control Room launches against a Bearer-protected Fullmag API.
///
/// Security guarantees:
/// - Never puts the Bearer token in any URL, query string, or browser JS.
/// - Enforces strict `Host`, `Origin`, `Sec-Fetch-Site`, and a port-scoped per-window
///   `HttpOnly; SameSite=Strict; Path=/` cookie authorization.
/// - On loopback `http://` upstreams, confirms unauthenticated `GET /healthz`
///   matches `expected_instance_id` on every newly opened upstream TCP socket
///   BEFORE transmitting `Authorization: Bearer` (for both HTTP and WebSocket upgrades).
/// - On `https://` upstreams, verifies TLS certificates via `rustls` + `webpki-roots`
///   for both HTTP and full-duplex WebSocket upgrades.
pub(crate) struct LocalAuthorizedWindowBridge {
    port: u16,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
}

impl LocalAuthorizedWindowBridge {
    pub(crate) fn start(
        upstream: ApiEndpoint,
        expected_instance_id: String,
        bearer_token: String,
    ) -> Result<Self> {
        let scheme = upstream.scheme.trim().to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            bail!("window bridge upstream scheme must be http or https, got '{scheme}'");
        }
        if scheme == "http" && !super::is_loopback_host(&upstream.host) {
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
        let state = Arc::new(WindowBridgeState {
            bridge_port: port,
            upstream: ApiEndpoint {
                scheme,
                host: super::normalize_api_auth_host(&upstream.host),
                port: upstream.port,
            },
            expected_instance_id,
            bearer_token,
            cookie_name,
            cookie_secret,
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
            stop,
            accept_thread: Some(accept_thread),
        })
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub(crate) fn web_url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    /// Poll static Control Room readiness THROUGH the authorized window bridge
    /// (`GET http://127.0.0.1:<bridge_port>/`) with no proxy and no redirects
    /// until `timeout` expires so transient startup races recover cleanly.
    pub(crate) fn verify_static_root_ready(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let url = self.web_url();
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
                if let Ok(response) = client.get(&url).send() {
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

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&a, &b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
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

fn is_shell_navigation_route(method: &str, request_target: &str) -> bool {
    if !method.eq_ignore_ascii_case("GET") && !method.eq_ignore_ascii_case("HEAD") {
        return false;
    }
    let path = request_target.split('?').next().unwrap_or(request_target);
    matches!(
        path,
        "/" | "/index.html"
            | "/workspace"
            | "/workspace/"
            | "/workspace.html"
            | "/hub"
            | "/hub/"
            | "/hub.html"
    )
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

struct ParsedClientRequest {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn read_client_request(reader: &mut BufReader<TcpStream>) -> Result<ParsedClientRequest> {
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
            if reader.read_line(&mut size_line)? == 0 {
                bail!("truncated client chunked request");
            }
            let size_hex = size_line
                .split(';')
                .next()
                .context("chunk size missing")?
                .trim();
            let chunk_size = usize::from_str_radix(size_hex, 16)?;
            if chunk_size == 0 {
                loop {
                    let mut trailer = String::new();
                    let n = reader.read_line(&mut trailer)?;
                    if n == 0 || trailer == "\r\n" || trailer == "\n" {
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
                bail!("client request body exceeds limit");
            }
            let start = body.len();
            body.resize(start + chunk_size, 0);
            reader.read_exact(&mut body[start..])?;
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf)?;
            if &crlf != b"\r\n" {
                bail!("client chunked request missing CRLF");
            }
        }
    } else if let Some(len_str) = optional_single_header(&headers, "content-length")? {
        let len = len_str
            .parse::<usize>()
            .context("invalid client Content-Length")?;
        if len > MAX_BRIDGE_REQUEST_BODY_BYTES {
            bail!("client request body exceeds limit");
        }
        body.resize(len, 0);
        reader.read_exact(&mut body)?;
    }

    Ok(ParsedClientRequest {
        method,
        target,
        headers,
        body,
    })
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
    let request = match read_client_request(&mut client_reader) {
        Ok(req) => req,
        Err(_) => return,
    };

    // 1. Strict Host header check (prevents DNS rebinding).
    let host_ok = optional_single_header(&request.headers, "host")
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
    for (name, value) in &request.headers {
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

    // 3. Strict Sec-Fetch-Site check (blocks cross-site/other-port browser fetches).
    if let Ok(Some(fetch_site)) = optional_single_header(&request.headers, "sec-fetch-site") {
        let lower = fetch_site.to_ascii_lowercase();
        if lower != "same-origin" && lower != "none" {
            write_simple_json_response(
                client_reader.get_mut(),
                "403 Forbidden",
                "window_bridge_cross_site_forbidden",
                "Cross-site browser request rejected by local authorized window bridge",
            );
            return;
        }
    }

    // 4. Port-scoped per-window HttpOnly; SameSite=Strict session cookie enforcement.
    let presented_cookie = extract_bridge_cookie(&request.headers, &state.cookie_name);
    let cookie_valid = presented_cookie
        .is_some_and(|cookie| constant_time_eq(cookie.as_bytes(), state.cookie_secret.as_bytes()));
    let is_ws_upgrade = request.method.eq_ignore_ascii_case("GET")
        && request
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("upgrade") && v.eq_ignore_ascii_case("websocket"))
        && request.headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("connection")
                && v.split(',')
                    .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
        });

    let shell_nav = !is_ws_upgrade && is_shell_navigation_route(&request.method, &request.target);
    let should_set_cookie = if shell_nav {
        // Already passed Host + Origin + Sec-Fetch-Site checks: issue or refresh the
        // port-scoped window cookie cleanly (even if a browser sends a stale cookie
        // left over from a previous launch on the same ephemeral port).
        !cookie_valid
    } else {
        if !cookie_valid {
            write_simple_json_response(
                client_reader.get_mut(),
                "403 Forbidden",
                "window_bridge_session_required",
                "Window bridge session cookie is required for protected Control Room resources",
            );
            return;
        }
        false
    };

    if is_ws_upgrade {
        handle_websocket_upgrade(client_reader, &request, state);
        return;
    }

    handle_http_forward(
        client_reader.get_mut(),
        &request,
        state,
        should_set_cookie,
    );
}

fn handle_http_forward(
    client_stream: &mut TcpStream,
    request: &ParsedClientRequest,
    state: &WindowBridgeState,
    should_set_cookie: bool,
) {
    let upstream_url = format!("{}{}", state.upstream.base_url(), request.target);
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
        ) {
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

    let body_slice = (!request.body.is_empty()).then_some(request.body.as_slice());
    let upstream_resp = if state.upstream.scheme == "http" {
        state.loopback_client.send_with_redirect_policy(
            &request.method,
            &upstream_url,
            &forward_headers,
            body_slice,
            &state.bearer_token,
            &state.expected_instance_id,
            BRIDGE_UPSTREAM_TIMEOUT,
            DEFAULT_MAX_API_RESPONSE_BYTES,
            true,
        )
    } else {
        send_verified_https_bridge_request(
            &request.method,
            &upstream_url,
            &forward_headers,
            body_slice,
            state,
        )
    };

    let response = match upstream_resp {
        Ok(resp) => resp,
        Err(error) => {
            write_simple_json_response(
                client_stream,
                "502 Bad Gateway",
                "window_bridge_upstream_failed",
                &format!("Pinned Fullmag API verification or forwarding failed: {error}"),
            );
            return;
        }
    };

    let no_body_status = status_forbids_content_length_and_body(response.status);
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        response.status,
        reason_phrase(response.status)
    );
    for (name, value) in &response.headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "connection" | "keep-alive" | "transfer-encoding" | "content-length"
        ) {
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
    if should_set_cookie && (200..400).contains(&response.status) {
        head.push_str(&format!(
            "Set-Cookie: {}={}; HttpOnly; SameSite=Strict; Path=/\r\n",
            state.cookie_name, state.cookie_secret
        ));
    }
    if !no_body_status {
        head.push_str(&format!("Content-Length: {}\r\n", response.body.len()));
    }
    head.push_str("Connection: close\r\n\r\n");

    if client_stream.write_all(head.as_bytes()).is_ok() {
        if !no_body_status && !request.method.eq_ignore_ascii_case("HEAD") {
            let _ = client_stream.write_all(&response.body);
        }
        let _ = client_stream.flush();
    }
}

fn send_verified_https_bridge_request(
    method: &str,
    url: &str,
    extra_headers: &[(String, String)],
    body: Option<&[u8]>,
    state: &WindowBridgeState,
) -> Result<super::verified_loopback_http::VerifiedApiResponse> {
    let client =
        super::build_https_probe_client_for_host(&state.upstream.host, BRIDGE_UPSTREAM_TIMEOUT)
            .context("failed to build verified HTTPS client for window bridge")?;
    let reqwest_method = reqwest::Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes())
        .with_context(|| format!("invalid HTTP method '{method}'"))?;
    let mut req = client
        .request(reqwest_method, url)
        .timeout(BRIDGE_UPSTREAM_TIMEOUT)
        .bearer_auth(&state.bearer_token)
        .header("x-fullmag-api-instance", &state.expected_instance_id);
    for (name, value) in extra_headers {
        req = req.header(name.as_str(), value.as_str());
    }
    if let Some(payload) = body {
        req = req.body(payload.to_vec());
    }
    let resp = req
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
    let mut resp_body = Vec::new();
    if !status_forbids_content_length_and_body(status) {
        resp.take((DEFAULT_MAX_API_RESPONSE_BYTES + 1) as u64)
            .read_to_end(&mut resp_body)
            .context("failed to read HTTPS window bridge response body")?;
        if resp_body.len() > DEFAULT_MAX_API_RESPONSE_BYTES {
            bail!("HTTPS window bridge response exceeds size limit");
        }
    }
    Ok(super::verified_loopback_http::VerifiedApiResponse {
        status,
        headers,
        body: resp_body,
    })
}

fn build_upstream_ws_upgrade_request(
    request: &ParsedClientRequest,
    state: &WindowBridgeState,
) -> String {
    let host_header = super::format_http_host_header(&state.upstream.host, state.upstream.port);
    let mut upgrade_req = format!(
        "GET {} HTTP/1.1\r\nHost: {host_header}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nAuthorization: Bearer {}\r\nx-fullmag-api-instance: {}\r\n",
        request.target, state.bearer_token, state.expected_instance_id
    );
    for (name, value) in &request.headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "sec-websocket-key"
                | "sec-websocket-version"
                | "sec-websocket-protocol"
                | "sec-websocket-extensions"
                | "x-fullmag-session-scope"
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
    request: &ParsedClientRequest,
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
    request: &ParsedClientRequest,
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
        if let Some(pem) = super::test_https_root_cert_pem() {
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
    if super::is_loopback_host(host) {
        return connect_loopback_tcp(host, port, timeout);
    }
    let normalized = super::normalize_api_auth_host(host);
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
    request: &ParsedClientRequest,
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
