//! Verified direct-TCP loopback HTTP/1.1 client and shared API endpoint helpers.
//!
//! Security guarantees:
//! - Never uses `HTTP_PROXY` / `ALL_PROXY` for loopback connections.
//! - Never auto-follows HTTP redirects.
//! - Confirms unauthenticated `GET /healthz` (`fullmag-api` + exact expected
//!   `x-fullmag-api-instance`) on EVERY newly opened loopback TCP socket BEFORE
//!   transmitting `Authorization: Bearer`.
//! - On reused keep-alive sockets, automatically retries pre-header connection-closed
//!   errors ONLY for safe read methods (`GET`, `HEAD`, `OPTIONS`) — NEVER replaying
//!   mutating requests (`POST`, `PUT`, `PATCH`, `DELETE`).
//! - Supports unbounded streaming responses for `LocalAuthorizedWindowBridge`.

use anyhow::{bail, Context, Result};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const CANCELLABLE_IO_SLICE: Duration = Duration::from_millis(100);

pub const API_AUTH_TOKEN_ENV: &str = "FULLMAG_API_AUTH_TOKEN";
pub const DEFAULT_MAX_API_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_HEALTH_BODY_BYTES: usize = 64 * 1024;
const MAX_IDLE_CONNECTIONS: usize = 8;

#[cfg(test)]
pub(crate) static TEST_HTTPS_ROOT_CERT_PEM: std::sync::RwLock<Option<Vec<u8>>> =
    std::sync::RwLock::new(None);

#[cfg(test)]
pub(crate) fn test_https_root_cert_pem() -> Option<Vec<u8>> {
    TEST_HTTPS_ROOT_CERT_PEM
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

pub fn api_auth_token_from_env() -> Option<String> {
    std::env::var(API_AUTH_TOKEN_ENV)
        .ok()
        .map(|raw| raw.trim().to_string())
        .filter(|trimmed| !trimmed.is_empty() && !trimmed.contains(['\r', '\n']))
}

pub fn normalize_api_auth_host(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase()
}

pub fn is_loopback_host(host: &str) -> bool {
    crate::runtime_service_client::is_loopback_host(host)
}

pub fn format_url_host(host: &str) -> String {
    let normalized = normalize_api_auth_host(host);
    if normalized.contains(':') {
        format!("[{normalized}]")
    } else {
        normalized
    }
}

pub fn format_http_host_header(host: &str, port: u16) -> String {
    format!("{}:{port}", format_url_host(host))
}

pub fn canonical_non_nil_uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value.trim())
        .is_ok_and(|parsed| !parsed.is_nil() && parsed.to_string() == value.trim())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiEndpoint {
    pub scheme: String,
    pub host: String,
    pub port: u16,
}

impl ApiEndpoint {
    pub fn base_url(&self) -> String {
        format!(
            "{}://{}:{}",
            self.scheme,
            format_url_host(&self.host),
            self.port
        )
    }
}

pub fn build_verified_https_client_for_host(
    host: &str,
    connect_timeout: Duration,
    request_timeout: Option<Duration>,
) -> Result<reqwest::blocking::Client> {
    let mut builder = reqwest::blocking::Client::builder()
        .connect_timeout(connect_timeout)
        .timeout(request_timeout)
        .redirect(reqwest::redirect::Policy::none());
    if is_loopback_host(host) {
        builder = builder.no_proxy();
    }
    #[cfg(test)]
    {
        if let Some(pem) = test_https_root_cert_pem() {
            if let Ok(cert) = reqwest::Certificate::from_pem(&pem) {
                builder = builder.add_root_certificate(cert);
            }
        }
    }
    builder
        .build()
        .context("failed to build verified HTTPS client")
}

#[derive(Debug, Clone)]
pub struct VerifiedApiResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl VerifiedApiResponse {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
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

    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.body).context("failed to decode JSON response")
    }

    pub fn error_for_status(&self) -> Result<()> {
        if self.is_success() {
            Ok(())
        } else {
            let preview = String::from_utf8_lossy(&self.body[..self.body.len().min(512)]);
            bail!("HTTP {}: {}", self.status, preview.trim());
        }
    }
}

pub struct RawParsedHttpResponse {
    pub status_code: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub will_close: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpBodyFraming {
    NoBody,
    ContentLength(u64),
    Chunked,
    CloseDelimited,
}

pub struct ParsedHttpResponseHead {
    pub status_code: u16,
    pub headers: Vec<(String, String)>,
    pub will_close: bool,
    pub framing: HttpBodyFraming,
}

pub fn optional_single_header<'a>(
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

pub fn parse_header_lines(headers_raw: &str) -> Vec<(String, String)> {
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

/// Only safe, read-only HTTP methods may be automatically retried on a reused
/// keep-alive socket after pre-header connection close. Mutating methods
/// (`POST`, `PUT`, `PATCH`, `DELETE`) MUST NEVER be replayed automatically.
pub fn is_safe_retryable_method(method: &str) -> bool {
    matches!(
        method.trim().to_ascii_uppercase().as_str(),
        "GET" | "HEAD" | "OPTIONS"
    )
}

pub fn is_safe_same_origin_relative_location(location: &str) -> bool {
    let trimmed = location.trim();
    trimmed.starts_with('/')
        && !trimmed.starts_with("//")
        && !trimmed.contains(['\r', '\n', '\0', '\\'])
        && !trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
}

pub fn validate_non_followed_redirect_status(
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

pub fn read_http_response_head_from_reader<R: BufRead>(
    reader: &mut R,
    method: &str,
) -> Result<ParsedHttpResponseHead> {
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

    let framing = if no_body {
        HttpBodyFraming::NoBody
    } else if is_chunked {
        HttpBodyFraming::Chunked
    } else if let Some(len_str) = optional_single_header(&headers, "content-length")? {
        let content_len = len_str
            .parse::<u64>()
            .context("invalid Content-Length header")?;
        HttpBodyFraming::ContentLength(content_len)
    } else {
        will_close = true;
        HttpBodyFraming::CloseDelimited
    };

    Ok(ParsedHttpResponseHead {
        status_code,
        headers,
        will_close,
        framing,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChunkedState {
    ReadSize,
    ReadData(u64),
    Done,
    Failed,
}

/// Streaming HTTP/1.1 chunked transfer-encoding decoder with constant memory overhead.
pub struct ChunkedBodyReader<'a, R: BufRead> {
    reader: &'a mut R,
    state: ChunkedState,
}

impl<'a, R: BufRead> ChunkedBodyReader<'a, R> {
    pub fn new(reader: &'a mut R) -> Self {
        Self {
            reader,
            state: ChunkedState::ReadSize,
        }
    }

    pub fn finished_cleanly(&self) -> bool {
        self.state == ChunkedState::Done
    }
}

fn read_exact_retry_eintr<R: Read>(reader: &mut R, mut buf: &mut [u8]) -> std::io::Result<()> {
    while !buf.is_empty() {
        match reader.read(buf) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "unexpected EOF while reading chunked HTTP terminator",
                ))
            }
            Ok(n) => {
                let tmp = buf;
                buf = &mut tmp[n..];
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

impl<R: BufRead> Read for ChunkedBodyReader<'_, R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            match self.state {
                ChunkedState::Done => return Ok(0),
                ChunkedState::Failed => {
                    return Err(std::io::Error::new(
                        ErrorKind::InvalidData,
                        "chunked HTTP stream already failed",
                    ))
                }
                ChunkedState::ReadSize => {
                    let mut size_line = String::new();
                    let n = loop {
                        match self.reader.read_line(&mut size_line) {
                            Ok(n) => break n,
                            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                            Err(err) => {
                                self.state = ChunkedState::Failed;
                                return Err(err);
                            }
                        }
                    };
                    if n == 0 {
                        self.state = ChunkedState::Failed;
                        return Err(std::io::Error::new(
                            ErrorKind::UnexpectedEof,
                            "chunked HTTP response truncated before chunk size",
                        ));
                    }
                    let Some(size_hex) = size_line.split(';').next().map(str::trim) else {
                        self.state = ChunkedState::Failed;
                        return Err(std::io::Error::new(
                            ErrorKind::InvalidData,
                            "chunk size missing",
                        ));
                    };
                    let chunk_size = match u64::from_str_radix(size_hex, 16) {
                        Ok(size) => size,
                        Err(_) => {
                            self.state = ChunkedState::Failed;
                            return Err(std::io::Error::new(
                                ErrorKind::InvalidData,
                                "invalid chunk size",
                            ));
                        }
                    };
                    if chunk_size == 0 {
                        loop {
                            let mut trailer = String::new();
                            let t = loop {
                                match self.reader.read_line(&mut trailer) {
                                    Ok(t) => break t,
                                    Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                                    Err(err) => {
                                        self.state = ChunkedState::Failed;
                                        return Err(err);
                                    }
                                }
                            };
                            if t == 0 {
                                self.state = ChunkedState::Failed;
                                return Err(std::io::Error::new(
                                    ErrorKind::UnexpectedEof,
                                    "chunked HTTP response truncated in trailers",
                                ));
                            }
                            if trailer == "\r\n" || trailer == "\n" {
                                break;
                            }
                        }
                        self.state = ChunkedState::Done;
                        return Ok(0);
                    }
                    self.state = ChunkedState::ReadData(chunk_size);
                }
                ChunkedState::ReadData(remaining) => {
                    if out.is_empty() {
                        return Ok(0);
                    }
                    let max_now = (remaining.min(out.len() as u64)) as usize;
                    let n = match self.reader.read(&mut out[..max_now]) {
                        Ok(n) => n,
                        Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                        Err(err) => {
                            self.state = ChunkedState::Failed;
                            return Err(err);
                        }
                    };
                    if n == 0 {
                        self.state = ChunkedState::Failed;
                        return Err(std::io::Error::new(
                            ErrorKind::UnexpectedEof,
                            "chunked HTTP response truncated inside chunk body",
                        ));
                    }
                    let left = remaining - (n as u64);
                    if left == 0 {
                        let mut crlf = [0u8; 2];
                        if let Err(err) = read_exact_retry_eintr(self.reader, &mut crlf) {
                            self.state = ChunkedState::Failed;
                            return Err(err);
                        }
                        if &crlf != b"\r\n" {
                            self.state = ChunkedState::Failed;
                            return Err(std::io::Error::new(
                                ErrorKind::InvalidData,
                                "chunked HTTP response missing CRLF terminator",
                            ));
                        }
                        self.state = ChunkedState::ReadSize;
                    } else {
                        self.state = ChunkedState::ReadData(left);
                    }
                    return Ok(n);
                }
            }
        }
    }
}

pub fn read_http_response_from_reader<R: BufRead>(
    reader: &mut R,
    method: &str,
    max_body_bytes: usize,
) -> Result<RawParsedHttpResponse> {
    let head = read_http_response_head_from_reader(reader, method)?;
    let mut body = Vec::new();
    match head.framing {
        HttpBodyFraming::NoBody => {}
        HttpBodyFraming::Chunked => {
            let mut chunked = ChunkedBodyReader::new(reader);
            (&mut chunked)
                .take((max_body_bytes + 1) as u64)
                .read_to_end(&mut body)?;
            if body.len() > max_body_bytes {
                bail!("chunked HTTP response body exceeds {max_body_bytes}-byte limit");
            }
            if !chunked.finished_cleanly() {
                bail!("chunked HTTP response did not terminate cleanly");
            }
        }
        HttpBodyFraming::ContentLength(content_len) => {
            if content_len > max_body_bytes as u64 {
                bail!("HTTP response body exceeds {max_body_bytes}-byte limit");
            }
            let len = content_len as usize;
            body.resize(len, 0);
            reader.read_exact(&mut body)?;
        }
        HttpBodyFraming::CloseDelimited => {
            reader
                .take((max_body_bytes + 1) as u64)
                .read_to_end(&mut body)?;
            if body.len() > max_body_bytes {
                bail!("HTTP response body exceeds {max_body_bytes}-byte limit");
            }
        }
    }

    Ok(RawParsedHttpResponse {
        status_code: head.status_code,
        headers: head.headers,
        body,
        will_close: head.will_close,
    })
}

pub fn connect_loopback_tcp(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    connect_loopback_tcp_cancellable(host, port, Instant::now() + timeout, None)
}

fn connect_loopback_tcp_cancellable(
    host: &str,
    port: u16,
    deadline: Instant,
    stop: Option<&AtomicBool>,
) -> Result<TcpStream> {
    if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(std::io::Error::new(
            ErrorKind::ConnectionAborted,
            "loopback API connection cancelled during shutdown",
        )
        .into());
    }
    let normalized = normalize_api_auth_host(host);
    if normalized.is_empty() || !is_loopback_host(&normalized) {
        bail!("refusing loopback TCP connect to non-loopback host '{host}'");
    }
    if port == 0 {
        bail!("loopback TCP port must be nonzero");
    }
    let addrs: Vec<SocketAddr> = if let Ok(ip) = normalized.parse::<IpAddr>() {
        if !ip.is_loopback() {
            bail!("refusing loopback TCP connect to non-loopback IP '{ip}'");
        }
        vec![SocketAddr::new(ip, port)]
    } else if normalized == "localhost" {
        vec![
            SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), port),
            SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), port),
        ]
    } else {
        let mut resolved: Vec<SocketAddr> = (normalized.as_str(), port)
            .to_socket_addrs()
            .with_context(|| format!("failed to resolve loopback host '{normalized}'"))?
            .filter(|addr| addr.ip().is_loopback())
            .collect();
        resolved.sort_by_key(|addr| if addr.is_ipv4() { 0u8 } else { 1u8 });
        resolved.dedup();
        resolved
    };

    let mut last_error: Option<anyhow::Error> = None;
    for addr in addrs {
        if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Err(std::io::Error::new(
                ErrorKind::ConnectionAborted,
                "loopback API connection cancelled during shutdown",
            )
            .into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                format!("timed out connecting to loopback API {addr}"),
            )
            .into());
        }
        let attempt = if let Some(stop_flag) = stop {
            crate::window_bridge::connect_tcp_addr_cancellable(addr, deadline, stop_flag)
        } else {
            TcpStream::connect_timeout(&addr, remaining)
        };
        match attempt {
            Ok(stream) => return Ok(stream),
            Err(error) => {
                let kind = error.kind();
                let wrapped = anyhow::Error::new(error)
                    .context(format!("failed to connect to loopback API {addr}"));
                if matches!(kind, ErrorKind::ConnectionAborted | ErrorKind::TimedOut) {
                    return Err(wrapped);
                }
                last_error = Some(wrapped);
            }
        }
    }
    Err(last_error
        .unwrap_or_else(|| anyhow::anyhow!("no loopback address resolved for host '{host}'")))
}

/// Probe unauthenticated `GET /healthz` on loopback `127.0.0.1:<port>` and
/// return `true` ONLY if it confirms `{"status":"ok","service":"fullmag-api"}`
/// AND exact canonical nonzero `x-fullmag-api-instance == expected_instance_id`.
/// Never adopts an arbitrary UUID returned by an unrelated listener on the port.
pub fn probe_loopback_health_matches_instance(
    port: u16,
    expected_instance_id: &str,
    timeout: Duration,
) -> bool {
    let expected = expected_instance_id.trim();
    if port == 0 || !canonical_non_nil_uuid(expected) {
        return false;
    }
    let addr = SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let req = format!(
        "GET /healthz HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() || stream.flush().is_err() {
        return false;
    }
    let mut reader = BufReader::new(&mut stream);
    let Ok(resp) = read_http_response_from_reader(&mut reader, "GET", MAX_HEALTH_BODY_BYTES) else {
        return false;
    };
    if resp.status_code != 200 {
        return false;
    }
    let Ok(health_doc) = serde_json::from_slice::<serde_json::Value>(&resp.body) else {
        return false;
    };
    if health_doc.get("status").and_then(serde_json::Value::as_str) != Some("ok")
        || health_doc
            .get("service")
            .and_then(serde_json::Value::as_str)
            != Some("fullmag-api")
    {
        return false;
    }
    let Ok(Some(observed)) = optional_single_header(&resp.headers, "x-fullmag-api-instance") else {
        return false;
    };
    canonical_non_nil_uuid(observed) && observed == expected
}

#[derive(Clone, Copy)]
enum LoopbackTimeoutMode {
    FixedDeadline(Instant),
    RenewableIdle {
        idle_timeout: Duration,
        last_progress: Instant,
    },
}

impl LoopbackTimeoutMode {
    fn remaining(&self) -> Option<Duration> {
        let remaining = match *self {
            Self::FixedDeadline(deadline) => deadline.saturating_duration_since(Instant::now()),
            Self::RenewableIdle {
                idle_timeout,
                last_progress,
            } => idle_timeout.saturating_sub(last_progress.elapsed()),
        };
        if remaining.is_zero() {
            None
        } else {
            Some(remaining)
        }
    }

    fn note_progress(&mut self) {
        if let Self::RenewableIdle { last_progress, .. } = self {
            *last_progress = Instant::now();
        }
    }
}

fn write_all_loopback_cancellable(
    stream: &mut TcpStream,
    mut bytes: &[u8],
    mut mode: LoopbackTimeoutMode,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    while !bytes.is_empty() {
        if stop.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                ErrorKind::ConnectionAborted,
                "loopback bridge request cancelled during shutdown",
            ));
        }
        let Some(remaining) = mode.remaining() else {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "loopback API request write timed out",
            ));
        };
        let slice = remaining
            .min(CANCELLABLE_IO_SLICE)
            .max(Duration::from_millis(10));
        let _ = stream.set_write_timeout(Some(slice));
        match stream.write(bytes) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    ErrorKind::WriteZero,
                    "failed to write whole buffer to loopback API",
                ));
            }
            Ok(n) => {
                mode.note_progress();
                bytes = &bytes[n..];
            }
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                continue;
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    stream.flush()
}

/// Wrapper around `&mut BufReader<TcpStream>` that reads in short slices so a
/// stalled loopback response can be cancelled promptly when `stop` becomes true
/// under either a fixed total deadline or a renewable per-chunk idle timeout.
struct CancellableLoopbackReader<'a> {
    reader: &'a mut BufReader<TcpStream>,
    stop: &'a AtomicBool,
    mode: LoopbackTimeoutMode,
}

impl<'a> CancellableLoopbackReader<'a> {
    fn new(
        reader: &'a mut BufReader<TcpStream>,
        stop: &'a AtomicBool,
        idle_timeout: Duration,
    ) -> Self {
        Self {
            reader,
            stop,
            mode: LoopbackTimeoutMode::RenewableIdle {
                idle_timeout,
                last_progress: Instant::now(),
            },
        }
    }

    fn new_fixed_deadline(
        reader: &'a mut BufReader<TcpStream>,
        stop: &'a AtomicBool,
        deadline: Instant,
    ) -> Self {
        Self {
            reader,
            stop,
            mode: LoopbackTimeoutMode::FixedDeadline(deadline),
        }
    }
}

impl Read for CancellableLoopbackReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if self.stop.load(Ordering::Acquire) {
                return Err(std::io::Error::new(
                    ErrorKind::ConnectionAborted,
                    "loopback bridge request cancelled during shutdown",
                ));
            }
            if !self.reader.buffer().is_empty() {
                let n = self.reader.read(buf)?;
                if n > 0 {
                    self.mode.note_progress();
                }
                return Ok(n);
            }
            let Some(remaining) = self.mode.remaining() else {
                return Err(std::io::Error::new(
                    ErrorKind::TimedOut,
                    "loopback API response timed out",
                ));
            };
            let slice = remaining
                .min(CANCELLABLE_IO_SLICE)
                .max(Duration::from_millis(10));
            let _ = self.reader.get_mut().set_read_timeout(Some(slice));
            match self.reader.read(buf) {
                Ok(n) => {
                    if n > 0 {
                        self.mode.note_progress();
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
}

impl BufRead for CancellableLoopbackReader<'_> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        loop {
            if self.stop.load(Ordering::Acquire) {
                return Err(std::io::Error::new(
                    ErrorKind::ConnectionAborted,
                    "loopback bridge request cancelled during shutdown",
                ));
            }
            if !self.reader.buffer().is_empty() {
                return self.reader.fill_buf();
            }
            let Some(remaining) = self.mode.remaining() else {
                return Err(std::io::Error::new(
                    ErrorKind::TimedOut,
                    "loopback API response timed out",
                ));
            };
            let slice = remaining
                .min(CANCELLABLE_IO_SLICE)
                .max(Duration::from_millis(10));
            let _ = self.reader.get_mut().set_read_timeout(Some(slice));
            match self.reader.fill_buf() {
                Ok(bytes) => {
                    if !bytes.is_empty() {
                        self.mode.note_progress();
                    }
                    // Safety: reborrow via early return once buffer is populated (or EOF).
                    return self.reader.fill_buf();
                }
                Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    continue;
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
    }

    fn consume(&mut self, amt: usize) {
        self.reader.consume(amt);
    }
}

/// Connect directly to loopback `(host, port)` and verify `GET /healthz` on a
/// keep-alive HTTP/1.1 connection confirms `fullmag-api` AND exact
/// `x-fullmag-api-instance == expected_instance_id`. Returns the still-open
/// `BufReader<TcpStream>` ready to transmit an authenticated follow-up request
/// on THAT EXACT SAME TCP socket.
pub fn connect_and_verify_loopback_socket(
    host: &str,
    port: u16,
    expected_instance_id: &str,
    timeout: Duration,
) -> Result<BufReader<TcpStream>> {
    connect_and_verify_loopback_socket_cancellable(host, port, expected_instance_id, timeout, None)
}

/// Like [`connect_and_verify_loopback_socket`], but checks `stop` in short I/O
/// slices across TCP connect, `/healthz` write, and `/healthz` read under a
/// single shared verification deadline so bridge shutdown never blocks waiting
/// on a stalled loopback upstream.
pub fn connect_and_verify_loopback_socket_cancellable(
    host: &str,
    port: u16,
    expected_instance_id: &str,
    timeout: Duration,
    stop: Option<&AtomicBool>,
) -> Result<BufReader<TcpStream>> {
    connect_and_verify_loopback_socket_with_hook(
        host,
        port,
        expected_instance_id,
        timeout,
        stop,
        None,
    )
}

pub(crate) fn connect_and_verify_loopback_socket_with_hook<'hook>(
    host: &str,
    port: u16,
    expected_instance_id: &str,
    timeout: Duration,
    stop: Option<&AtomicBool>,
    on_connected: Option<&mut (dyn FnMut(&TcpStream) -> bool + 'hook)>,
) -> Result<BufReader<TcpStream>> {
    let expected = expected_instance_id.trim();
    if expected.is_empty() || expected.contains(['\r', '\n']) {
        bail!("expected API instance ID is empty or invalid");
    }
    if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(std::io::Error::new(
            ErrorKind::ConnectionAborted,
            "loopback /healthz verification cancelled during shutdown",
        )
        .into());
    }
    let probe_timeout = timeout.min(Duration::from_secs(5));
    let deadline = Instant::now() + probe_timeout;
    let stream = connect_loopback_tcp_cancellable(host, port, deadline, stop)?;
    let _ = stream.set_nodelay(true);
    if let Some(hook) = on_connected {
        if !hook(&stream) {
            return Err(std::io::Error::new(
                ErrorKind::ConnectionAborted,
                "loopback /healthz verification cancelled during shutdown",
            )
            .into());
        }
    }

    let mut reader = BufReader::new(stream);
    let host_header = format_http_host_header(host, port);
    let health_req = format!(
        "GET /healthz HTTP/1.1\r\nHost: {host_header}\r\nAccept: application/json\r\nConnection: keep-alive\r\n\r\n"
    );
    if let Some(stop_flag) = stop {
        write_all_loopback_cancellable(
            reader.get_mut(),
            health_req.as_bytes(),
            LoopbackTimeoutMode::FixedDeadline(deadline),
            stop_flag,
        )
        .context("failed to write unauthenticated loopback /healthz probe")?;
    } else {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "timed out before writing unauthenticated loopback /healthz probe",
            )
            .into());
        }
        let _ = reader.get_mut().set_write_timeout(Some(remaining));
        reader
            .get_mut()
            .write_all(health_req.as_bytes())
            .context("failed to write unauthenticated loopback /healthz probe")?;
        reader.get_mut().flush()?;
    }

    let health_resp = if let Some(stop_flag) = stop {
        let mut cancellable =
            CancellableLoopbackReader::new_fixed_deadline(&mut reader, stop_flag, deadline);
        read_http_response_from_reader(&mut cancellable, "GET", MAX_HEALTH_BODY_BYTES)
    } else {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "timed out waiting for loopback /healthz identity response",
            )
            .into());
        }
        let _ = reader.get_mut().set_read_timeout(Some(remaining));
        read_http_response_from_reader(&mut reader, "GET", MAX_HEALTH_BODY_BYTES)
    }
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
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'-' | b'_'
                        | b'.'
                        | b'!'
                        | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'^'
                        | b'`'
                        | b'|'
                        | b'~'
                )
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

struct PreparedLoopbackRequest {
    host: String,
    port: u16,
    method: String,
    expected_instance: String,
    req_bytes: Vec<u8>,
}

fn prepare_loopback_request(
    method: &str,
    url: &str,
    extra_headers: &[(String, String)],
    body: Option<&[u8]>,
    bearer_token: &str,
    expected_instance_id: &str,
) -> Result<PreparedLoopbackRequest> {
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
        .map(normalize_api_auth_host)
        .filter(|h| !h.is_empty() && is_loopback_host(h))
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

    let host_header = format_http_host_header(&host, port);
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

    Ok(PreparedLoopbackRequest {
        host,
        port,
        method,
        expected_instance: expected_instance.to_string(),
        req_bytes,
    })
}

/// Persistent loopback HTTP/1.1 client that confirms `GET /healthz` matches
/// `expected_instance_id` on EVERY newly opened direct TCP socket (zero proxy,
/// zero redirects) BEFORE transmitting `Authorization: Bearer`.
pub struct VerifiedLoopbackHttpClient {
    pool: Mutex<Vec<VerifiedLoopbackConn>>,
}

impl Default for VerifiedLoopbackHttpClient {
    fn default() -> Self {
        Self::new()
    }
}

impl VerifiedLoopbackHttpClient {
    pub fn new() -> Self {
        Self {
            pool: Mutex::new(Vec::new()),
        }
    }

    pub fn clear_idle(&self) {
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
    pub fn send(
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
    pub fn send_with_redirect_policy(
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
        let mut captured: Option<VerifiedApiResponse> = None;
        self.send_streaming_with_redirect_policy(
            method,
            url,
            extra_headers,
            body,
            bearer_token,
            expected_instance_id,
            timeout,
            allow_safe_relative_redirects,
            |status, headers, known_len, body_reader| {
                if let Some(len) = known_len {
                    if len > max_response_bytes as u64 {
                        bail!("HTTP response body exceeds {max_response_bytes}-byte limit");
                    }
                }
                let mut resp_body = Vec::new();
                body_reader
                    .take((max_response_bytes + 1) as u64)
                    .read_to_end(&mut resp_body)
                    .context("failed to read authenticated loopback API response body")?;
                if resp_body.len() > max_response_bytes {
                    bail!("HTTP response body exceeds {max_response_bytes}-byte limit");
                }
                if let Some(expected_len) = known_len {
                    if resp_body.len() as u64 != expected_len {
                        bail!(
                            "HTTP response body truncated (expected {expected_len} bytes, got {})",
                            resp_body.len()
                        );
                    }
                }
                captured = Some(VerifiedApiResponse {
                    status,
                    headers: headers.to_vec(),
                    body: resp_body,
                });
                Ok(())
            },
        )?;
        captured.context("loopback API response missing")
    }

    /// Execute an authenticated loopback HTTP/1.1 request and stream its body
    /// directly to `on_response` without buffering the payload in memory.
    ///
    /// `on_response` is called AT MOST ONCE, strictly after `/healthz` identity
    /// verification, status/redirect validation, and `x-fullmag-api-instance`
    /// confirmation.
    #[allow(clippy::too_many_arguments)]
    pub fn send_streaming_with_redirect_policy<F>(
        &self,
        method: &str,
        url: &str,
        extra_headers: &[(String, String)],
        body: Option<&[u8]>,
        bearer_token: &str,
        expected_instance_id: &str,
        timeout: Duration,
        allow_safe_relative_redirects: bool,
        on_response: F,
    ) -> Result<()>
    where
        F: FnOnce(u16, &[(String, String)], Option<u64>, &mut dyn Read) -> Result<()>,
    {
        self.send_streaming_with_redirect_policy_cancellable(
            method,
            url,
            extra_headers,
            body,
            bearer_token,
            expected_instance_id,
            timeout,
            allow_safe_relative_redirects,
            None,
            on_response,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn send_streaming_with_redirect_policy_cancellable<F>(
        &self,
        method: &str,
        url: &str,
        extra_headers: &[(String, String)],
        body: Option<&[u8]>,
        bearer_token: &str,
        expected_instance_id: &str,
        timeout: Duration,
        allow_safe_relative_redirects: bool,
        stop: Option<&AtomicBool>,
        on_response: F,
    ) -> Result<()>
    where
        F: FnOnce(u16, &[(String, String)], Option<u64>, &mut dyn Read) -> Result<()>,
    {
        self.send_streaming_with_redirect_policy_cancellable_with_hook(
            method,
            url,
            extra_headers,
            body,
            bearer_token,
            expected_instance_id,
            timeout,
            allow_safe_relative_redirects,
            stop,
            None,
            on_response,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send_streaming_with_redirect_policy_cancellable_with_hook<'hook, F>(
        &self,
        method: &str,
        url: &str,
        extra_headers: &[(String, String)],
        body: Option<&[u8]>,
        bearer_token: &str,
        expected_instance_id: &str,
        timeout: Duration,
        allow_safe_relative_redirects: bool,
        stop: Option<&AtomicBool>,
        mut on_socket: Option<&mut (dyn FnMut(&TcpStream) -> bool + 'hook)>,
        on_response: F,
    ) -> Result<()>
    where
        F: FnOnce(u16, &[(String, String)], Option<u64>, &mut dyn Read) -> Result<()>,
    {
        let prepared = prepare_loopback_request(
            method,
            url,
            extra_headers,
            body,
            bearer_token,
            expected_instance_id,
        )?;
        let safe_retry = is_safe_retryable_method(&prepared.method);

        for attempt in 0..2 {
            if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                bail!("loopback API request cancelled during shutdown");
            }
            let (mut conn, was_reused) = if attempt == 0 {
                if let Some(idle) =
                    self.checkout_idle(&prepared.host, prepared.port, &prepared.expected_instance)
                {
                    if let Some(hook) = on_socket.as_deref_mut() {
                        if !hook(idle.reader.get_ref()) {
                            bail!("loopback API request cancelled during shutdown");
                        }
                    }
                    (idle, true)
                } else {
                    let reader = connect_and_verify_loopback_socket_with_hook(
                        &prepared.host,
                        prepared.port,
                        &prepared.expected_instance,
                        timeout,
                        stop,
                        on_socket.as_deref_mut(),
                    )?;
                    (
                        VerifiedLoopbackConn {
                            reader,
                            host: prepared.host.clone(),
                            port: prepared.port,
                            expected_instance_id: prepared.expected_instance.clone(),
                        },
                        false,
                    )
                }
            } else {
                let reader = connect_and_verify_loopback_socket_with_hook(
                    &prepared.host,
                    prepared.port,
                    &prepared.expected_instance,
                    timeout,
                    stop,
                    on_socket.as_deref_mut(),
                )?;
                (
                    VerifiedLoopbackConn {
                        reader,
                        host: prepared.host.clone(),
                        port: prepared.port,
                        expected_instance_id: prepared.expected_instance.clone(),
                    },
                    false,
                )
            };

            let write_res = if let Some(stop_flag) = stop {
                write_all_loopback_cancellable(
                    conn.reader.get_mut(),
                    &prepared.req_bytes,
                    LoopbackTimeoutMode::RenewableIdle {
                        idle_timeout: timeout,
                        last_progress: Instant::now(),
                    },
                    stop_flag,
                )
            } else {
                let _ = conn.reader.get_mut().set_read_timeout(Some(timeout));
                let _ = conn.reader.get_mut().set_write_timeout(Some(timeout));
                conn.reader
                    .get_mut()
                    .write_all(&prepared.req_bytes)
                    .and_then(|()| conn.reader.get_mut().flush())
            };
            if let Err(err) = write_res {
                if was_reused
                    && safe_retry
                    && is_connection_closed_io_kind(err.kind())
                    && !stop.is_some_and(|flag| flag.load(Ordering::Acquire))
                {
                    continue;
                }
                return Err(err).context("failed to write authenticated loopback API request");
            }

            let head_result = if let Some(stop_flag) = stop {
                let mut cancellable =
                    CancellableLoopbackReader::new(&mut conn.reader, stop_flag, timeout);
                read_http_response_head_from_reader(&mut cancellable, &prepared.method)
            } else {
                read_http_response_head_from_reader(&mut conn.reader, &prepared.method)
            };

            let head = match head_result {
                Ok(head) => head,
                Err(err) => {
                    // Retry a reused keep-alive socket ONLY for safe read methods
                    // (`GET`, `HEAD`, `OPTIONS`) on pre-header connection-closed errors.
                    // Never replay mutating requests (`POST`, `PUT`, `PATCH`, `DELETE`),
                    // and never retry on `TimedOut`, `WouldBlock`, or parse errors.
                    if was_reused
                        && safe_retry
                        && err.downcast_ref::<PreHeaderConnectionClosed>().is_some()
                        && !stop.is_some_and(|flag| flag.load(Ordering::Acquire))
                    {
                        continue;
                    }
                    return Err(err).context("failed to read authenticated loopback API response");
                }
            };

            validate_non_followed_redirect_status(
                head.status_code,
                &head.headers,
                allow_safe_relative_redirects,
            )?;
            if let Some(observed_instance) =
                optional_single_header(&head.headers, "x-fullmag-api-instance")?
            {
                if observed_instance != prepared.expected_instance {
                    bail!(
                        "loopback API response x-fullmag-api-instance '{observed_instance}' differs from verified '{}'",
                        prepared.expected_instance
                    );
                }
            }

            let keep_alive_clean = match head.framing {
                HttpBodyFraming::NoBody => {
                    let known_head_len = if prepared.method.eq_ignore_ascii_case("HEAD") {
                        optional_single_header(&head.headers, "content-length")?
                            .and_then(|v| v.parse::<u64>().ok())
                    } else {
                        None
                    };
                    let mut empty = std::io::empty();
                    on_response(head.status_code, &head.headers, known_head_len, &mut empty)?;
                    !head.will_close
                }
                HttpBodyFraming::ContentLength(content_len) => {
                    if let Some(stop_flag) = stop {
                        let cancellable =
                            CancellableLoopbackReader::new(&mut conn.reader, stop_flag, timeout);
                        let mut limited = cancellable.take(content_len);
                        on_response(
                            head.status_code,
                            &head.headers,
                            Some(content_len),
                            &mut limited,
                        )?;
                        !head.will_close && limited.limit() == 0
                    } else {
                        let mut limited = (&mut conn.reader).take(content_len);
                        on_response(
                            head.status_code,
                            &head.headers,
                            Some(content_len),
                            &mut limited,
                        )?;
                        !head.will_close && limited.limit() == 0
                    }
                }
                HttpBodyFraming::Chunked => {
                    if let Some(stop_flag) = stop {
                        let mut cancellable =
                            CancellableLoopbackReader::new(&mut conn.reader, stop_flag, timeout);
                        let mut chunked = ChunkedBodyReader::new(&mut cancellable);
                        on_response(head.status_code, &head.headers, None, &mut chunked)?;
                        !head.will_close && chunked.finished_cleanly()
                    } else {
                        let mut chunked = ChunkedBodyReader::new(&mut conn.reader);
                        on_response(head.status_code, &head.headers, None, &mut chunked)?;
                        !head.will_close && chunked.finished_cleanly()
                    }
                }
                HttpBodyFraming::CloseDelimited => {
                    if let Some(stop_flag) = stop {
                        let mut cancellable =
                            CancellableLoopbackReader::new(&mut conn.reader, stop_flag, timeout);
                        on_response(head.status_code, &head.headers, None, &mut cancellable)?;
                    } else {
                        on_response(head.status_code, &head.headers, None, &mut conn.reader)?;
                    }
                    false
                }
            };

            if keep_alive_clean
                && conn.reader.buffer().is_empty()
                && !stop.is_some_and(|flag| flag.load(Ordering::Acquire))
            {
                self.checkin_idle(conn);
            }
            return Ok(());
        }

        bail!("loopback API request failed after reconnecting and re-verifying /healthz")
    }
}

pub fn shared_verified_loopback_http_client() -> &'static VerifiedLoopbackHttpClient {
    static CLIENT: OnceLock<VerifiedLoopbackHttpClient> = OnceLock::new();
    CLIENT.get_or_init(VerifiedLoopbackHttpClient::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn connect_and_verify_loopback_socket_cancellable_aborts_on_stop_without_waiting_for_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock stalled /healthz");
        let port = listener.local_addr().unwrap().port();
        let healthz_seen = Arc::new(AtomicBool::new(false));
        let srv_stop = Arc::new(AtomicBool::new(false));

        let healthz_seen_srv = Arc::clone(&healthz_seen);
        let srv_stop_thread = Arc::clone(&srv_stop);
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept /healthz client");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(
                req.starts_with("GET /healthz HTTP/1.1"),
                "expected unauthenticated /healthz probe, got: {req}"
            );
            assert!(
                !req.to_ascii_lowercase().contains("authorization:"),
                "must never transmit Authorization during /healthz probe"
            );
            healthz_seen_srv.store(true, Ordering::Release);
            let hold_until = Instant::now() + Duration::from_secs(10);
            while !srv_stop_thread.load(Ordering::Acquire) && Instant::now() < hold_until {
                thread::sleep(Duration::from_millis(20));
            }
        });

        let stop = Arc::new(AtomicBool::new(false));
        let stop_trigger = Arc::clone(&stop);
        let healthz_seen_wait = Arc::clone(&healthz_seen);
        let trigger = thread::spawn(move || {
            let wait_until = Instant::now() + Duration::from_secs(2);
            while !healthz_seen_wait.load(Ordering::Acquire) && Instant::now() < wait_until {
                thread::sleep(Duration::from_millis(10));
            }
            assert!(
                healthz_seen_wait.load(Ordering::Acquire),
                "server should have received /healthz probe before stop"
            );
            stop_trigger.store(true, Ordering::Release);
        });

        let started = Instant::now();
        let err = connect_and_verify_loopback_socket_cancellable(
            "127.0.0.1",
            port,
            "11111111-1111-4111-8111-111111111111",
            Duration::from_secs(5),
            Some(&stop),
        )
        .expect_err("stalled /healthz probe must cancel when stop flag fires");
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_secs(1),
            "cancellable /healthz probe took too long to abort on stop: {elapsed:?} (err={err:#})"
        );
        assert!(
            err.chain().any(|cause| {
                cause
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io_err| io_err.kind() == ErrorKind::ConnectionAborted)
            }),
            "expected ConnectionAborted cancellation error, got: {err:#}"
        );

        trigger.join().unwrap();
        srv_stop.store(true, Ordering::Release);
        server.join().unwrap();
    }
}
