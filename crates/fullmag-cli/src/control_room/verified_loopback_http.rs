use anyhow::{bail, Context, Result};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_HEALTH_BODY_BYTES: usize = 64 * 1024;
const MAX_IDLE_CONNECTIONS: usize = 8;
pub(crate) const DEFAULT_MAX_API_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct VerifiedApiResponse {
    pub(crate) status: u16,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

impl VerifiedApiResponse {
    pub(crate) fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find_map(|(key, value)| {
            if key.eq_ignore_ascii_case(name) {
                let trimmed = value.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed);
                }
            }
            None
        })
    }

    pub(crate) fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.body).context("failed to decode JSON response")
    }

    pub(crate) fn error_for_status(&self) -> Result<()> {
        if self.is_success() {
            Ok(())
        } else {
            let preview = String::from_utf8_lossy(&self.body[..self.body.len().min(512)]);
            bail!("HTTP {}: {}", self.status, preview.trim());
        }
    }
}

pub(crate) struct RawParsedHttpResponse {
    pub(crate) status_code: u16,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
    pub(crate) will_close: bool,
}

pub(crate) fn optional_single_header<'a>(
    headers: &'a [(String, String)],
    name: &str,
) -> Result<Option<&'a str>> {
    let values: Vec<&str> = headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
        .collect();
    match values.as_slice() {
        [] => Ok(None),
        [single] if !single.is_empty() && !single.contains(['\r', '\n']) => Ok(Some(*single)),
        _ => bail!("HTTP header '{name}' is empty, invalid, or ambiguous"),
    }
}

pub(crate) fn parse_header_lines(headers_raw: &str) -> Vec<(String, String)> {
    headers_raw
        .lines()
        .skip(1)
        .filter_map(|line| {
            let line = line.trim_end_matches('\r');
            let (name, value) = line.split_once(':')?;
            let name = name.trim();
            if name.is_empty() {
                return None;
            }
            Some((name.to_string(), value.trim().to_string()))
        })
        .collect()
}

#[derive(Debug)]
struct PreHeaderConnectionClosed(std::io::Error);

impl std::fmt::Display for PreHeaderConnectionClosed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for PreHeaderConnectionClosed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

fn is_connection_closed_io_kind(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionReset
            | ErrorKind::BrokenPipe
            | ErrorKind::ConnectionAborted
    )
}

pub(crate) fn is_safe_same_origin_relative_location(location: &str) -> bool {
    let trimmed = location.trim();
    trimmed.starts_with('/')
        && !trimmed.starts_with("//")
        && !trimmed.contains(['\r', '\n', '\0', '\\'])
        && !trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
}

pub(crate) fn validate_non_followed_redirect_status(
    status_code: u16,
    headers: &[(String, String)],
    allow_safe_relative_redirects: bool,
) -> Result<()> {
    if status_code == 304 {
        return Ok(());
    }
    if (300..400).contains(&status_code) {
        if allow_safe_relative_redirects && matches!(status_code, 301 | 302 | 303 | 307 | 308) {
            let Some(location) = optional_single_header(headers, "location")? else {
                bail!("upstream redirect (HTTP {status_code}) missing Location header");
            };
            if is_safe_same_origin_relative_location(location) {
                return Ok(());
            }
            bail!(
                "upstream redirect (HTTP {status_code}) to non-relative Location '{location}' is not allowed"
            );
        }
        bail!("loopback API redirect (HTTP {status_code}) is not allowed");
    }
    Ok(())
}

pub(crate) fn read_http_response_from_reader<R: BufRead>(
    reader: &mut R,
    method: &str,
    max_body_bytes: usize,
) -> Result<RawParsedHttpResponse> {
    let mut header_buf = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => {
                let err = std::io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "connection closed while reading HTTP response headers",
                );
                if header_buf.is_empty() && line.is_empty() {
                    return Err(anyhow::Error::new(PreHeaderConnectionClosed(err)));
                }
                return Err(err.into());
            }
            Ok(_) => {}
            Err(err) => {
                if header_buf.is_empty()
                    && line.is_empty()
                    && is_connection_closed_io_kind(err.kind())
                {
                    return Err(anyhow::Error::new(PreHeaderConnectionClosed(err)));
                }
                return Err(err.into());
            }
        }
        header_buf.extend_from_slice(&line);
        if header_buf.len() > MAX_HEADER_BYTES {
            bail!("HTTP response headers exceed {MAX_HEADER_BYTES}-byte limit");
        }
        if header_buf.ends_with(b"\r\n\r\n") || header_buf.ends_with(b"\n\n") {
            break;
        }
    }
    let headers_raw =
        std::str::from_utf8(&header_buf).context("HTTP response headers are not UTF-8")?;
    let first_line = headers_raw
        .lines()
        .next()
        .context("HTTP status line missing")?;
    let mut parts = first_line.split_whitespace();
    let version = parts.next().context("HTTP version missing")?;
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        bail!("unsupported HTTP version '{version}'");
    }
    let status_code = parts
        .next()
        .context("HTTP status code missing")?
        .parse::<u16>()
        .context("invalid HTTP status code")?;
    let headers = parse_header_lines(headers_raw);

    let connection_tokens: Vec<String> = headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("connection"))
        .flat_map(|(_, value)| value.split(',').map(|t| t.trim().to_ascii_lowercase()))
        .collect();
    let mut will_close = if version == "HTTP/1.0" {
        !connection_tokens.iter().any(|token| token == "keep-alive")
    } else {
        connection_tokens.iter().any(|token| token == "close")
    };

    let no_body = method.eq_ignore_ascii_case("HEAD")
        || status_code == 204
        || status_code == 304
        || (100..200).contains(&status_code);

    let is_chunked = headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("transfer-encoding"))
        .any(|(_, value)| {
            value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("chunked"))
        });

    let mut body = Vec::new();
    if no_body {
        // RFC 9112: 1xx, 204, 304, and responses to HEAD carry no message body.
    } else if is_chunked {
        loop {
            let mut size_line = String::new();
            if reader.read_line(&mut size_line)? == 0 {
                bail!("chunked HTTP response truncated before chunk size");
            }
            let size_hex = size_line
                .split(';')
                .next()
                .context("chunk size missing")?
                .trim();
            let chunk_size = usize::from_str_radix(size_hex, 16).context("invalid chunk size")?;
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
                .is_none_or(|total| total > max_body_bytes)
            {
                bail!("chunked HTTP response body exceeds {max_body_bytes}-byte limit");
            }
            let start = body.len();
            body.resize(start + chunk_size, 0);
            reader.read_exact(&mut body[start..])?;
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf)?;
            if &crlf != b"\r\n" {
                bail!("chunked HTTP response missing CRLF terminator");
            }
        }
    } else if let Some(len_str) = optional_single_header(&headers, "content-length")? {
        let content_len = len_str
            .parse::<usize>()
            .context("invalid Content-Length header")?;
        if content_len > max_body_bytes {
            bail!("HTTP response body exceeds {max_body_bytes}-byte limit");
        }
        body.resize(content_len, 0);
        reader.read_exact(&mut body)?;
    } else {
        will_close = true;
        reader
            .take((max_body_bytes + 1) as u64)
            .read_to_end(&mut body)?;
        if body.len() > max_body_bytes {
            bail!("HTTP response body exceeds {max_body_bytes}-byte limit");
        }
    }

    Ok(RawParsedHttpResponse {
        status_code,
        headers,
        body,
        will_close,
    })
}

pub(crate) fn connect_loopback_tcp(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    let normalized = super::normalize_api_auth_host(host);
    if normalized.is_empty() || !super::is_loopback_host(&normalized) {
        bail!("refusing loopback TCP connect to non-loopback host '{host}'");
    }
    if port == 0 {
        bail!("loopback TCP port must be nonzero");
    }
    if let Ok(ip) = normalized.parse::<IpAddr>() {
        if !ip.is_loopback() {
            bail!("refusing loopback TCP connect to non-loopback IP '{ip}'");
        }
        return TcpStream::connect_timeout(&SocketAddr::new(ip, port), timeout)
            .with_context(|| format!("failed to connect to loopback API {ip}:{port}"));
    }
    let mut addrs: Vec<SocketAddr> = (normalized.as_str(), port)
        .to_socket_addrs()
        .with_context(|| format!("failed to resolve loopback host '{normalized}'"))?
        .filter(|addr| addr.ip().is_loopback())
        .collect();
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
    addrs.dedup();
    let mut last_error: Option<anyhow::Error> = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => return Ok(stream),
            Err(error) => {
                last_error = Some(
                    anyhow::Error::new(error)
                        .context(format!("failed to connect to loopback API {addr}")),
                );
            }
        }
    }
    Err(last_error
        .unwrap_or_else(|| anyhow::anyhow!("no loopback address resolved for host '{host}'")))
}

/// Connect directly to loopback `(host, port)` and verify `GET /healthz` on a
/// keep-alive HTTP/1.1 connection confirms `fullmag-api` AND exact
/// `x-fullmag-api-instance == expected_instance_id`. Returns the still-open
/// `BufReader<TcpStream>` ready to transmit an authenticated follow-up request
/// on THAT EXACT SAME TCP socket.
pub(crate) fn connect_and_verify_loopback_socket(
    host: &str,
    port: u16,
    expected_instance_id: &str,
    timeout: Duration,
) -> Result<BufReader<TcpStream>> {
    let expected = expected_instance_id.trim();
    if expected.is_empty() || expected.contains(['\r', '\n']) {
        bail!("expected API instance ID is empty or invalid");
    }
    let probe_timeout = timeout.min(Duration::from_secs(5));
    let stream = connect_loopback_tcp(host, port, probe_timeout)?;
    let _ = stream.set_read_timeout(Some(probe_timeout));
    let _ = stream.set_write_timeout(Some(probe_timeout));
    let _ = stream.set_nodelay(true);

    let mut reader = BufReader::new(stream);
    let host_header = super::format_http_host_header(host, port);
    let health_req = format!(
        "GET /healthz HTTP/1.1\r\nHost: {host_header}\r\nAccept: application/json\r\nConnection: keep-alive\r\n\r\n"
    );
    reader
        .get_mut()
        .write_all(health_req.as_bytes())
        .context("failed to write unauthenticated loopback /healthz probe")?;
    reader.get_mut().flush()?;

    let health_resp = read_http_response_from_reader(&mut reader, "GET", MAX_HEALTH_BODY_BYTES)
        .context("failed to read loopback /healthz identity response")?;
    if (300..400).contains(&health_resp.status_code) {
        bail!(
            "loopback /healthz redirect (HTTP {}) is not allowed",
            health_resp.status_code
        );
    }
    if health_resp.status_code != 200 {
        bail!(
            "loopback /healthz identity probe returned HTTP {}",
            health_resp.status_code
        );
    }
    let health_doc: serde_json::Value = serde_json::from_slice(&health_resp.body)
        .context("loopback /healthz response is not valid JSON")?;
    if health_doc.get("status").and_then(serde_json::Value::as_str) != Some("ok")
        || health_doc
            .get("service")
            .and_then(serde_json::Value::as_str)
            != Some("fullmag-api")
    {
        bail!("loopback /healthz did not confirm fullmag-api identity");
    }
    if let Some(contract) = optional_single_header(&health_resp.headers, "x-api-contract-version")?
    {
        if contract != "1.0.0" {
            bail!("loopback /healthz returned unsupported API contract version '{contract}'");
        }
    }
    let observed_instance = optional_single_header(&health_resp.headers, "x-fullmag-api-instance")?
        .context("loopback /healthz missing x-fullmag-api-instance header")?;
    if observed_instance != expected {
        bail!(
            "loopback /healthz x-fullmag-api-instance '{observed_instance}' differs from expected '{expected}'"
        );
    }
    if health_resp.will_close {
        bail!("loopback /healthz closed keep-alive connection before authenticated request");
    }
    Ok(reader)
}

fn socket_is_idle_and_open(reader: &BufReader<TcpStream>) -> bool {
    if !reader.buffer().is_empty() {
        return false;
    }
    let stream = reader.get_ref();
    if stream.set_nonblocking(true).is_err() {
        return false;
    }
    let mut probe = [0u8; 1];
    let alive = matches!(
        stream.peek(&mut probe),
        Err(ref error) if error.kind() == ErrorKind::WouldBlock
    );
    let _ = stream.set_nonblocking(false);
    alive
}

fn validate_header_token(name: &str) -> Result<()> {
    if name.is_empty()
        || !name.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'^' | b'`' | b'|' | b'~')
        })
    {
        bail!("invalid HTTP header name '{name}'");
    }
    Ok(())
}

fn validate_header_value(name: &str, value: &str) -> Result<()> {
    if value.contains(['\r', '\n', '\0']) {
        bail!("HTTP header '{name}' contains invalid control characters");
    }
    Ok(())
}

struct VerifiedLoopbackConn {
    reader: BufReader<TcpStream>,
    host: String,
    port: u16,
    expected_instance_id: String,
}

/// Persistent loopback HTTP/1.1 client that confirms `GET /healthz` matches
/// `expected_instance_id` on EVERY newly opened direct TCP socket (zero proxy,
/// zero redirects) BEFORE transmitting `Authorization: Bearer`.
pub(crate) struct VerifiedLoopbackHttpClient {
    pool: Mutex<Vec<VerifiedLoopbackConn>>,
}

impl VerifiedLoopbackHttpClient {
    pub(crate) fn new() -> Self {
        Self {
            pool: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn clear_idle(&self) {
        let mut pool = self
            .pool
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        pool.clear();
    }

    fn checkout_idle(
        &self,
        host: &str,
        port: u16,
        expected_instance_id: &str,
    ) -> Option<VerifiedLoopbackConn> {
        let mut pool = self
            .pool
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while let Some(pos) = pool.iter().rposition(|conn| {
            conn.host == host
                && conn.port == port
                && conn.expected_instance_id == expected_instance_id
        }) {
            let conn = pool.remove(pos);
            if socket_is_idle_and_open(&conn.reader) {
                return Some(conn);
            }
        }
        None
    }

    fn checkin_idle(&self, conn: VerifiedLoopbackConn) {
        let mut pool = self
            .pool
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if pool.len() >= MAX_IDLE_CONNECTIONS {
            pool.remove(0);
        }
        pool.push(conn);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send(
        &self,
        method: &str,
        url: &str,
        extra_headers: &[(String, String)],
        body: Option<&[u8]>,
        bearer_token: &str,
        expected_instance_id: &str,
        timeout: Duration,
        max_response_bytes: usize,
    ) -> Result<VerifiedApiResponse> {
        self.send_with_redirect_policy(
            method,
            url,
            extra_headers,
            body,
            bearer_token,
            expected_instance_id,
            timeout,
            max_response_bytes,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send_with_redirect_policy(
        &self,
        method: &str,
        url: &str,
        extra_headers: &[(String, String)],
        body: Option<&[u8]>,
        bearer_token: &str,
        expected_instance_id: &str,
        timeout: Duration,
        max_response_bytes: usize,
        allow_safe_relative_redirects: bool,
    ) -> Result<VerifiedApiResponse> {
        let parsed = reqwest::Url::parse(url.trim())
            .with_context(|| format!("invalid loopback API URL '{url}'"))?;
        if !parsed.scheme().eq_ignore_ascii_case("http") {
            bail!("VerifiedLoopbackHttpClient only accepts http:// URLs");
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            bail!("loopback API URL must not contain userinfo");
        }
        let host = parsed
            .host_str()
            .map(super::normalize_api_auth_host)
            .filter(|h| !h.is_empty() && super::is_loopback_host(h))
            .context("VerifiedLoopbackHttpClient requires a loopback host")?;
        let port = parsed
            .port_or_known_default()
            .filter(|port| *port != 0)
            .context("loopback API URL missing port")?;

        let method = method.trim().to_ascii_uppercase();
        if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) {
            bail!("invalid HTTP method '{method}'");
        }
        let mut request_target = parsed.path().to_string();
        if request_target.is_empty() {
            request_target.push('/');
        }
        if let Some(query) = parsed.query() {
            request_target.push('?');
            request_target.push_str(query);
        }
        if request_target.contains(['\r', '\n', ' ']) {
            bail!("loopback API request target contains invalid characters");
        }

        let token = bearer_token.trim();
        if token.is_empty() || token.contains(['\r', '\n']) {
            bail!("Bearer token is empty or contains invalid header characters");
        }
        let expected_instance = expected_instance_id.trim();
        if expected_instance.is_empty() || expected_instance.contains(['\r', '\n']) {
            bail!("expected API instance ID is empty or invalid");
        }
        for (name, value) in extra_headers {
            validate_header_token(name)?;
            validate_header_value(name, value)?;
        }

        let host_header = super::format_http_host_header(&host, port);
        let mut req_head = format!(
            "{method} {request_target} HTTP/1.1\r\nHost: {host_header}\r\nAuthorization: Bearer {token}\r\nx-fullmag-api-instance: {expected_instance}\r\nConnection: keep-alive\r\n"
        );
        let mut has_accept = false;
        for (name, value) in extra_headers {
            if name.eq_ignore_ascii_case("host")
                || name.eq_ignore_ascii_case("authorization")
                || name.eq_ignore_ascii_case("x-fullmag-api-instance")
                || name.eq_ignore_ascii_case("connection")
                || name.eq_ignore_ascii_case("content-length")
                || name.eq_ignore_ascii_case("transfer-encoding")
                || name.eq_ignore_ascii_case("proxy-authorization")
            {
                continue;
            }
            if name.eq_ignore_ascii_case("accept") {
                has_accept = true;
            }
            req_head.push_str(name);
            req_head.push_str(": ");
            req_head.push_str(value);
            req_head.push_str("\r\n");
        }
        if !has_accept {
            req_head.push_str("Accept: application/json\r\n");
        }
        if let Some(payload) = body {
            req_head.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        } else if matches!(method.as_str(), "POST" | "PUT" | "PATCH") {
            req_head.push_str("Content-Length: 0\r\n");
        }
        req_head.push_str("\r\n");
        let mut req_bytes = req_head.into_bytes();
        if let Some(payload) = body {
            req_bytes.extend_from_slice(payload);
        }

        for attempt in 0..2 {
            let (mut conn, was_reused) = if attempt == 0 {
                if let Some(idle) = self.checkout_idle(&host, port, expected_instance) {
                    (idle, true)
                } else {
                    let reader =
                        connect_and_verify_loopback_socket(&host, port, expected_instance, timeout)?;
                    (
                        VerifiedLoopbackConn {
                            reader,
                            host: host.clone(),
                            port,
                            expected_instance_id: expected_instance.to_string(),
                        },
                        false,
                    )
                }
            } else {
                let reader =
                    connect_and_verify_loopback_socket(&host, port, expected_instance, timeout)?;
                (
                    VerifiedLoopbackConn {
                        reader,
                        host: host.clone(),
                        port,
                        expected_instance_id: expected_instance.to_string(),
                    },
                    false,
                )
            };

            let _ = conn.reader.get_mut().set_read_timeout(Some(timeout));
            let _ = conn.reader.get_mut().set_write_timeout(Some(timeout));

            let write_res = conn
                .reader
                .get_mut()
                .write_all(&req_bytes)
                .and_then(|()| conn.reader.get_mut().flush());
            if let Err(err) = write_res {
                if was_reused && is_connection_closed_io_kind(err.kind()) {
                    continue;
                }
                return Err(err).context("failed to write authenticated loopback API request");
            }

            let resp = match read_http_response_from_reader(
                &mut conn.reader,
                &method,
                max_response_bytes,
            ) {
                Ok(resp) => resp,
                Err(err) => {
                    // Only retry a reused keep-alive socket on pre-header connection-closed
                    // errors (EOF/Reset/BrokenPipe/Aborted). Never replay on TimedOut,
                    // WouldBlock, or HTTP parse/body-size errors.
                    if was_reused && err.downcast_ref::<PreHeaderConnectionClosed>().is_some() {
                        continue;
                    }
                    return Err(err).context("failed to read authenticated loopback API response");
                }
            };

            validate_non_followed_redirect_status(
                resp.status_code,
                &resp.headers,
                allow_safe_relative_redirects,
            )?;
            if let Some(observed_instance) =
                optional_single_header(&resp.headers, "x-fullmag-api-instance")?
            {
                if observed_instance != expected_instance {
                    bail!(
                        "loopback API response x-fullmag-api-instance '{observed_instance}' differs from verified '{expected_instance}'"
                    );
                }
            }

            if !resp.will_close && conn.reader.buffer().is_empty() {
                self.checkin_idle(conn);
            }

            return Ok(VerifiedApiResponse {
                status: resp.status_code,
                headers: resp.headers,
                body: resp.body,
            });
        }

        bail!("loopback API request failed after reconnecting and re-verifying /healthz")
    }
}

pub(crate) fn shared_verified_loopback_http_client() -> &'static VerifiedLoopbackHttpClient {
    static CLIENT: OnceLock<VerifiedLoopbackHttpClient> = OnceLock::new();
    CLIENT.get_or_init(VerifiedLoopbackHttpClient::new)
}

fn unauthenticated_loopback_reqwest_client() -> &'static reqwest::blocking::Client {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(180))
            .build()
            .expect("unauthenticated loopback client should build")
    })
}

/// Send an API HTTP request with full per-connection security:
/// - Loopback `http://` with `FULLMAG_API_AUTH_TOKEN` + verified expected instance:
///   uses `VerifiedLoopbackHttpClient` (direct TCP, zero proxy, zero redirects,
///   unauthenticated `/healthz` identity confirmation on every new TCP socket before Bearer).
/// - Loopback `http://` without auth (or unpinned discovery):
///   uses `.no_proxy()` + `Policy::none()` without attaching Bearer.
/// - Remote / loopback `https://`:
///   uses verified rustls `reqwest::blocking::Client` with `Policy::none()` (and `.no_proxy()` on loopback).
#[allow(clippy::too_many_arguments)]
pub(crate) fn send_verified_api_request_with_client(
    loopback_client: &VerifiedLoopbackHttpClient,
    method: &str,
    url: &str,
    extra_headers: &[(String, String)],
    body: Option<&[u8]>,
    explicit_expected_instance_id: Option<&str>,
    timeout: Duration,
    max_response_bytes: usize,
) -> Result<VerifiedApiResponse> {
    super::ensure_url_transport_security_for_auth(url)?;
    let endpoint = super::parse_api_auth_endpoint(url)
        .with_context(|| format!("invalid Fullmag API URL '{url}'"))?;
    let bearer_token = super::api_auth_token_from_env();
    let pinned_instance = super::pinned_api_auth_instance_for_url(url);
    let explicit_instance = explicit_expected_instance_id
        .map(str::trim)
        .filter(|value| !value.is_empty());

    if let (Some(pinned), Some(explicit)) = (pinned_instance.as_deref(), explicit_instance) {
        if pinned != explicit {
            bail!(
                "expected API instance '{explicit}' disagrees with pinned API target '{pinned}'"
            );
        }
    }

    let is_loopback_http = endpoint.scheme.eq_ignore_ascii_case("http")
        && super::is_loopback_host(&endpoint.host);

    if is_loopback_http {
        if let Some(token) = bearer_token.as_deref() {
            if let Some(expected_instance) = pinned_instance.as_deref().or(explicit_instance) {
                return loopback_client.send(
                    method,
                    url,
                    extra_headers,
                    body,
                    token,
                    expected_instance,
                    timeout,
                    max_response_bytes,
                );
            }
        }
        // Unauthenticated (or unpinned) loopback HTTP: direct loopback with .no_proxy(),
        // Policy::none(), and NEVER attaching Authorization: Bearer.
        let reqwest_method =
            reqwest::Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes())
                .with_context(|| format!("invalid HTTP method '{method}'"))?;
        let mut req = unauthenticated_loopback_reqwest_client()
            .request(reqwest_method, url)
            .timeout(timeout);
        if let Some(expected_instance) = pinned_instance.as_deref().or(explicit_instance) {
            req = req.header("x-fullmag-api-instance", expected_instance);
        }
        for (name, value) in extra_headers {
            if name.eq_ignore_ascii_case("authorization")
                || name.eq_ignore_ascii_case("x-fullmag-api-instance")
            {
                continue;
            }
            req = req.header(name.as_str(), value.as_str());
        }
        if let Some(payload) = body {
            req = req.body(payload.to_vec());
        }
        return finish_reqwest_response(
            req.send()
                .with_context(|| format!("{method} {url} loopback request failed"))?,
            pinned_instance.as_deref().or(explicit_instance),
            max_response_bytes,
        );
    }

    // HTTPS (or unauthenticated non-loopback HTTP when no token is configured).
    let client = if endpoint.scheme.eq_ignore_ascii_case("https") {
        super::build_https_probe_client_for_host(&endpoint.host, timeout)
            .context("failed to build verified HTTPS client")?
    } else {
        reqwest::blocking::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("failed to build HTTP client")?
    };

    let reqwest_method =
        reqwest::Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes())
            .with_context(|| format!("invalid HTTP method '{method}'"))?;
    let mut req = client.request(reqwest_method, url).timeout(timeout);
    let expected_instance = pinned_instance.as_deref().or(explicit_instance);
    if let Some(inst) = expected_instance {
        req = req.header("x-fullmag-api-instance", inst);
        if let Some(token) = bearer_token.as_deref() {
            req = req.bearer_auth(token);
        }
    }
    for (name, value) in extra_headers {
        if name.eq_ignore_ascii_case("authorization")
            || name.eq_ignore_ascii_case("x-fullmag-api-instance")
        {
            continue;
        }
        req = req.header(name.as_str(), value.as_str());
    }
    if let Some(payload) = body {
        req = req.body(payload.to_vec());
    }
    finish_reqwest_response(
        req.send()
            .with_context(|| format!("{method} {url} request failed"))?,
        expected_instance,
        max_response_bytes,
    )
}

pub(crate) fn send_verified_api_request(
    method: &str,
    url: &str,
    extra_headers: &[(String, String)],
    body: Option<&[u8]>,
    explicit_expected_instance_id: Option<&str>,
    timeout: Duration,
    max_response_bytes: usize,
) -> Result<VerifiedApiResponse> {
    send_verified_api_request_with_client(
        shared_verified_loopback_http_client(),
        method,
        url,
        extra_headers,
        body,
        explicit_expected_instance_id,
        timeout,
        max_response_bytes,
    )
}

fn finish_reqwest_response(
    response: reqwest::blocking::Response,
    expected_instance: Option<&str>,
    max_response_bytes: usize,
) -> Result<VerifiedApiResponse> {
    let status = response.status().as_u16();
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|val| (name.as_str().to_string(), val.trim().to_string()))
        })
        .collect();
    validate_non_followed_redirect_status(status, &headers, false)?;
    if let Some(expected) = expected_instance {
        if let Some(observed) = optional_single_header(&headers, "x-fullmag-api-instance")? {
            if observed != expected {
                bail!(
                    "API response x-fullmag-api-instance '{observed}' differs from expected '{expected}'"
                );
            }
        }
    }
    let mut body = Vec::new();
    response
        .take((max_response_bytes + 1) as u64)
        .read_to_end(&mut body)
        .context("failed to read API response body")?;
    if body.len() > max_response_bytes {
        bail!("API response body exceeds {max_response_bytes}-byte limit");
    }
    Ok(VerifiedApiResponse {
        status,
        headers,
        body,
    })
}
