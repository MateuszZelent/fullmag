//! Native service discovery and authenticated terminal lifecycle observation.
//! Failed observation never starts a service or proves a safe workspace restart.
use anyhow::{bail, Context, Result};
use crate::process_environment::remove_local_compute_operator_token;
use fullmag_session::{
    repository_path::checked_path,
    runtime_service::{
        validate_descriptor, RuntimeServiceConfig, RuntimeServiceContainerRecoveryReceipt,
        container_recovery_proof::RuntimeServiceContainerRecoveryProof,
        RuntimeServiceContainerRecoveryRequest, RuntimeServiceLaunchGuard,
        RuntimeServiceOwnerDescriptor, RuntimeServiceRecoveryReceipt,
        RuntimeServiceRecoveryRequest, RuntimeServiceState,
        RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH,
    },
};
use serde::Deserialize;
use std::{
    fmt,
    io::{BufRead, BufReader, Read, Write},
    net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_RESPONSE: usize = 256 * 1024;
const MAX_API_HEADER_BYTES: usize = 64 * 1024;
const MAX_API_HEALTH_BODY_BYTES: usize = 64 * 1024;
const MAX_API_OPENAPI_BODY_BYTES: usize = 4 * 1024 * 1024;

/// Raw HTTP response returned by a caller-provided verified TLS transport.
#[derive(Debug, Clone)]
pub struct ApiHttpResponse {
    pub status_code: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Caller-provided verified TLS transport for HTTPS API targets.
pub trait ApiHttpsTransport: Send + Sync {
    fn get_openapi(&self, target: &ApiConnectionTarget) -> Result<ApiHttpResponse>;
}

/// Verified API endpoint, transport, expected instance, and optional bearer token.
#[derive(Clone)]
pub struct ApiConnectionTarget {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub expected_instance_id: Option<String>,
    pub bearer_token: Option<String>,
    https_transport: Option<Arc<dyn ApiHttpsTransport>>,
}

impl PartialEq for ApiConnectionTarget {
    fn eq(&self, other: &Self) -> bool {
        self.scheme == other.scheme
            && self.host == other.host
            && self.port == other.port
            && self.expected_instance_id == other.expected_instance_id
            && self.bearer_token == other.bearer_token
    }
}

impl Eq for ApiConnectionTarget {}

impl fmt::Debug for ApiConnectionTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiConnectionTarget")
            .field("scheme", &self.scheme)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("expected_instance_id", &self.expected_instance_id)
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "<redacted>"),
            )
            .field("has_https_transport", &self.https_transport.is_some())
            .finish()
    }
}

impl ApiConnectionTarget {
    pub fn loopback_http(port: u16) -> Self {
        Self::new("http", "127.0.0.1", port)
    }

    pub fn new(scheme: impl Into<String>, host: impl Into<String>, port: u16) -> Self {
        Self {
            scheme: scheme.into().trim().to_ascii_lowercase(),
            host: host.into().trim().to_string(),
            port,
            expected_instance_id: None,
            bearer_token: None,
            https_transport: None,
        }
    }

    pub fn with_expected_instance_id(mut self, expected_instance_id: Option<String>) -> Self {
        self.expected_instance_id = expected_instance_id;
        self
    }

    pub fn with_bearer_token(mut self, bearer_token: Option<String>) -> Self {
        self.bearer_token = bearer_token;
        self
    }

    pub fn with_https_transport(mut self, transport: Arc<dyn ApiHttpsTransport>) -> Self {
        self.https_transport = Some(transport);
        self
    }

    pub fn has_https_transport(&self) -> bool {
        self.https_transport.is_some()
    }

    pub fn is_https(&self) -> bool {
        self.scheme.eq_ignore_ascii_case("https")
    }

    pub fn is_loopback(&self) -> bool {
        is_loopback_host(&self.host)
    }

    pub fn base_url(&self) -> String {
        let host = self.host.trim();
        let formatted_host = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        format!("{}://{}:{}", self.scheme.trim().to_ascii_lowercase(), formatted_host, self.port)
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    let normalized = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    normalized == "localhost"
        || normalized
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Pin an operator-selected application configuration and initialize its host
/// ledger. This does not launch a service or qualify hardware enforcement.
pub fn initialize_host_application(
    configuration_path: &Path,
    expected_configuration_sha256: &str,
    application_state_root: &Path,
) -> Result<serde_json::Value> {
    if expected_configuration_sha256.len() != 64
        || !expected_configuration_sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        bail!("host initialization requires a lowercase canonical configuration SHA-256");
    }
    let candidate = RuntimeServiceConfig::read(configuration_path)?;
    let configuration_sha256 =
        fullmag_session::canonical_json_sha256(&serde_json::to_value(&candidate)?);
    if configuration_sha256 != expected_configuration_sha256 {
        bail!("host initialization configuration digest differs from the operator pin");
    }
    let store = fullmag_session::SessionStore::open_existing(&candidate.store_root)?;
    let config = RuntimeServiceConfig::initialize_host_application(
        &store,
        &candidate,
        application_state_root,
    )?;
    let host = config
        .host_execution
        .as_ref()
        .context("initialized application configuration has no host binding")?;
    Ok(serde_json::json!({
        "schema_version": "runtime_host_initialization.v1",
        "status": "configuration_and_ledger_ready",
        "configuration_sha256": configuration_sha256,
        "store_id": fullmag_session::host_resource_ledger::HostResourceLedger::store_id(store.root())?,
        "target_id": config.target_id,
        "host_id": host.policy.host_id,
        "policy_revision": host.policy.revision,
        "owner_epoch": host.policy.owner_epoch,
        "topology_sha256": host.policy.topology_sha256,
        "execution_available": false,
    }))
}

/// Execute the explicitly authorized recovery of one pinned unknown runtime
/// owner. The request bytes are hashed before parsing and reread unchanged;
/// no automatic service start or PID/age takeover is possible here.
pub fn recover_unknown_empty(
    configuration_path: &Path,
    request_path: &Path,
    expected_request_sha256: &str,
) -> Result<RuntimeServiceRecoveryReceipt> {
    if expected_request_sha256.len() != 64
        || !expected_request_sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        bail!("service recovery requires a lowercase request SHA-256");
    }
    let (candidate, configuration_sha256, configuration_bytes) =
        read_stable_recovery_configuration(configuration_path)?;
    let (request, request_sha256) = read_recovery_request(request_path)?;
    if request_sha256 != expected_request_sha256 {
        bail!("service recovery request differs from the operator SHA-256 pin");
    }
    if request.config_sha256 != configuration_sha256 {
        bail!("service recovery configuration differs from the request pin");
    }
    let (stable_candidate, stable_configuration_sha256, stable_configuration_bytes) =
        read_stable_recovery_configuration(configuration_path)?;
    if stable_configuration_sha256 != configuration_sha256
        || stable_candidate != candidate
        || stable_configuration_bytes != configuration_bytes
    {
        bail!("service recovery configuration changed during admission");
    }
    let (stable_request, stable_request_sha256) = read_recovery_request(request_path)?;
    if stable_request_sha256 != request_sha256 || stable_request != request {
        bail!("service recovery request changed during admission");
    }
    let store = fullmag_session::SessionStore::open_existing(candidate.store_root.clone())?;
    let executor = fullmag_build_info::identity();
    fullmag_session::runtime_service::RuntimeServiceConfig::recover_unknown_empty(
        &store,
        &candidate,
        &configuration_bytes,
        &request,
        &request_sha256,
        executor.git_commit,
        executor.source_snapshot_sha256,
    )
}

/// Read-only producer of a recovery evidence pin, using the same native gates
/// that recovery will revalidate. No owner state or lease is changed.
pub fn inspect_terminal_run_evidence(
    configuration_path: &Path,
    expected_configuration_sha256: &str,
    run_id: &str,
) -> Result<String> {
    if expected_configuration_sha256.len() != 64
        || !expected_configuration_sha256.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        bail!("terminal evidence requires a lowercase configuration SHA-256");
    }
    let (bytes, digest) = read_stable_container_recovery_document(
        configuration_path, 64 * 1024, "terminal evidence configuration",
    )?;
    if digest != expected_configuration_sha256 {
        bail!("terminal evidence configuration differs from its raw-byte pin");
    }
    let config: RuntimeServiceConfig = serde_json::from_slice(&bytes)
        .context("parse terminal evidence configuration")?;
    let store = fullmag_session::SessionStore::open_existing(config.store_root.clone())?;
    config.inspect_terminal_run_evidence(&store, run_id)
}

/// Read-only v4 held-manual evidence. The old terminal evidence command is
/// deliberately unchanged and continues to reject nonterminal tasks.
pub fn inspect_held_manual_run_evidence(
    configuration_path: &Path,
    expected_configuration_sha256: &str,
    run_id: &str,
) -> Result<String> {
    if expected_configuration_sha256.len() != 64
        || !expected_configuration_sha256.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        bail!("held manual evidence requires a lowercase configuration SHA-256");
    }
    let (bytes, digest) = read_stable_container_recovery_document(
        configuration_path, 64 * 1024, "held manual evidence configuration",
    )?;
    if digest != expected_configuration_sha256 {
        bail!("held manual evidence configuration differs from its raw-byte pin");
    }
    let config: RuntimeServiceConfig = serde_json::from_slice(&bytes)
        .context("parse held manual evidence configuration")?;
    let store = fullmag_session::SessionStore::open_existing(config.store_root.clone())?;
    config.inspect_held_manual_run_evidence(&store, run_id)
}

/// Execute the explicitly authorized recovery of one pinned stopped Docker
/// namespace. The request and teardown attestation are read through bounded
/// regular-file guards, reread unchanged, and passed to the native recovery
/// method without starting an API or retrying Solve.
pub fn recover_container_empty(
    configuration_path: &Path,
    request_path: &Path,
    expected_request_sha256: &str,
    attestation_path: &Path,
    expected_attestation_sha256: &str,
) -> Result<RuntimeServiceContainerRecoveryReceipt> {
    let a = load_container_recovery_admission(configuration_path, request_path, expected_request_sha256, attestation_path, expected_attestation_sha256)?;
    let executor = fullmag_build_info::identity();
    RuntimeServiceConfig::recover_container_with_proof(&a.store, &a.candidate, &a.configuration_bytes, &a.request,
        &a.request_sha256, &a.attestation, executor.git_commit, executor.source_snapshot_sha256)
}

pub fn preview_container_recovery(
    configuration_path: &Path,
    request_path: &Path,
    expected_request_sha256: &str,
    attestation_path: &Path,
    expected_attestation_sha256: &str,
) -> Result<serde_json::Value> {
    let a = load_container_recovery_admission(configuration_path, request_path, expected_request_sha256, attestation_path, expected_attestation_sha256)?;
    let executor = fullmag_build_info::identity();
    RuntimeServiceConfig::preview_container_with_proof(&a.store, &a.candidate, &a.configuration_bytes, &a.request,
        &a.request_sha256, &a.attestation, executor.git_commit, executor.source_snapshot_sha256)
}

struct ContainerRecoveryAdmission {
    store: fullmag_session::SessionStore,
    candidate: RuntimeServiceConfig,
    configuration_bytes: Vec<u8>,
    request: RuntimeServiceContainerRecoveryRequest,
    request_sha256: String,
    attestation: RuntimeServiceContainerRecoveryProof,
}

fn load_container_recovery_admission(
    configuration_path: &Path,
    request_path: &Path,
    expected_request_sha256: &str,
    attestation_path: &Path,
    expected_attestation_sha256: &str,
) -> Result<ContainerRecoveryAdmission> {
    if expected_request_sha256.len() != 64
        || !expected_request_sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        bail!("container recovery requires a lowercase request SHA-256");
    }
    if expected_attestation_sha256.len() != 64
        || !expected_attestation_sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        bail!("container recovery requires a lowercase attestation SHA-256");
    }
    let (configuration_bytes, configuration_sha256) =
        read_stable_container_recovery_document(
            configuration_path,
            64 * 1024,
            "container recovery configuration",
        )?;
    let (request_bytes, request_sha256) = read_stable_container_recovery_document(
        request_path,
        256 * 1024,
        "container recovery request",
    )?;
    let (attestation_bytes, _) = read_stable_container_recovery_document(
        attestation_path,
        256 * 1024,
        "container recovery attestation",
    )?;
    if request_sha256 != expected_request_sha256 {
        bail!("container recovery request differs from the operator SHA-256 pin");
    }
    let candidate: RuntimeServiceConfig = serde_json::from_slice(&configuration_bytes)
        .context("parse container recovery configuration")?;
    candidate.validate()?;
    let request: RuntimeServiceContainerRecoveryRequest =
        serde_json::from_slice(&request_bytes).context("parse container recovery request")?;
    request.validate()?;
    if request.config_sha256 != configuration_sha256 {
        bail!("container recovery configuration differs from the request pin");
    }
    let attestation: RuntimeServiceContainerRecoveryProof =
        serde_json::from_slice(&attestation_bytes).context("parse container recovery attestation")?;
    attestation.validate_for_request(&request, &request_sha256)?;
    let attestation_sha256 = attestation.sha256()?;
    if attestation_sha256 != expected_attestation_sha256 {
        bail!("container recovery attestation differs from the operator SHA-256 pin");
    }

    let (stable_configuration_bytes, stable_configuration_sha256) =
        read_stable_container_recovery_document(
            configuration_path,
            64 * 1024,
            "container recovery configuration",
        )?;
    let (stable_request_bytes, stable_request_sha256) = read_stable_container_recovery_document(
        request_path,
        256 * 1024,
        "container recovery request",
    )?;
    let (stable_attestation_bytes, _) = read_stable_container_recovery_document(
        attestation_path,
        256 * 1024,
        "container recovery attestation",
    )?;
    if stable_configuration_bytes != configuration_bytes
        || stable_configuration_sha256 != configuration_sha256
        || stable_request_bytes != request_bytes
        || stable_request_sha256 != request_sha256
        || stable_attestation_bytes != attestation_bytes
    {
        bail!("container recovery authorization changed during admission");
    }

    let store = fullmag_session::SessionStore::open_existing(candidate.store_root.clone())?;
    Ok(ContainerRecoveryAdmission { store, candidate, configuration_bytes, request, request_sha256, attestation })
}

fn read_stable_container_recovery_document(
    path: &Path,
    maximum_bytes: usize,
    label: &str,
) -> Result<(Vec<u8>, String)> {
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        bail!("{label} path must be absolute without parent traversal");
    }
    let parent = path.parent().context("container recovery document has no parent")?;
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .context("container recovery document name is not UTF-8")?;
    let first = fullmag_session::repository_path::read_bounded_regular_file(
        parent,
        name,
        maximum_bytes,
    )
    .with_context(|| format!("read {label}"))?;
    let second = fullmag_session::repository_path::read_bounded_regular_file(
        parent,
        name,
        maximum_bytes,
    )
    .with_context(|| format!("re-read {label}"))?;
    if first != second {
        bail!("{label} changed during admission");
    }
    Ok((first.clone(), fullmag_session::hex_sha256(&first)))
}

fn read_recovery_request(
    request_path: &Path,
) -> Result<(RuntimeServiceRecoveryRequest, String)> {
    if !request_path.is_absolute()
        || request_path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        bail!("service recovery request path must be absolute without parent traversal");
    }
    let parent = request_path
        .parent()
        .context("service recovery request has no parent")?;
    let name = request_path
        .file_name()
        .and_then(|value| value.to_str())
        .context("service recovery request name is not UTF-8")?;
    let first = fullmag_session::repository_path::read_bounded_regular_file(
        parent,
        name,
        256 * 1024,
    )?;
    let second = fullmag_session::repository_path::read_bounded_regular_file(
        parent,
        name,
        256 * 1024,
    )?;
    if first != second {
        bail!("service recovery request changed during admission");
    }
    let digest = fullmag_session::hex_sha256(&first);
    let request: RuntimeServiceRecoveryRequest = serde_json::from_slice(&first)
        .context("parse service recovery request")?;
    request.validate()?;
    Ok((request, digest))
}

fn read_stable_recovery_configuration(
    configuration_path: &Path,
) -> Result<(RuntimeServiceConfig, String, Vec<u8>)> {
    if !configuration_path.is_absolute()
        || configuration_path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        bail!("service recovery configuration path must be absolute without parent traversal");
    }
    let parent = configuration_path
        .parent()
        .context("service recovery configuration has no parent")?;
    let name = configuration_path
        .file_name()
        .and_then(|value| value.to_str())
        .context("service recovery configuration name is not UTF-8")?;
    let first = fullmag_session::repository_path::read_bounded_regular_file(parent, name, 65536)
        .context("read service recovery configuration")?;
    let second =
        fullmag_session::repository_path::read_bounded_regular_file(parent, name, 65536)
            .context("re-read service recovery configuration")?;
    if first != second {
        bail!("service recovery configuration changed during admission");
    }
    let candidate: RuntimeServiceConfig =
        serde_json::from_slice(&first).context("parse service recovery configuration")?;
    candidate.validate()?;
    Ok((candidate, fullmag_session::hex_sha256(&first), first))
}

struct RawHttpResponse {
    status_code: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    will_close: bool,
}

fn validate_canonical_nonzero_uuid(value: &str, label: &str) -> Result<String> {
    let trimmed = value.trim();
    let parsed = uuid::Uuid::parse_str(trimmed).with_context(|| format!("invalid {label}"))?;
    if parsed.is_nil() || parsed.to_string() != trimmed {
        bail!("{label} must be a canonical nonzero UUID");
    }
    Ok(trimmed.to_owned())
}

fn format_http_host_header(host: &str, port: u16) -> String {
    let trimmed = host.trim();
    if trimmed.contains(':') && !trimmed.starts_with('[') {
        format!("[{trimmed}]:{port}")
    } else {
        format!("{trimmed}:{port}")
    }
}

fn parse_header_lines(headers_raw: &str) -> Vec<(String, String)> {
    headers_raw
        .lines()
        .skip(1)
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            let name = name.trim();
            if name.is_empty() {
                return None;
            }
            Some((name.to_string(), value.trim().to_string()))
        })
        .collect()
}

fn optional_single_header<'a>(headers: &'a [(String, String)], name: &str) -> Result<Option<&'a str>> {
    let values: Vec<&str> = headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
        .collect();
    match values.as_slice() {
        [] => Ok(None),
        [single] if !single.is_empty() => Ok(Some(*single)),
        _ => bail!("API header {name} is missing, empty, or ambiguous"),
    }
}

fn require_single_api_instance_from_headers(headers: &[(String, String)]) -> Result<String> {
    let Some(value) = optional_single_header(headers, "x-fullmag-api-instance")? else {
        bail!("API instance identity missing or ambiguous");
    };
    validate_canonical_nonzero_uuid(value, "API instance identity")
}

fn read_http_response_bounded(
    reader: &mut BufReader<&mut TcpStream>,
    deadline: Instant,
    max_body_bytes: usize,
) -> Result<RawHttpResponse> {
    let mut header_buf = Vec::new();
    let mut line = Vec::new();
    loop {
        reader.get_mut().set_read_timeout(Some(remaining(deadline)?))?;
        line.clear();
        let n = reader.read_until(b'\n', &mut line)?;
        if n == 0 {
            bail!("API connection closed while reading HTTP headers");
        }
        header_buf.extend_from_slice(&line);
        if header_buf.len() > MAX_API_HEADER_BYTES {
            bail!("API HTTP response headers exceed budget");
        }
        if header_buf.ends_with(b"\r\n\r\n") || header_buf.ends_with(b"\n\n") {
            break;
        }
    }
    let headers_raw = std::str::from_utf8(&header_buf).context("API HTTP headers are not UTF-8")?;
    let first_line = headers_raw
        .lines()
        .next()
        .context("API HTTP status line missing")?;
    let mut parts = first_line.split_whitespace();
    let version = parts.next().context("API HTTP version missing")?;
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        bail!("API returned unsupported HTTP version '{version}'");
    }
    let status_code = parts
        .next()
        .context("API HTTP status code missing")?
        .parse::<u16>()
        .context("API HTTP status code is invalid")?;
    let headers = parse_header_lines(headers_raw);

    let connection_tokens: Vec<String> = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("connection"))
        .flat_map(|(_, v)| v.split(',').map(|t| t.trim().to_ascii_lowercase()))
        .collect();
    let mut will_close = if version == "HTTP/1.0" {
        !connection_tokens.iter().any(|token| token == "keep-alive")
    } else {
        connection_tokens.iter().any(|token| token == "close")
    };

    let is_chunked = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding"))
        .any(|(_, v)| {
            v.split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("chunked"))
        });

    let mut body = Vec::new();
    if is_chunked {
        loop {
            reader.get_mut().set_read_timeout(Some(remaining(deadline)?))?;
            let mut size_line = String::new();
            if reader.read_line(&mut size_line)? == 0 {
                bail!("API chunked response truncated before chunk size");
            }
            let size_hex = size_line
                .split(';')
                .next()
                .context("API chunk size missing")?
                .trim();
            let chunk_size =
                usize::from_str_radix(size_hex, 16).context("API chunk size is invalid")?;
            if chunk_size == 0 {
                loop {
                    reader.get_mut().set_read_timeout(Some(remaining(deadline)?))?;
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
                bail!("API identity response exceeds budget");
            }
            let start = body.len();
            body.resize(start + chunk_size, 0);
            reader.get_mut().set_read_timeout(Some(remaining(deadline)?))?;
            reader.read_exact(&mut body[start..])?;
            let mut crlf = [0u8; 2];
            reader.get_mut().set_read_timeout(Some(remaining(deadline)?))?;
            reader.read_exact(&mut crlf)?;
            if &crlf != b"\r\n" {
                bail!("API chunked response missing CRLF terminator");
            }
        }
    } else if let Some(len_str) = optional_single_header(&headers, "content-length")? {
        let content_len = len_str
            .parse::<usize>()
            .context("API Content-Length is invalid")?;
        if content_len > max_body_bytes {
            bail!("API identity response exceeds budget");
        }
        body.resize(content_len, 0);
        let mut offset = 0;
        while offset < content_len {
            reader.get_mut().set_read_timeout(Some(remaining(deadline)?))?;
            let count = reader.read(&mut body[offset..])?;
            if count == 0 {
                bail!("API connection closed before full Content-Length body was read");
            }
            offset += count;
        }
    } else {
        will_close = true;
        loop {
            reader.get_mut().set_read_timeout(Some(remaining(deadline)?))?;
            let mut bytes = [0u8; 8192];
            let count = reader.read(&mut bytes)?;
            if count == 0 {
                break;
            }
            body.extend_from_slice(&bytes[..count]);
            if body.len() > max_body_bytes {
                bail!("API identity response exceeds budget");
            }
        }
    }

    Ok(RawHttpResponse {
        status_code,
        headers,
        body,
        will_close,
    })
}

fn validate_openapi_response(
    status_code: u16,
    headers: &[(String, String)],
    body: &[u8],
    expected_instance: Option<&str>,
) -> Result<(serde_json::Value, String)> {
    if (300..400).contains(&status_code) {
        bail!("API redirect is not allowed before service attach");
    }
    if status_code != 200 {
        bail!("API OpenAPI endpoint returned HTTP {status_code} before service attach");
    }
    if body.len() > MAX_API_OPENAPI_BODY_BYTES {
        bail!("API identity response exceeds budget");
    }
    if optional_single_header(headers, "x-api-contract-version")? != Some("1.0.0") {
        bail!("API contract version mismatch before service attach");
    }
    let instance = require_single_api_instance_from_headers(headers)?;
    if let Some(expected) = expected_instance {
        if instance != expected {
            bail!("API instance identity differs from expected launcher pin");
        }
    }
    let document: serde_json::Value =
        serde_json::from_slice(body).context("parse API OpenAPI document")?;
    Ok((document, instance))
}

fn resolve_http_socket_addrs(
    host: &str,
    port: u16,
    require_loopback: bool,
) -> Result<Vec<SocketAddr>> {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        if require_loopback && !ip.is_loopback() {
            bail!("refusing to transmit bearer token to non-loopback address '{ip}'");
        }
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let mut addrs: Vec<SocketAddr> = (trimmed, port)
        .to_socket_addrs()
        .with_context(|| format!("failed to resolve API host '{trimmed}'"))?
        .collect();
    if require_loopback {
        addrs.retain(|addr| addr.ip().is_loopback());
        if addrs.is_empty() {
            bail!("API host '{trimmed}' did not resolve to a loopback address");
        }
    }
    // Deduplicate while preferring IPv4 first and retaining IPv6 fallback addresses
    // so `localhost` works against both 127.0.0.1 and IPv6-only [::1] listeners.
    let mut ordered = Vec::with_capacity(addrs.len() + 2);
    for addr in addrs.iter().copied().filter(|addr| addr.is_ipv4()) {
        if !ordered.contains(&addr) {
            ordered.push(addr);
        }
    }
    for addr in addrs.into_iter().filter(|addr| addr.is_ipv6()) {
        if !ordered.contains(&addr) {
            ordered.push(addr);
        }
    }
    if ordered.is_empty() {
        bail!("no socket address resolved for API host '{trimmed}'");
    }
    if trimmed.eq_ignore_ascii_case("localhost") {
        for fallback in [
            SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), port),
            SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), port),
        ] {
            if !ordered.contains(&fallback) {
                ordered.push(fallback);
            }
        }
    }
    Ok(ordered)
}

fn connect_http_socket(
    host: &str,
    port: u16,
    require_loopback: bool,
    deadline: Instant,
) -> Result<TcpStream> {
    let addrs = resolve_http_socket_addrs(host, port, require_loopback)?;
    let total = addrs.len();
    let mut last_error: Option<anyhow::Error> = None;
    for (index, addr) in addrs.into_iter().enumerate() {
        let rem = remaining(deadline)?;
        let attempts_left = (total - index) as u32;
        let attempt_timeout = if attempts_left > 1 {
            (rem / attempts_left).max(Duration::from_millis(250)).min(rem)
        } else {
            rem
        };
        match TcpStream::connect_timeout(&addr, attempt_timeout) {
            Ok(stream) => return Ok(stream),
            Err(error) => {
                last_error = Some(
                    anyhow::Error::new(error)
                        .context(format!("failed to connect to API socket {addr}")),
                );
            }
        }
    }
    Err(last_error
        .unwrap_or_else(|| anyhow::anyhow!("no socket address resolved for API host '{host}'")))
}

/// Fetch and validate `/v2/platform/openapi.json` using the verified endpoint,
/// transport, expected instance, and authentication settings.
pub fn read_api_document_for_target(
    target: &ApiConnectionTarget,
) -> Result<(serde_json::Value, String)> {
    let scheme = target.scheme.trim().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        bail!("unsupported API target scheme '{}'", target.scheme);
    }
    let host = target.host.trim();
    if host.is_empty() || host.contains(['\r', '\n']) {
        bail!("invalid API target host");
    }
    if target.port == 0 {
        bail!("API target port must be nonzero");
    }
    let bearer_token = match target.bearer_token.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.contains(['\r', '\n']) {
                bail!("API bearer token is empty or contains invalid header characters");
            }
            Some(trimmed)
        }
        None => None,
    };
    let expected_instance = match target.expected_instance_id.as_deref() {
        Some(raw) => Some(validate_canonical_nonzero_uuid(
            raw,
            "expected API instance identity",
        )?),
        None => None,
    };

    if scheme == "http" && bearer_token.is_some() && !is_loopback_host(host) {
        bail!(
            "refusing to transmit bearer token over insecure http:// to non-loopback host '{host}'; use https://"
        );
    }

    if scheme == "https" {
        let Some(transport) = target.https_transport.as_ref() else {
            bail!(
                "HTTPS API target {} requires a verified TLS transport",
                target.base_url()
            );
        };
        let response = transport.get_openapi(target)?;
        return validate_openapi_response(
            response.status_code,
            &response.headers,
            &response.body,
            expected_instance.as_deref(),
        );
    }

    let deadline = Instant::now() + Duration::from_secs(5);
    let host_header = format_http_host_header(host, target.port);

    if let Some(token) = bearer_token {
        let Some(expected) = expected_instance.as_deref() else {
            bail!(
                "refusing to transmit bearer token over loopback http:// without a trusted expected API instance ID"
            );
        };
        let mut stream = connect_http_socket(host, target.port, true, deadline)?;

        // 1. Confirm expected API instance via unauthenticated /healthz on a
        //    keep-alive TCP socket before transmitting Authorization: Bearer.
        stream.set_write_timeout(Some(remaining(deadline)?))?;
        let health_req = format!(
            "GET /healthz HTTP/1.1\r\nHost: {host_header}\r\nAccept: application/json\r\nConnection: keep-alive\r\n\r\n"
        );
        stream.write_all(health_req.as_bytes())?;
        let mut reader = BufReader::new(&mut stream);
        let health_resp =
            read_http_response_bounded(&mut reader, deadline, MAX_API_HEALTH_BODY_BYTES)?;
        if (300..400).contains(&health_resp.status_code) {
            bail!("API /healthz redirect is not allowed");
        }
        if health_resp.status_code != 200 {
            bail!(
                "API /healthz identity probe returned HTTP {}",
                health_resp.status_code
            );
        }
        let health_doc: serde_json::Value = serde_json::from_slice(&health_resp.body)
            .context("parse API /healthz identity document")?;
        if health_doc.get("status").and_then(serde_json::Value::as_str) != Some("ok")
            || health_doc.get("service").and_then(serde_json::Value::as_str) != Some("fullmag-api")
        {
            bail!("API /healthz did not confirm fullmag-api identity");
        }
        if let Some(contract) =
            optional_single_header(&health_resp.headers, "x-api-contract-version")?
        {
            if contract != "1.0.0" {
                bail!("API /healthz contract version mismatch");
            }
        }
        let health_instance = require_single_api_instance_from_headers(&health_resp.headers)?;
        if health_instance != expected {
            bail!("API /healthz x-fullmag-api-instance differs from expected launcher instance");
        }
        if health_resp.will_close {
            bail!("API /healthz closed keep-alive connection before OpenAPI probe");
        }

        // 2. Send authenticated OpenAPI request on THAT EXACT SAME live socket.
        reader
            .get_mut()
            .set_write_timeout(Some(remaining(deadline)?))?;
        let openapi_req = format!(
            "GET /v2/platform/openapi.json HTTP/1.1\r\nHost: {host_header}\r\nAccept: application/json\r\nAuthorization: Bearer {token}\r\nx-fullmag-api-instance: {expected}\r\nConnection: close\r\n\r\n"
        );
        reader.get_mut().write_all(openapi_req.as_bytes())?;
        let openapi_resp =
            read_http_response_bounded(&mut reader, deadline, MAX_API_OPENAPI_BODY_BYTES)?;
        return validate_openapi_response(
            openapi_resp.status_code,
            &openapi_resp.headers,
            &openapi_resp.body,
            Some(expected),
        );
    }

    let mut stream = connect_http_socket(host, target.port, false, deadline)?;
    stream.set_write_timeout(Some(remaining(deadline)?))?;
    let instance_line = match expected_instance.as_deref() {
        Some(expected) => format!("x-fullmag-api-instance: {expected}\r\n"),
        None => String::new(),
    };
    let request = format!(
        "GET /v2/platform/openapi.json HTTP/1.1\r\nHost: {host_header}\r\nAccept: application/json\r\n{instance_line}Connection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;
    let mut reader = BufReader::new(&mut stream);
    let response = read_http_response_bounded(&mut reader, deadline, MAX_API_OPENAPI_BODY_BYTES)?;
    validate_openapi_response(
        response.status_code,
        &response.headers,
        &response.body,
        expected_instance.as_deref(),
    )
}

fn read_api_document(port: u16) -> Result<(serde_json::Value, String)> {
    read_api_document_for_target(&ApiConnectionTarget::loopback_http(port))
}

#[cfg(test)]
fn require_api_instance_header(headers: &str) -> Result<String> {
    let parsed = parse_header_lines(headers);
    if parsed.is_empty() {
        // Allow unit tests passing header lines without a status line.
        let synthetic = format!("HTTP/1.1 200 OK\r\n{headers}");
        return require_single_api_instance_from_headers(&parse_header_lines(&synthetic));
    }
    require_single_api_instance_from_headers(&parsed)
}

pub fn verify_api_identity(port: u16) -> Result<String> {
    verify_api_identity_for_target(&ApiConnectionTarget::loopback_http(port))
}

pub fn verify_api_identity_for_target(target: &ApiConnectionTarget) -> Result<String> {
    let (document, instance) = read_api_document_for_target(target)?;
    let local = fullmag_build_info::identity();
    require_api_identity(&document, local.git_commit, local.source_snapshot_sha256)?;
    Ok(instance)
}

/// Returns `true` when an error from `verify_api_identity_for_target` represents
/// a persistent authentication, identity, contract, or build-mismatch failure
/// that should be surfaced directly to the user instead of being silently
/// ignored while waiting for a child process to finish starting up.
pub fn is_persistent_api_auth_or_identity_error(error: &anyhow::Error) -> bool {
    let lower = format!("{error:#}").to_ascii_lowercase();
    lower.contains("returned http 401")
        || lower.contains("returned http 403")
        || lower.contains("differs from expected")
        || lower.contains("refusing to transmit bearer token")
        || lower.contains("contract version mismatch")
        || lower.contains("source/contract mismatch")
        || lower.contains("did not confirm fullmag-api identity")
        || lower.contains("redirect is not allowed")
        || lower.contains("build identity")
        || lower.contains("git commit")
        || lower.contains("source snapshot")
        || lower.contains("missing x-fullmag-api-instance")
        || lower.contains("invalid x-fullmag-api-instance")
}

pub(crate) fn verify_api_identity_for_authoring_target(
    target: &ApiConnectionTarget,
) -> Result<String> {
    let (document, instance) = read_api_document_for_target(target)?;
    let local = fullmag_build_info::identity();
    require_api_identity_for_authoring(
        &document,
        local.git_commit,
        local.source_snapshot_sha256,
        true,
    )?;
    Ok(instance)
}

pub(crate) fn verify_api_store(port: u16, expected: &Path) -> Result<String> {
    verify_api_store_for_target(&ApiConnectionTarget::loopback_http(port), expected)
}

pub(crate) fn verify_api_store_for_target(
    target: &ApiConnectionTarget,
    expected: &Path,
) -> Result<String> {
    verify_api_store_for_target_and_build(
        target,
        expected,
        &crate::development_cold_idle::PinnedApiBuildIdentity::compiled()?,
    )
}

pub(crate) fn verify_api_store_for_build(
    port: u16,
    expected: &Path,
    expected_build: &crate::development_cold_idle::PinnedApiBuildIdentity,
) -> Result<String> {
    verify_api_store_for_target_and_build(
        &ApiConnectionTarget::loopback_http(port),
        expected,
        expected_build,
    )
}

pub(crate) fn verify_api_store_for_target_and_build(
    target: &ApiConnectionTarget,
    expected: &Path,
    expected_build: &crate::development_cold_idle::PinnedApiBuildIdentity,
) -> Result<String> {
    let (document, instance) = read_api_document_for_target(target)?;
    require_api_identity(
        &document,
        expected_build.git_commit(),
        expected_build.source_snapshot_sha256(),
    )?;
    require_api_store_binding(&document, expected)?;
    Ok(instance)
}

fn require_api_store_binding(document: &serde_json::Value, expected: &Path) -> Result<()> {
    let binding = crate::accepted_store::store_binding(expected)
        .context("cannot resolve canonical accepted-store binding")?;
    let remote = &document["x-fullmag-runtime-store-binding"];
    if remote["schema_version"].as_str() != Some("runtime_store_binding.v1")
        || remote["kind"].as_str() != Some("accepted_runs")
        || remote["binding"].as_str() != Some(binding.as_str())
    {
        bail!("API accepted-store binding mismatch; native service attach refused");
    }
    Ok(())
}

fn require_api_identity(document: &serde_json::Value, commit: &str, snapshot: &str) -> Result<()> {
    require_api_identity_for_authoring(document, commit, snapshot, false)
}

fn require_api_identity_for_authoring(
    document: &serde_json::Value,
    commit: &str,
    snapshot: &str,
    allow_unknown_snapshot: bool,
) -> Result<()> {
    let remote_snapshot = document["x-fullmag-build-identity"]["source_snapshot_sha256"].as_str();
    let snapshot_ok = if snapshot == "unknown" {
        allow_unknown_snapshot && remote_snapshot == Some("unknown")
    } else {
        snapshot.len() == 64
            && snapshot.bytes().all(|b| b.is_ascii_hexdigit())
            && remote_snapshot == Some(snapshot)
    };
    if commit.len() != 40
        || !commit.bytes().all(|b| b.is_ascii_hexdigit())
        || document["x-fullmag-build-identity"]["git_commit"].as_str() != Some(commit)
        || !snapshot_ok
        || !document["paths"]
            .as_object()
            .is_some_and(|paths| paths.contains_key("/v2/sessions/current/model/scene"))
    {
        bail!("API source/contract mismatch before native service attach");
    }
    Ok(())
}

/// API process pin and optional service owner observed during application startup.
pub struct ApplicationRuntimeBinding {
    pub api_instance_id: String,
    pub owner: Option<RuntimeServiceOwnerDescriptor>,
}

/// Verified startup input. Preparation does not start or replace any process.
pub struct PreparedApplicationService {
    pub api_instance_id: String,
    pub config: RuntimeServiceConfig,
}

/// Initialize persisted resource offers for an installed native Windows package.
/// This boundary is separate from ensure so authoring launchers can report
/// unavailable computation without treating it as an invalid API instance.
pub fn prepare_packaged_application_service(
    repo_root: &Path,
    state_root: &Path,
    api_port: u16,
) -> Result<PreparedApplicationService> {
    let executable = std::env::current_exe().context("resolve application executable")?;
    require_packaged_installation(&executable, repo_root)?;
    let expected = crate::accepted_store::configured_submit_store_root(repo_root, state_root)
        .context("canonical accepted run storage is not configured; initialization refused")?;
    let api_instance_id = verify_api_store(api_port, &expected)?;
    let config = prepare_application_config(
        &expected,
        std::env::var_os("FULLMAG_RUNTIME_SERVICE_CONFIG"),
    )?;
    if verify_api_store(api_port, &expected)? != api_instance_id {
        bail!("API instance changed during resource initialization; service start refused");
    }
    Ok(PreparedApplicationService {
        api_instance_id,
        config,
    })
}

fn require_packaged_installation(executable: &Path, repo_root: &Path) -> Result<()> {
    let package = crate::python_runtime::packaged_windows_root(executable)
        .context("default resource initialization requires an installed native Windows package")?;
    if std::fs::canonicalize(&package)? != std::fs::canonicalize(repo_root)? {
        bail!("application package differs from API installation; initialization refused");
    }
    Ok(())
}

pub(crate) fn prepare_application_config(
    expected: &Path,
    explicit_path: Option<std::ffi::OsString>,
) -> Result<RuntimeServiceConfig> {
    // An explicit operator configuration always takes precedence over sampling.
    let config = match explicit_path {
        Some(path) => {
            let config = RuntimeServiceConfig::read(&std::path::PathBuf::from(path))?;
            require_application_store(&config.store_root, expected)?;
            crate::retry_store_writer_busy(|| {
                fullmag_session::SessionStore::open(expected.to_path_buf())
            })?;
            config
        }
        None => {
            let store = crate::retry_store_writer_busy(|| {
                fullmag_session::SessionStore::open(expected.to_path_buf())
            })?;
            crate::retry_store_writer_busy(|| {
                RuntimeServiceConfig::for_application(
                    &store,
                    crate::local_resources::APPLICATION_TARGET_ID,
                    || {
                        let capacity =
                            crate::local_resources::LocalCpuCapacity::observe(store.root())?;
                        crate::local_resources::application_service_config(store.root(), capacity)
                    },
                )
            })?
        }
    };
    Ok(config)
}

/// Initialize the canonical accepted store and ensure its explicitly configured service.
/// An absent configuration still verifies the API without inventing resource offers.
pub fn ensure_for_application(
    repo_root: &Path,
    state_root: &Path,
    api_port: u16,
) -> Result<ApplicationRuntimeBinding> {
    let Some(config_path) = std::env::var_os("FULLMAG_RUNTIME_SERVICE_CONFIG") else {
        let (document, api_instance_id) = read_api_document(api_port)?;
        let local = fullmag_build_info::identity();
        require_api_identity(&document, local.git_commit, local.source_snapshot_sha256)?;
        return Ok(ApplicationRuntimeBinding {
            api_instance_id,
            owner: None,
        });
    };
    let expected = crate::accepted_store::configured_submit_store_root(repo_root, state_root)
        .context("canonical accepted run storage is not configured; service start refused")?;
    let api_instance = verify_api_store(api_port, &expected)?;
    let config = prepare_application_config(&expected, Some(config_path))?;
    let owner = ensure_config(config)?;
    // Service startup may be long; recheck the API immediately before returning.
    if verify_api_store(api_port, &expected)? != api_instance {
        bail!("API instance changed during native service startup; attach refused");
    }
    Ok(ApplicationRuntimeBinding {
        api_instance_id: api_instance,
        owner: Some(owner),
    })
}

fn require_application_store(configured_root: &Path, expected: &Path) -> Result<()> {
    let configured = crate::accepted_store::writable_product_state_path(configured_root)
        .context("native service store path has unsupported links or layout")?;
    if configured.as_path() != expected {
        bail!("native service store differs from API accepted run store; start refused");
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusResponse {
    schema_version: String,
    nonce: String,
    owner: RuntimeServiceOwnerDescriptor,
    #[serde(default)]
    configuration: Option<RuntimeServiceConfig>,
}

fn require_ready(
    owner: &RuntimeServiceOwnerDescriptor,
    target: &str,
    commit: &str,
    snapshot: &str,
) -> Result<()> {
    validate_descriptor(owner)?;
    if owner.target_id != target
        || owner.build_commit.as_deref() != Some(commit)
        || owner.build_snapshot.as_deref() != Some(snapshot)
    {
        bail!("native service target/build mismatch; attach refused");
    }
    if owner.state != RuntimeServiceState::Ready {
        bail!("native service is not ready; recovery or lifecycle observation required");
    }
    Ok(())
}

fn validate_response(
    bytes: &[u8],
    nonce: &str,
    expected: &RuntimeServiceOwnerDescriptor,
    target: &str,
    commit: &str,
    snapshot: &str,
    config: Option<&RuntimeServiceConfig>,
) -> Result<RuntimeServiceOwnerDescriptor> {
    let response: StatusResponse =
        serde_json::from_slice(bytes).context("decode native service status")?;
    if response.schema_version != "runtime_service_status.v1" || response.nonce != nonce {
        bail!("native service status version/challenge mismatch");
    }
    require_ready(&response.owner, target, commit, snapshot)?;
    if let Some(config) = config {
        if response.configuration.as_ref() != Some(config) {
            bail!("native service configuration mismatch; attach refused");
        }
    }
    let observed = &response.owner;
    if observed.owner_token != expected.owner_token
        || observed.process_start_token != expected.process_start_token
        || observed.pid != expected.pid
        || observed.host != expected.host
        || observed.control_address != expected.control_address
        || observed.compute_pool_id != expected.compute_pool_id
        || observed.preparation_pool_id != expected.preparation_pool_id
        || observed.compute_pool_generation != expected.compute_pool_generation
        || observed.preparation_pool_generation != expected.preparation_pool_generation
    {
        bail!("native service owner/pool identity changed during discovery");
    }
    Ok(response.owner)
}

fn remaining(deadline: Instant) -> Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .context("native service discovery timed out; outcome unknown, restart refused")
}

pub fn probe(
    store_root: &Path,
    target: &str,
    timeout_seconds: u64,
) -> Result<RuntimeServiceOwnerDescriptor> {
    if !(1..=30).contains(&timeout_seconds) {
        bail!("native service discovery timeout must be 1..30 seconds");
    }
    probe_with_config(
        store_root,
        target,
        Duration::from_secs(timeout_seconds),
        None,
    )
}

/// Verify that the running service owns this exact configuration without
/// starting or replacing any process.
pub fn probe_configured(
    config: &RuntimeServiceConfig,
    timeout_seconds: u64,
) -> Result<RuntimeServiceOwnerDescriptor> {
    if !(1..=30).contains(&timeout_seconds) {
        bail!("native service discovery timeout must be 1..30 seconds");
    }
    config.validate()?;
    probe_with_config(
        &config.store_root,
        &config.target_id,
        Duration::from_secs(timeout_seconds),
        Some(config),
    )
}

pub(crate) fn probe_with_config(
    store_root: &Path,
    target: &str,
    timeout: Duration,
    config: Option<&RuntimeServiceConfig>,
) -> Result<RuntimeServiceOwnerDescriptor> {
    if !store_root.is_absolute()
        || !store_root.is_dir()
        || store_root
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        bail!("native service discovery requires an absolute existing store directory");
    }
    let bytes = fullmag_session::repository_path::read_bounded_regular_file(
        store_root,
        RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH,
        MAX_RESPONSE,
    )
    .context("read native service descriptor; no automatic start")?;
    let expected: RuntimeServiceOwnerDescriptor = serde_json::from_slice(&bytes)?;
    let identity = fullmag_build_info::identity();
    require_ready(
        &expected,
        target,
        identity.git_commit,
        identity.source_snapshot_sha256,
    )?;
    let nonce = uuid::Uuid::new_v4().to_string();
    let response = exchange_control(&expected, "status", &nonce, timeout)?;
    validate_response(
        &response,
        &nonce,
        &expected,
        target,
        identity.git_commit,
        identity.source_snapshot_sha256,
        config,
    )
}

fn exchange_control(
    expected: &RuntimeServiceOwnerDescriptor,
    command: &str,
    nonce: &str,
    timeout: Duration,
) -> Result<Vec<u8>> {
    let address: SocketAddr = expected
        .control_address
        .as_deref()
        .context("native service has no control address")?
        .parse()?;
    // Do not resolve DNS or connect to a descriptor-selected remote address.
    if !address.is_ipv4() || !address.ip().is_loopback() || address.port() == 0 {
        bail!("native service discovery requires nonzero IPv4 loopback address");
    }
    let deadline = Instant::now() + timeout;
    let mut stream = TcpStream::connect_timeout(&address, remaining(deadline)?)
        .context("native service unreachable; outcome unknown, restart refused")?;
    let mut request = serde_json::to_vec(&serde_json::json!({
        "schema_version":"runtime_service_control.v1", "owner_token":expected.owner_token,
        "command":command, "nonce":nonce,
    }))?;
    request.push(b'\n');
    // Recompute the common deadline after every partial write/read.
    let mut written = 0;
    while written < request.len() {
        stream.set_write_timeout(Some(remaining(deadline)?))?;
        let count = stream.write(&request[written..])?;
        if count == 0 {
            bail!("native service discovery write closed");
        }
        written += count;
    }
    let mut response = Vec::new();
    loop {
        stream.set_read_timeout(Some(remaining(deadline)?))?;
        let mut buffer = [0u8; 1024];
        let count = stream.read(&mut buffer)?;
        if count == 0 {
            bail!("native service closed before status frame; outcome unknown");
        }
        if let Some(end) = buffer[..count].iter().position(|byte| *byte == b'\n') {
            if end + 1 != count {
                bail!("native service status has trailing frame data");
            }
            response.extend_from_slice(&buffer[..end]);
            if response.len() > MAX_RESPONSE {
                bail!("native service response exceeds budget");
            }
            break;
        }
        response.extend_from_slice(&buffer[..count]);
        if response.len() > MAX_RESPONSE {
            bail!("native service response exceeds budget");
        }
    }
    Ok(response)
}

/// Request a terminal drain from exactly the already observed service owner.
///
/// The caller must first close workspace mutation admission and verify that
/// authoritative compute/preparation/task state permits lifecycle handoff.
/// This receipt proves the named owner's drain, not scene persistence, absence
/// of newly accepted work, release of its process lock, or restart completion.
/// A timeout/disconnect is an unknown outcome and must never trigger a retry
/// or be treated as permission to replace a runtime.
pub fn drain_confirmed(
    expected: &RuntimeServiceOwnerDescriptor,
    config: &RuntimeServiceConfig,
    timeout_seconds: u64,
) -> Result<RuntimeServiceOwnerDescriptor> {
    let (response, nonce) =
        request_pinned_drain(expected, config, timeout_seconds, "drain_confirmed")?;
    validate_drain_response(&response, &nonce, expected, config)
}

/// Terminal service proof together with the still-closed durable admission fence.
/// This does not prove API shutdown, scene restoration, or completed restart.
pub struct IdleDrainProof {
    pub owner: RuntimeServiceOwnerDescriptor,
    pub admission_fence: fullmag_session::store::DevelopmentAdmissionFence,
}

/// Drain only the service whose accepted store is bound to the pinned API.
/// The caller must hold API mutation admission and its authoring acquisition.
/// This never starts a service or interprets an unavailable store as idle.
/// Any failure after draining deliberately retains the durable fence; neither
/// reconnection nor API loss authorizes an automatic release or another drain.
pub fn drain_idle_for_api(
    api_port: u16,
    api_instance_id: &str,
    expected: &RuntimeServiceOwnerDescriptor,
    config: &RuntimeServiceConfig,
    timeout_seconds: u64,
) -> Result<IdleDrainProof> {
    let parsed = uuid::Uuid::parse_str(api_instance_id)
        .context("invalid API pin before global idle drain")?;
    if api_port == 0 || parsed.is_nil() || parsed.to_string() != api_instance_id {
        bail!("invalid API identity before global idle drain");
    }
    if !(1..=30).contains(&timeout_seconds) {
        bail!("native service drain timeout must be 1..30 seconds");
    }
    let require_binding = || -> Result<()> {
        let (document, observed) = read_api_document(api_port)?;
        let build = fullmag_build_info::identity();
        require_api_identity(&document, build.git_commit, build.source_snapshot_sha256)?;
        require_api_store_binding(&document, &config.store_root)?;
        if observed != api_instance_id {
            bail!("API instance changed before global idle handoff");
        }
        Ok(())
    };
    require_binding()?;
    let proof = drain_idle_confirmed(expected, config, timeout_seconds)?;
    require_binding()?;
    Ok(proof)
}

/// Fence new durable work only after a global idle check, then drain the pinned
/// service. An uncertain outcome retains the marker and requires reconciliation.
pub fn drain_idle_confirmed(
    expected: &RuntimeServiceOwnerDescriptor,
    config: &RuntimeServiceConfig,
    timeout_seconds: u64,
) -> Result<IdleDrainProof> {
    let (bytes, nonce) =
        request_pinned_drain(expected, config, timeout_seconds, "drain_idle_confirmed")?;
    let response: IdleDrainResponse =
        serde_json::from_slice(&bytes).context("decode idle terminal service drain")?;
    if response.schema_version != "runtime_service_idle_drain.v1"
        || response.admission_fence.owner_token != expected.owner_token
        || response.admission_fence.nonce != nonce
    {
        bail!("idle service drain challenge/fence mismatch; restart refused");
    }
    // Reuse the complete terminal owner/configuration validation; only the
    // private response schema differs from the ordinary drain protocol.
    let terminal = serde_json::to_vec(&serde_json::json!({
        "schema_version": "runtime_service_drain.v1",
        "nonce": response.nonce,
        "owner": response.owner,
        "configuration": response.configuration,
    }))?;
    let owner = validate_drain_response(&terminal, &nonce, expected, config)?;
    let store = fullmag_session::SessionStore::open_existing(config.store_root.clone())?;
    if store.read_development_idle_fence()?.as_ref() != Some(&response.admission_fence) {
        bail!("durable admission fence differs from terminal drain proof; restart refused");
    }
    Ok(IdleDrainProof {
        owner,
        admission_fence: response.admission_fence,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdleDrainResponse {
    schema_version: String,
    nonce: String,
    owner: RuntimeServiceOwnerDescriptor,
    configuration: RuntimeServiceConfig,
    admission_fence: fullmag_session::store::DevelopmentAdmissionFence,
}

fn request_pinned_drain(
    expected: &RuntimeServiceOwnerDescriptor,
    config: &RuntimeServiceConfig,
    timeout_seconds: u64,
    command: &str,
) -> Result<(Vec<u8>, String)> {
    if !(1..=30).contains(&timeout_seconds) {
        bail!("native service drain timeout must be 1..30 seconds");
    }
    let identity = fullmag_build_info::identity();
    require_ready(
        expected,
        &config.target_id,
        identity.git_commit,
        identity.source_snapshot_sha256,
    )?;
    let deadline = Instant::now() + Duration::from_secs(timeout_seconds);
    // Prove the complete configuration and freshly pinned owner before sending
    // a mutating control frame. A stale expected descriptor is not authority.
    let observed = probe_with_config(
        &config.store_root,
        &config.target_id,
        remaining(deadline)?,
        Some(config),
    )?;
    if observed.owner_token != expected.owner_token
        || observed.process_start_token != expected.process_start_token
        || observed.pid != expected.pid
        || observed.host != expected.host
        || observed.control_address != expected.control_address
        || observed.compute_pool_generation != expected.compute_pool_generation
        || observed.preparation_pool_generation != expected.preparation_pool_generation
        || !same_service_children(&observed, expected)
    {
        bail!("native service owner changed before drain; no lifecycle request sent");
    }
    let nonce = uuid::Uuid::new_v4().to_string();
    let response = exchange_control(expected, command, &nonce, remaining(deadline)?)?;
    Ok((response, nonce))
}

fn validate_drain_response(
    bytes: &[u8],
    nonce: &str,
    expected: &RuntimeServiceOwnerDescriptor,
    config: &RuntimeServiceConfig,
) -> Result<RuntimeServiceOwnerDescriptor> {
    let response: StatusResponse =
        serde_json::from_slice(bytes).context("decode terminal service drain")?;
    let owner = &response.owner;
    validate_descriptor(owner)?;
    if response.schema_version != "runtime_service_drain.v1"
        || response.nonce != nonce
        || response.configuration.as_ref() != Some(config)
        || owner.state != RuntimeServiceState::Drained
        || owner.owner_token != expected.owner_token
        || owner.process_start_token != expected.process_start_token
        || owner.pid != expected.pid
        || owner.host != expected.host
        || owner.target_id != expected.target_id
        || owner.control_address != expected.control_address
        || owner.build_commit != expected.build_commit
        || owner.build_snapshot != expected.build_snapshot
        || owner.compute_pool_id != expected.compute_pool_id
        || owner.preparation_pool_id != expected.preparation_pool_id
        || owner.compute_pool_generation != expected.compute_pool_generation
        || owner.preparation_pool_generation != expected.preparation_pool_generation
        || !same_service_children(owner, expected)
        || owner.children.len() != 2
        || !["compute", "preparation"].iter().all(|role| {
            owner
                .children
                .iter()
                .filter(|child| child.role == *role && child.status == "exited_success")
                .count()
                == 1
        })
    {
        bail!(
            "terminal native service drain not proven; lifecycle outcome requires reconciliation"
        );
    }
    Ok(response.owner)
}

fn same_service_children(
    a: &RuntimeServiceOwnerDescriptor,
    b: &RuntimeServiceOwnerDescriptor,
) -> bool {
    a.children.len() == 2
        && b.children.len() == 2
        && a.children.iter().all(|child| {
            b.children
                .iter()
                .any(|other| child.role == other.role && child.pid == other.pid)
        })
}

/// Attach to a compatible service or launch one once. Unknown outcomes are retained.
pub fn ensure(config_path: &Path) -> Result<RuntimeServiceOwnerDescriptor> {
    ensure_config(RuntimeServiceConfig::read(config_path)?)
}

fn ensure_config(config: RuntimeServiceConfig) -> Result<RuntimeServiceOwnerDescriptor> {
    ensure_config_cancellable(config, &std::sync::atomic::AtomicBool::new(false), &|| {
        Ok(())
    })
}

/// Cancellation ends this launcher's observation, never a persistent service.
/// The callback revalidates the application's API pin before recording a launch.
pub(crate) fn ensure_config_cancellable(
    config: RuntimeServiceConfig,
    cancelled: &std::sync::atomic::AtomicBool,
    before_launch: &dyn Fn() -> Result<()>,
) -> Result<RuntimeServiceOwnerDescriptor> {
    use std::process::{Command, Stdio};
    require_attach_active(cancelled)?;
    if !config.store_root.is_dir() {
        bail!("native service requires an existing initialized session store");
    }
    let gate_deadline = Instant::now() + Duration::from_secs(config.startup_timeout_seconds + 10);
    let gate = loop {
        require_attach_active(cancelled)?;
        if let Some(gate) = RuntimeServiceLaunchGuard::try_acquire(&config.store_root)? {
            break gate;
        }
        std::thread::sleep(remaining(gate_deadline)?.min(Duration::from_millis(100)));
    };
    require_attach_active(cancelled)?;
    let mut terminal_owner = false;
    let descriptor_path = checked_path(&config.store_root, RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH)?;
    match std::fs::symlink_metadata(&descriptor_path) {
        Ok(_) => {
            let bytes = fullmag_session::repository_path::read_bounded_regular_file(
                &config.store_root,
                RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH,
                MAX_RESPONSE,
            )?;
            let owner: RuntimeServiceOwnerDescriptor = serde_json::from_slice(&bytes)?;
            validate_descriptor(&owner)?;
            if !matches!(
                owner.state,
                RuntimeServiceState::Drained | RuntimeServiceState::Failed
            ) {
                return probe_with_config(
                    &config.store_root,
                    &config.target_id,
                    Duration::from_secs(3),
                    Some(&config),
                );
            }
            terminal_owner = true;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("observe owner before start; no automatic retry"),
    }
    let executable = std::env::current_exe()?.with_file_name(format!(
        "fullmag-runtime-service{}",
        std::env::consts::EXE_SUFFIX
    ));
    let parent = executable
        .parent()
        .context("native service executable parent missing")?;
    let executable = checked_path(
        parent,
        executable
            .file_name()
            .unwrap()
            .to_str()
            .context("native service executable name invalid")?,
    )?;
    if !executable.is_file() {
        bail!("native service binary missing; no alternate runtime fallback");
    }
    let log_id = uuid::Uuid::new_v4().to_string();
    let launcher_paths = gate.prepare_launcher_paths(&log_id)?;
    let pinned_path = launcher_paths.configuration;
    let mut pinned = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&pinned_path)?;
    pinned.write_all(&serde_json::to_vec(&config)?)?;
    pinned.sync_all()?;
    drop(pinned);
    let output = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(launcher_paths.stdout)?;
    let errors = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(launcher_paths.stderr)?;
    let mut command = Command::new(executable);
    remove_local_compute_operator_token(&mut command);
    // This executable is the verified native runtime service, not an authored script.
    crate::process_environment::forward_fem_relax_handoff_key_to_trusted_child(&mut command);
    command
        .arg("--config")
        .arg(&pinned_path)
        .stdin(Stdio::null())
        .stdout(output)
        .stderr(errors);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW; no console lifetime.
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    // Log/setup failures before this point do not create an uncertain launch intent.
    require_attach_active(cancelled)?;
    before_launch()?;
    require_attach_active(cancelled)?;
    gate.begin(&log_id, terminal_owner)?;
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            gate.publish(&log_id, "failed", None)?;
            return Err(error).context("start native runtime service");
        }
    };
    gate.publish(&log_id, "spawned", Some(child.id())).with_context(|| {
        format!("native service PID {} spawned but launch publication failed; outcome unknown, no kill or retry", child.id())
    })?;
    let deadline = Instant::now() + Duration::from_secs(config.startup_timeout_seconds + 10);
    loop {
        // Keep a spawned intent intact if the authoring window closes. The
        // service owns accepted work independently of this observer's thread.
        require_attach_active(cancelled)?;
        if let Some(status) = child
            .try_wait()
            .context("observe native service startup; outcome unknown")?
        {
            gate.publish(&log_id, "failed", Some(child.id()))?;
            bail!(
                "native service exited during startup ({status}); inspect launcher logs {log_id}"
            );
        }
        let budget = remaining(deadline).with_context(|| {
            format!(
                "native service PID {} startup unknown; retained without kill or restart",
                child.id()
            )
        })?;
        if let Ok(owner) = probe_with_config(
            &config.store_root,
            &config.target_id,
            budget.min(Duration::from_secs(3)),
            Some(&config),
        ) {
            if owner.pid != child.id() {
                bail!("service startup owner PID mismatch; no takeover");
            }
            // Dropping Child closes its handle; it does not kill the service.
            gate.publish(&log_id, "ready", Some(child.id())).with_context(|| {
                format!("native service PID {} observed ready but launch publication failed; outcome unknown, no kill or retry", child.id())
            })?;
            return Ok(owner);
        }
        std::thread::sleep(remaining(deadline)?.min(Duration::from_millis(100)));
    }
}

fn require_attach_active(cancelled: &std::sync::atomic::AtomicBool) -> Result<()> {
    if cancelled.load(std::sync::atomic::Ordering::Acquire) {
        bail!("native service attach observation cancelled; no service stop requested");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn host_initialization_rejects_invalid_pin_before_reading_configuration() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("missing-config.json");
        for pin in [
            String::new(),
            "not-a-digest".into(),
            "A".repeat(64),
            "g".repeat(64),
        ] {
            let error =
                super::initialize_host_application(&path, &pin, directory.path()).unwrap_err();
            assert!(error
                .to_string()
                .contains("lowercase canonical configuration SHA-256"));
        }
        assert!(!path.exists());
    }

    #[test]
    fn host_initialization_rejects_stale_pin_before_opening_store() {
        let directory = tempfile::tempdir().unwrap();
        let store_root = directory.path().join("missing-store");
        let candidate = crate::local_resources::application_service_config(
            &store_root,
            crate::local_resources::LocalCpuCapacity {
                cpu_millis: 8000,
                memory_available_bytes: 1024 * 1024 * 1024,
                storage_available_bytes: 4 * 1024 * 1024 * 1024,
            },
        )
        .unwrap();
        let path = directory.path().join("config.json");
        std::fs::write(&path, serde_json::to_vec(&candidate).unwrap()).unwrap();
        let actual =
            fullmag_session::canonical_json_sha256(&serde_json::to_value(candidate).unwrap());
        let stale = if actual == "a".repeat(64) {
            "b".repeat(64)
        } else {
            "a".repeat(64)
        };
        let error = super::initialize_host_application(&path, &stale, directory.path()).unwrap_err();
        assert!(error
            .to_string()
            .contains("digest differs from the operator pin"));
        assert!(!store_root.exists());
    }

    #[test]
    fn cancelled_attach_never_reaches_launch_or_creates_a_store() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("not-created");
        let config = crate::local_resources::application_service_config(
            &root,
            crate::local_resources::LocalCpuCapacity {
                cpu_millis: 8000,
                memory_available_bytes: 1024 * 1024 * 1024,
                storage_available_bytes: 4 * 1024 * 1024 * 1024,
            },
        )
        .unwrap();
        let reached_launch = AtomicBool::new(false);
        let result = super::ensure_config_cancellable(config, &AtomicBool::new(true), &|| {
            reached_launch.store(true, Ordering::Release);
            Ok(())
        });
        assert!(result.is_err());
        assert!(!reached_launch.load(Ordering::Acquire));
        assert!(!root.exists());
    }

    #[test]
    fn attach_cancellation_is_observed_without_requesting_service_drain() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let cancelled = AtomicBool::new(false);
        assert!(super::require_attach_active(&cancelled).is_ok());
        cancelled.store(true, Ordering::Release);
        let error = super::require_attach_active(&cancelled).unwrap_err();
        assert!(error.to_string().contains("no service stop requested"));
    }

    #[test]
    fn default_preparation_reuses_the_persisted_resource_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let store = fullmag_session::SessionStore::open(directory.path().join("accepted")).unwrap();
        let capacity = crate::local_resources::LocalCpuCapacity {
            cpu_millis: 8000,
            memory_available_bytes: 1024 * 1024 * 1024,
            storage_available_bytes: 4 * 1024 * 1024 * 1024,
        };
        let expected = RuntimeServiceConfig::for_application(
            &store,
            crate::local_resources::APPLICATION_TARGET_ID,
            || crate::local_resources::application_service_config(store.root(), capacity),
        )
        .unwrap();
        assert_eq!(
            prepare_application_config(store.root(), None).unwrap(),
            expected
        );
    }

    #[test]
    fn malformed_explicit_configuration_does_not_sample_or_create_store() {
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("accepted");
        let config = directory.path().join("invalid.json");
        std::fs::write(&config, b"invalid").unwrap();
        assert!(prepare_application_config(&store, Some(config.into_os_string())).is_err());
        assert!(!store.exists());
    }

    #[test]
    fn source_checkout_cannot_initialize_packaged_defaults() {
        let directory = tempfile::tempdir().unwrap();
        assert!(require_packaged_installation(
            &directory.path().join("target/debug/fullmag.exe"),
            directory.path(),
        )
        .is_err());
        assert!(!directory.path().join("target").exists());
    }

    #[test]
    fn api_instance_header_requires_one_canonical_nonzero_uuid() {
        let id = "12345678-1234-4234-8234-123456789abc";
        let valid = format!("HTTP/1.1 200 OK\r\nX-Fullmag-Api-Instance: {id}");
        assert_eq!(super::require_api_instance_header(&valid).unwrap(), id);
        for invalid in [
            "HTTP/1.1 200 OK".to_owned(),
            format!("{valid}\r\nx-fullmag-api-instance: {id}"),
            "x-fullmag-api-instance: 00000000-0000-0000-0000-000000000000".to_owned(),
            format!("x-fullmag-api-instance: {}", id.to_uppercase()),
            "x-fullmag-api-instance: invalid".to_owned(),
        ] {
            assert!(super::require_api_instance_header(&invalid).is_err());
        }
    }

    use super::*;

    #[test]
    fn same_build_api_with_another_store_is_not_attachable() {
        let directory = tempfile::tempdir().unwrap();
        let expected = directory.path().join("accepted-store");
        let foreign = directory.path().join("other-store");
        let document = |root: &Path| {
            serde_json::json!({"x-fullmag-runtime-store-binding": {
                "schema_version":"runtime_store_binding.v1","kind":"accepted_runs",
                "binding":crate::accepted_store::store_binding(root),
            }})
        };
        assert!(require_api_store_binding(&document(&expected), &expected).is_ok());
        assert!(require_api_store_binding(&document(&foreign), &expected).is_err());
        assert!(require_api_store_binding(&serde_json::json!({}), &expected).is_err());
        let before = crate::accepted_store::store_binding(&expected);
        std::fs::create_dir(&expected).unwrap();
        assert_eq!(before, crate::accepted_store::store_binding(&expected));
    }

    #[test]
    fn api_health_or_same_commit_without_snapshot_cannot_bind_service() {
        let commit = "a".repeat(40);
        let snapshot = "b".repeat(64);
        let mut document = serde_json::json!({"x-fullmag-build-identity": {
            "git_commit":commit,"source_snapshot_sha256":snapshot},
            "paths":{"/v2/sessions/current/model/scene":{}}});
        assert!(require_api_identity(&document, &commit, &snapshot).is_ok());
        document["x-fullmag-build-identity"]["source_snapshot_sha256"] = "c".repeat(64).into();
        assert!(require_api_identity(&document, &commit, &snapshot).is_err());
        assert!(
            require_api_identity(&serde_json::json!({"status":"ok"}), &commit, &snapshot).is_err()
        );
        assert!(require_api_identity(&document, &commit, "unknown").is_err());
    }

    #[test]
    fn application_attach_rejects_current_workspace_store_before_initialization() {
        let directory = tempfile::tempdir().unwrap();
        let accepted = directory.path().join("runs/session-store");
        let current = directory.path().join("local-live/session-store");
        let expected = crate::accepted_store::writable_product_state_path(&accepted).unwrap();
        assert!(require_application_store(&accepted, &expected).is_ok());
        assert!(require_application_store(&current, &expected).is_err());
        assert!(!accepted.exists());
        assert!(!current.exists());
    }

    fn owner() -> RuntimeServiceOwnerDescriptor {
        serde_json::from_value(serde_json::json!({
            "schema_version":"runtime_service_owner.v1",
            "owner_token":uuid::Uuid::new_v4(),
            "process_start_token":uuid::Uuid::new_v4(),
            "pid":42,"host":"test-host","target_id":"desktop",
            "protocol":"stdin-v1","state":"ready",
            "acquired_at":"2026-10-03T00:00:00Z","heartbeat_at":"2026-10-03T00:00:00Z",
            "control_address":"127.0.0.1:12345",
            "build_commit":"a".repeat(40),"build_snapshot":"b".repeat(64),
            "compute_pool_id":"compute","preparation_pool_id":"prep",
            "compute_pool_generation":1,"preparation_pool_generation":2,
            "children":[{"role":"compute","pid":43,"status":"running"},
                {"role":"preparation","pid":44,"status":"running"}],
        }))
        .unwrap()
    }

    #[test]
    fn discovery_accepts_only_matching_live_identity() {
        let expected = owner();
        let response = |observed: &RuntimeServiceOwnerDescriptor, nonce: &str| {
            serde_json::to_vec(
                &serde_json::json!({"schema_version":"runtime_service_status.v1",
                "nonce":nonce,"owner":observed}),
            )
            .unwrap()
        };
        let commit = "a".repeat(40);
        let snapshot = "b".repeat(64);
        assert!(validate_response(
            &response(&expected, "fresh"),
            "fresh",
            &expected,
            "desktop",
            &commit,
            &snapshot,
            None
        )
        .is_ok());
        assert!(validate_response(
            &response(&expected, "stale"),
            "fresh",
            &expected,
            "desktop",
            &commit,
            &snapshot,
            None
        )
        .is_err());
        for field in ["owner", "start", "pool", "build", "state"] {
            let mut changed = expected.clone();
            match field {
                "owner" => changed.owner_token = uuid::Uuid::new_v4().to_string(),
                "start" => changed.process_start_token = uuid::Uuid::new_v4().to_string(),
                "pool" => changed.compute_pool_generation = Some(3),
                "build" => changed.build_commit = Some("c".repeat(40)),
                "state" => changed.state = RuntimeServiceState::Draining,
                _ => unreachable!(),
            }
            assert!(
                validate_response(
                    &response(&changed, "fresh"),
                    "fresh",
                    &expected,
                    "desktop",
                    &commit,
                    &snapshot,
                    None
                )
                .is_err(),
                "{field}"
            );
        }
    }

    #[test]
    fn expired_deadline_is_unknown_and_never_restarted() {
        assert!(remaining(Instant::now() - Duration::from_secs(1)).is_err());
    }

    fn configuration_fixture() -> RuntimeServiceConfig {
        let budget = fullmag_session::FmsResourceBudget {
            cpu_millis: 1000,
            memory_bytes: 1024,
            storage_bytes: 1024,
            gpu_memory_bytes: 0,
        };
        let config = RuntimeServiceConfig {
            schema_version: "runtime_service_config.v1".into(),
            store_root: std::env::temp_dir(),
            target_id: "desktop".into(),
            compute_pool_id: "compute".into(),
            preparation_pool_id: "prep".into(),
            compute_resources: vec![fullmag_session::FmsSchedulerResourceOffer {
                resource_id: "compute.cpu".into(),
                kind: fullmag_session::FmsResourceKind::Cpu,
                budget: budget.clone(),
            }],
            preparation_resources: vec![fullmag_session::FmsPreparationResourceOffer {
                resource_id: "prep.cpu".into(),
                budget,
            }],
            worker_timeout_seconds: 10,
            preparation_timeout_seconds: 10,
            heartbeat_interval_milliseconds: 100,
            startup_timeout_seconds: 10,
            drain_timeout_seconds: 10,
            host_execution: None,
        };
        config.validate().unwrap();
        config
    }

    #[test]
    fn attach_requires_exact_service_configuration() {
        let expected = owner();
        let config = configuration_fixture();
        let mut response = serde_json::json!({"schema_version":"runtime_service_status.v1",
            "nonce":"fresh","owner":expected});
        let check = |response: &serde_json::Value| {
            validate_response(
                &serde_json::to_vec(response).unwrap(),
                "fresh",
                &expected,
                "desktop",
                &"a".repeat(40),
                &"b".repeat(64),
                Some(&config),
            )
        };
        assert!(check(&response).is_err());
        response["configuration"] = serde_json::to_value(&config).unwrap();
        assert!(check(&response).is_ok());
        response["configuration"]["compute_resources"][0]["budget"]["memory_bytes"] = 2048.into();
        assert!(check(&response).is_err());
    }

    #[test]
    fn confirmed_drain_requires_exact_owner_and_terminal_children() {
        let expected = owner();
        let config = configuration_fixture();
        let mut drained = expected.clone();
        drained.state = RuntimeServiceState::Drained;
        for child in &mut drained.children {
            child.status = "exited_success".into();
        }
        let baseline = serde_json::json!({"schema_version":"runtime_service_drain.v1",
            "nonce":"fresh","owner":drained,"configuration":config});
        let check = |value: &serde_json::Value| {
            validate_drain_response(
                &serde_json::to_vec(value).unwrap(),
                "fresh",
                &expected,
                &config,
            )
        };
        assert!(check(&baseline).is_ok());
        for (pointer, value) in [
            (
                "/schema_version",
                serde_json::json!("runtime_service_status.v1"),
            ),
            ("/nonce", serde_json::json!("stale")),
            ("/owner/state", serde_json::json!("draining")),
            ("/owner/state", serde_json::json!("unknown")),
            (
                "/owner/process_start_token",
                serde_json::json!(uuid::Uuid::new_v4()),
            ),
            ("/owner/compute_pool_generation", serde_json::json!(3)),
            ("/owner/build_snapshot", serde_json::json!("c".repeat(64))),
            ("/owner/children/0/pid", serde_json::json!(99)),
            ("/owner/children/0/status", serde_json::json!("running")),
            (
                "/owner/children/0/status",
                serde_json::json!("exited_failure"),
            ),
            ("/owner/children", serde_json::json!([])),
            (
                "/configuration/drain_timeout_seconds",
                serde_json::json!(20),
            ),
        ] {
            let mut changed = baseline.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            assert!(check(&changed).is_err(), "accepted {pointer}");
        }
        assert!(
            validate_drain_response(br#"{"status":"draining"}"#, "fresh", &expected, &config)
                .is_err()
        );
    }

    #[test]
    fn read_api_document_for_target_verifies_protected_loopback_on_single_keepalive_socket() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Mutex,
        };
        use std::thread;

        let expected_instance = "11111111-2222-4333-8444-555555555555";
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let connections = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        let connections_srv = Arc::clone(&connections);
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut conn_reqs = Vec::new();
            loop {
                let mut buf = [0u8; 4096];
                let n = match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                conn_reqs.push(req.clone());
                let lower = req.to_ascii_lowercase();
                if req.starts_with("GET /healthz ") {
                    let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {expected_instance}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                } else if req.starts_with("GET /v2/platform/openapi.json ") {
                    if !lower.contains("authorization: bearer rc-secret-token") {
                        let resp = "HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                        let _ = stream.write_all(resp.as_bytes());
                        break;
                    }
                    let body = r#"{"paths":{"/v2/sessions/current/model/scene":{}}}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {expected_instance}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    break;
                } else {
                    break;
                }
            }
            connections_srv.lock().unwrap().push(conn_reqs);
        });

        let target = ApiConnectionTarget::loopback_http(port)
            .with_expected_instance_id(Some(expected_instance.to_string()))
            .with_bearer_token(Some("rc-secret-token".to_string()));
        let (doc, observed_instance) = read_api_document_for_target(&target)
            .expect("protected loopback target with expected instance must succeed");
        server.join().unwrap();

        assert_eq!(observed_instance, expected_instance);
        assert!(doc["paths"]["/v2/sessions/current/model/scene"].is_object());
        let recorded = connections.lock().unwrap();
        assert_eq!(recorded.len(), 1, "must use a single TCP connection");
        assert_eq!(recorded[0].len(), 2, "must send /healthz then OpenAPI on the same socket");
        assert!(recorded[0][0].starts_with("GET /healthz "));
        assert!(
            !recorded[0][0].to_ascii_lowercase().contains("authorization:"),
            "/healthz must be unauthenticated: {}",
            recorded[0][0]
        );
        assert!(recorded[0][1].starts_with("GET /v2/platform/openapi.json "));
        assert!(recorded[0][1]
            .to_ascii_lowercase()
            .contains("authorization: bearer rc-secret-token"));
        assert!(recorded[0][1]
            .to_ascii_lowercase()
            .contains(&format!("x-fullmag-api-instance: {expected_instance}")));

        // Refuse without connecting when expected_instance_id is missing or host is non-loopback http.
        let missing_expected = ApiConnectionTarget::loopback_http(port)
            .with_bearer_token(Some("rc-secret-token".to_string()));
        let err = read_api_document_for_target(&missing_expected)
            .expect_err("loopback http with bearer must require expected instance");
        assert!(err.to_string().contains("expected API instance"));

        let remote_http = ApiConnectionTarget::new("http", "192.0.2.55", 8081)
            .with_expected_instance_id(Some(expected_instance.to_string()))
            .with_bearer_token(Some("rc-secret-token".to_string()));
        let err = read_api_document_for_target(&remote_http)
            .expect_err("non-loopback http with bearer must fail closed");
        assert!(err.to_string().contains("https://"));

        // Refuse without sending Bearer when /healthz instance mismatches or closes keep-alive.
        for (label, healthz_inst, conn_hdr) in [
            ("mismatch", "99999999-8888-4777-8666-555555555555", "keep-alive"),
            ("close", expected_instance, "close"),
        ] {
            let guard_listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            guard_listener.set_nonblocking(true).unwrap();
            let guard_port = guard_listener.local_addr().unwrap().port();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_srv = Arc::clone(&stop);
            let seen = Arc::new(Mutex::new(Vec::<String>::new()));
            let seen_srv = Arc::clone(&seen);
            let srv = thread::spawn(move || {
                while !stop_srv.load(Ordering::Acquire) {
                    match guard_listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
                            loop {
                                let mut buf = [0u8; 4096];
                                let n = match stream.read(&mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => n,
                                };
                                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                                seen_srv.lock().unwrap().push(req);
                                let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {healthz_inst}\r\nContent-Length: {}\r\nConnection: {conn_hdr}\r\n\r\n{}",
                                    body.len(),
                                    body
                                );
                                if stream.write_all(resp.as_bytes()).is_err() || conn_hdr == "close" {
                                    break;
                                }
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => break,
                    }
                }
            });

            let guarded = ApiConnectionTarget::loopback_http(guard_port)
                .with_expected_instance_id(Some(expected_instance.to_string()))
                .with_bearer_token(Some("must-not-leak".to_string()));
            assert!(
                read_api_document_for_target(&guarded).is_err(),
                "{label}: probe must fail closed"
            );
            stop.store(true, Ordering::Release);
            srv.join().unwrap();

            let seen_reqs = seen.lock().unwrap();
            assert_eq!(seen_reqs.len(), 1, "{label}: expected only /healthz, got {seen_reqs:?}");
            assert!(seen_reqs[0].starts_with("GET /healthz "));
            assert!(!seen_reqs[0].to_ascii_lowercase().contains("authorization:"));
        }
    }

    #[test]
    fn read_api_document_for_target_routes_https_via_tls_transport_never_plaintext_loopback() {
        use std::net::TcpListener;
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Mutex,
        };
        use std::thread;

        let expected_instance = "22222222-3333-4444-8555-666666666666";
        // Bind a plaintext listener on 127.0.0.1:port to prove an HTTPS target using the
        // same port NEVER touches 127.0.0.1 over plaintext TCP!
        let plaintext_trap = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        plaintext_trap.set_nonblocking(true).unwrap();
        let port = plaintext_trap.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let trap_hit = Arc::new(AtomicBool::new(false));
        let trap_hit_srv = Arc::clone(&trap_hit);
        let trap_thread = thread::spawn(move || {
            while !stop_srv.load(Ordering::Acquire) {
                match plaintext_trap.accept() {
                    Ok(_) => {
                        trap_hit_srv.store(true, Ordering::Release);
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        // Without a TLS transport, HTTPS must fail closed without touching 127.0.0.1.
        let no_tls = ApiConnectionTarget::new("https", "remote.fullmag.invalid", port)
            .with_expected_instance_id(Some(expected_instance.to_string()))
            .with_bearer_token(Some("https-secret".to_string()));
        let err = read_api_document_for_target(&no_tls)
            .expect_err("HTTPS target without TLS transport must fail closed");
        assert!(err.to_string().contains("TLS transport"));

        struct MockHttpsTransport {
            seen: Arc<Mutex<Vec<ApiConnectionTarget>>>,
            instance: String,
        }

        impl ApiHttpsTransport for MockHttpsTransport {
            fn get_openapi(&self, target: &ApiConnectionTarget) -> Result<ApiHttpResponse> {
                self.seen.lock().unwrap().push(target.clone());
                Ok(ApiHttpResponse {
                    status_code: 200,
                    headers: vec![
                        ("x-api-contract-version".to_string(), "1.0.0".to_string()),
                        ("x-fullmag-api-instance".to_string(), self.instance.clone()),
                    ],
                    body: br#"{"paths":{"/v2/sessions/current/model/scene":{}}}"#.to_vec(),
                })
            }
        }

        let seen = Arc::new(Mutex::new(Vec::new()));
        let https_target = ApiConnectionTarget::new("https", "remote.fullmag.invalid", port)
            .with_expected_instance_id(Some(expected_instance.to_string()))
            .with_bearer_token(Some("https-secret".to_string()))
            .with_https_transport(Arc::new(MockHttpsTransport {
                seen: Arc::clone(&seen),
                instance: expected_instance.to_string(),
            }));
        let (doc, instance) = read_api_document_for_target(&https_target)
            .expect("HTTPS target with verified TLS transport must succeed");

        stop.store(true, Ordering::Release);
        trap_thread.join().unwrap();

        assert!(
            !trap_hit.load(Ordering::Acquire),
            "HTTPS target MUST NEVER open a plaintext TCP connection to 127.0.0.1"
        );
        assert_eq!(instance, expected_instance);
        assert!(doc["paths"]["/v2/sessions/current/model/scene"].is_object());
        let recorded = seen.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].scheme, "https");
        assert_eq!(recorded[0].host, "remote.fullmag.invalid");
        assert_eq!(recorded[0].port, port);
        assert_eq!(recorded[0].bearer_token.as_deref(), Some("https-secret"));
        assert_eq!(recorded[0].expected_instance_id.as_deref(), Some(expected_instance));
    }

    #[test]
    fn resolve_http_socket_addrs_orders_ipv4_before_ipv6_and_includes_ipv6_loopback_for_localhost() {
        let addrs = resolve_http_socket_addrs("localhost", 8081, true)
            .expect("localhost must resolve to loopback addresses");
        let v4 = SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 8081);
        let v6 = SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), 8081);
        assert!(addrs.iter().all(|addr| addr.ip().is_loopback()));
        let v4_pos = addrs.iter().position(|addr| *addr == v4).expect("127.0.0.1 present");
        let v6_pos = addrs.iter().position(|addr| *addr == v6).expect("[::1] present");
        assert!(v4_pos < v6_pos, "IPv4 loopback must be ordered before IPv6 loopback: {addrs:?}");

        let explicit_v6 = resolve_http_socket_addrs("[::1]", 8081, true)
            .expect("explicit [::1] must resolve");
        assert_eq!(explicit_v6, vec![v6]);
    }

    #[test]
    fn read_api_document_for_target_connects_localhost_to_ipv6_only_listener() {
        use std::net::TcpListener;
        use std::sync::Mutex;
        use std::thread;

        let listener = match TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, 0)) {
            Ok(listener) => listener,
            Err(error) if error.kind() == std::io::ErrorKind::AddrNotAvailable => return,
            Err(error) => panic!("failed to bind IPv6 loopback listener: {error}"),
        };
        let port = listener.local_addr().unwrap().port();
        let expected_instance = "dddddddd-1111-4222-8333-eeeeeeeeeeee";
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let requests_srv = Arc::clone(&requests);

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept IPv6 localhost connection");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            loop {
                let mut buf = [0u8; 4096];
                let n = match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                requests_srv.lock().unwrap().push(req.clone());
                let (status, body, conn) = if req.starts_with("GET /healthz ") {
                    ("200 OK", r#"{"status":"ok","service":"fullmag-api"}"#, "keep-alive")
                } else if req.starts_with("GET /v2/platform/openapi.json ") {
                    ("200 OK", r#"{"paths":{"/v2/sessions/current/model/scene":{}}}"#, "close")
                } else {
                    ("404 Not Found", "{}", "close")
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {expected_instance}\r\nContent-Length: {}\r\nConnection: {conn}\r\n\r\n{body}",
                    body.len()
                );
                if stream.write_all(resp.as_bytes()).is_err() || conn == "close" {
                    break;
                }
            }
        });

        let target = ApiConnectionTarget::new("http", "localhost", port)
            .with_expected_instance_id(Some(expected_instance.to_string()))
            .with_bearer_token(Some("ipv6-localhost-secret".to_string()));
        let (doc, instance) = read_api_document_for_target(&target)
            .expect("http://localhost must fall back to IPv6 [::1] listener");
        server.join().unwrap();

        assert_eq!(instance, expected_instance);
        assert!(doc["paths"]["/v2/sessions/current/model/scene"].is_object());
        let recorded = requests.lock().unwrap();
        assert_eq!(recorded.len(), 2, "must reuse single IPv6 keep-alive socket: {recorded:?}");
        assert!(recorded[0].starts_with("GET /healthz "));
        assert!(!recorded[0].to_ascii_lowercase().contains("authorization:"));
        assert!(recorded[1].starts_with("GET /v2/platform/openapi.json "));
        assert!(recorded[1]
            .to_ascii_lowercase()
            .contains("authorization: bearer ipv6-localhost-secret"));
    }
}
