use anyhow::{bail, Context, Result};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
#[cfg(unix)]
use std::{io, os::unix::process::CommandExt};

use crate::live_workspace::LocalLiveWorkspace;
use crate::terminal_logs::{terminal_logger, TerminalLogSource};
use crate::types::*;

pub(crate) mod live_publisher_scope;
pub(crate) mod verified_loopback_http;
pub(crate) mod window_bridge;
use live_publisher_scope::LivePublisherScope;
pub(crate) use verified_loopback_http::{
    send_verified_api_request, send_verified_api_request_with_client, VerifiedLoopbackHttpClient,
    DEFAULT_MAX_API_RESPONSE_BYTES,
};
pub(crate) use window_bridge::LocalAuthorizedWindowBridge;

mod development_active_run_probe;
mod development_consumer_probe;
mod development_workspace_probe;

pub(crate) const LOCALHOST_HTTP_HOST: &str = "localhost";
pub(crate) const LOOPBACK_V4_OCTETS: [u8; 4] = [127, 0, 0, 1];

// Keep the internal API target on IPv4 loopback by default on all platforms so
// discovery/health probes and live publication always address the exact same
// host and `localhost` cannot resolve to an unrelated IPv6 listener (e.g. WSL
// or Docker port forwarding) before the native Fullmag API on 127.0.0.1 answers.
const DEFAULT_API_HOST: &str = "127.0.0.1";

static RESOLVED_API_ENDPOINT: OnceLock<ApiEndpoint> = OnceLock::new();
static RESOLVED_API_PORT_EXPLICIT: OnceLock<bool> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiEndpoint {
    pub(crate) scheme: String,
    pub(crate) host: String,
    pub(crate) port: u16,
}

impl ApiEndpoint {
    pub(crate) fn base_url(&self) -> String {
        format!(
            "{}://{}:{}",
            self.scheme,
            format_url_host(&self.host),
            self.port
        )
    }
}

struct CliHttpsApiTransport;

impl fullmag_runtime_control::runtime_service_client::ApiHttpsTransport for CliHttpsApiTransport {
    fn get_openapi(
        &self,
        target: &fullmag_runtime_control::runtime_service_client::ApiConnectionTarget,
    ) -> Result<fullmag_runtime_control::runtime_service_client::ApiHttpResponse> {
        let client = build_https_probe_client_for_host(&target.host, Duration::from_secs(5))
            .context("failed to build verified HTTPS client for OpenAPI probe")?;
        let url = format!("{}/v2/platform/openapi.json", target.base_url());
        let mut request = client
            .get(&url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::CONNECTION, "close");
        if let Some(instance_id) = target.expected_instance_id.as_deref() {
            request = request.header("x-fullmag-api-instance", instance_id);
        }
        if let Some(token) = target.bearer_token.as_deref() {
            request = request.bearer_auth(token);
        }
        let response = request
            .send()
            .with_context(|| format!("verified HTTPS OpenAPI request failed for {url}"))?;
        let status_code = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                value
                    .to_str()
                    .ok()
                    .map(|val| (name.as_str().to_string(), val.trim().to_string()))
            })
            .collect();
        const MAX_OPENAPI_BYTES: usize = 4 * 1024 * 1024;
        let mut body = Vec::new();
        response
            .take((MAX_OPENAPI_BYTES + 1) as u64)
            .read_to_end(&mut body)
            .context("failed to read HTTPS OpenAPI response body")?;
        if body.len() > MAX_OPENAPI_BYTES {
            bail!("HTTPS API OpenAPI response exceeds budget");
        }
        Ok(
            fullmag_runtime_control::runtime_service_client::ApiHttpResponse {
                status_code,
                headers,
                body,
            },
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PinnedApiAuthTarget {
    scheme: String,
    host: String,
    port: u16,
    api_instance_id: String,
}

static PINNED_API_AUTH_TARGET: std::sync::RwLock<Option<PinnedApiAuthTarget>> =
    std::sync::RwLock::new(None);

#[cfg(test)]
static TEST_HTTPS_ROOT_CERT_PEM: std::sync::RwLock<Option<Vec<u8>>> = std::sync::RwLock::new(None);

#[cfg(test)]
pub(crate) static TEST_AUTH_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) fn pin_verified_api_auth_target_for_test(
    scheme: &str,
    host: &str,
    port: u16,
    api_instance_id: &str,
) {
    pin_verified_api_auth_target(scheme, host, port, api_instance_id);
}

#[cfg(test)]
pub(crate) fn clear_pinned_api_auth_target_for_test() {
    clear_pinned_api_auth_target();
}

/// Private manager input is legal only for a fresh development authoring hub.
/// Check before preparing a script or touching startup state.
pub(crate) fn development_restore_requested(dev_mode: bool, has_script: bool) -> Result<bool> {
    match std::env::var_os("FULLMAG_DEVELOPMENT_RESTORE_STDIN") {
        None => Ok(false),
        Some(value) if value == "1" => {
            if !dev_mode || has_script {
                bail!("private development restore requires development UI without a script");
            }
            Ok(true)
        }
        Some(_) => bail!("invalid private development restore configuration"),
    }
}

#[cfg(windows)]
const EXE_SUFFIX: &str = ".exe";
#[cfg(not(windows))]
const EXE_SUFFIX: &str = "";

pub(crate) fn try_api_endpoint() -> Option<ApiEndpoint> {
    RESOLVED_API_ENDPOINT.get().cloned()
}

pub(crate) fn api_endpoint() -> ApiEndpoint {
    RESOLVED_API_ENDPOINT
        .get()
        .expect("API endpoint not yet resolved")
        .clone()
}

pub(crate) fn api_connection_target_for_endpoint(
    endpoint: &ApiEndpoint,
) -> fullmag_runtime_control::application_attach::ApiConnectionTarget {
    let base_url = endpoint.base_url();
    let pinned_instance = pinned_api_auth_instance_for_url(&base_url);
    let expected_instance_id = pinned_instance
        .clone()
        .or_else(|| trusted_expected_api_instance_id().ok().flatten());
    let bearer_token = if pinned_instance.is_some()
        && ensure_transport_security_for_auth(&endpoint.scheme, &endpoint.host).is_ok()
    {
        api_auth_token_from_env()
    } else {
        None
    };
    let mut target = fullmag_runtime_control::application_attach::ApiConnectionTarget::new(
        &endpoint.scheme,
        &endpoint.host,
        endpoint.port,
    )
    .with_expected_instance_id(expected_instance_id)
    .with_bearer_token(bearer_token);
    if endpoint.scheme.eq_ignore_ascii_case("https") {
        target = target.with_https_transport(std::sync::Arc::new(CliHttpsApiTransport));
    }
    target
}

pub(crate) fn api_connection_target(
) -> fullmag_runtime_control::application_attach::ApiConnectionTarget {
    api_connection_target_for_endpoint(&api_endpoint())
}

pub(crate) fn api_port() -> u16 {
    api_endpoint().port
}

fn api_port_is_explicit() -> bool {
    RESOLVED_API_PORT_EXPLICIT.get().copied().unwrap_or(false)
}

fn normalize_api_auth_host(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase()
}

fn format_url_host(host: &str) -> String {
    let trimmed = host.trim();
    if trimmed.contains(':') && !trimmed.starts_with('[') {
        format!("[{trimmed}]")
    } else {
        trimmed.to_string()
    }
}

fn parse_api_auth_endpoint(url: &str) -> Option<ApiEndpoint> {
    let parsed = reqwest::Url::parse(url.trim()).ok()?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str().map(normalize_api_auth_host)?;
    if host.is_empty() {
        return None;
    }
    let port = parsed.port_or_known_default()?;
    Some(ApiEndpoint { scheme, host, port })
}

fn parse_explicit_api_url(raw: &str) -> Result<ApiEndpoint> {
    let trimmed = raw.trim();
    let parsed = reqwest::Url::parse(trimmed)
        .with_context(|| format!("FULLMAG_API_URL must be a valid http(s) URL, got '{trimmed}'"))?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        bail!("FULLMAG_API_URL scheme must be http or https, got '{scheme}'");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("FULLMAG_API_URL must not contain userinfo");
    }
    if !matches!(parsed.path(), "" | "/") || parsed.query().is_some() || parsed.fragment().is_some()
    {
        bail!("FULLMAG_API_URL must contain only scheme, host, and port");
    }
    let host = parsed
        .host_str()
        .map(normalize_api_auth_host)
        .filter(|host| !host.is_empty())
        .context("FULLMAG_API_URL must include a host")?;
    let port = parsed
        .port_or_known_default()
        .context("FULLMAG_API_URL must include a valid port")?;
    Ok(ApiEndpoint { scheme, host, port })
}

fn configured_explicit_api_url() -> Result<Option<ApiEndpoint>> {
    match std::env::var("FULLMAG_API_URL") {
        Ok(raw) if !raw.trim().is_empty() => {
            let endpoint = parse_explicit_api_url(&raw)?;
            ensure_transport_security_for_auth(&endpoint.scheme, &endpoint.host)?;
            Ok(Some(endpoint))
        }
        _ => Ok(None),
    }
}

fn api_host_from_configured(configured: Option<&str>) -> String {
    configured
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .unwrap_or(DEFAULT_API_HOST)
        .to_string()
}

fn api_scheme_and_host() -> (String, String) {
    if let Some(endpoint) = RESOLVED_API_ENDPOINT.get() {
        return (endpoint.scheme.clone(), endpoint.host.clone());
    }
    if std::env::var_os("FULLMAG_API_PORT").is_none() {
        if let Ok(Some(endpoint)) = configured_explicit_api_url() {
            return (endpoint.scheme, endpoint.host);
        }
    }
    (
        "http".to_string(),
        api_host_from_configured(std::env::var("FULLMAG_API_HOST").ok().as_deref()),
    )
}

fn api_host() -> String {
    api_scheme_and_host().1
}

pub(crate) fn api_base_url() -> String {
    if let Some(endpoint) = RESOLVED_API_ENDPOINT.get() {
        return endpoint.base_url();
    }
    let (scheme, host) = api_scheme_and_host();
    format!("{}://{}:{}", scheme, format_url_host(&host), api_port())
}

fn pin_verified_api_auth_target(scheme: &str, host: &str, port: u16, api_instance_id: &str) {
    let scheme = scheme.trim().to_ascii_lowercase();
    let host = normalize_api_auth_host(host);
    let api_instance_id = api_instance_id.trim().to_string();
    if (scheme != "http" && scheme != "https")
        || host.is_empty()
        || port == 0
        || api_instance_id.is_empty()
        || ensure_transport_security_for_auth(&scheme, &host).is_err()
    {
        return;
    }
    let mut slot = PINNED_API_AUTH_TARGET
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *slot = Some(PinnedApiAuthTarget {
        scheme,
        host,
        port,
        api_instance_id,
    });
}

fn clear_pinned_api_auth_target() {
    let mut slot = PINNED_API_AUTH_TARGET
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *slot = None;
    verified_loopback_http::shared_verified_loopback_http_client().clear_idle();
}

pub(crate) fn pinned_api_auth_instance_for_url(url: &str) -> Option<String> {
    let target = parse_api_auth_endpoint(url)?;
    if ensure_transport_security_for_auth(&target.scheme, &target.host).is_err() {
        return None;
    }
    let slot = PINNED_API_AUTH_TARGET
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    slot.as_ref().and_then(|pinned| {
        (!pinned.api_instance_id.is_empty()
            && pinned.scheme == target.scheme
            && pinned.host == target.host
            && pinned.port == target.port)
            .then(|| pinned.api_instance_id.clone())
    })
}

pub(crate) fn swagger_ui_url() -> String {
    format!("{}/v1/docs/swagger/", api_base_url())
}

pub(crate) fn openapi_json_url() -> String {
    format!("{}/v1/openapi.json", api_base_url())
}

fn web_public_host() -> String {
    if let Some(configured) = std::env::var("FULLMAG_WEB_HOST")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        return configured;
    }

    if std::env::var_os("WSL_DISTRO_NAME").is_some() || std::env::var_os("WSL_INTEROP").is_some() {
        if let Ok(output) = ProcessCommand::new("hostname").arg("-I").output() {
            if output.status.success() {
                if let Some(host) = String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .find(|candidate| !candidate.contains(':'))
                {
                    return host.to_string();
                }
            }
        }
    }

    LOCALHOST_HTTP_HOST.to_string()
}

fn web_public_url(port: u16) -> String {
    let host = web_public_host();
    let formatted_host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    };
    format!("http://{formatted_host}:{port}")
}

fn frontend_public_url(listen_port: u16) -> std::io::Result<String> {
    let port = match std::env::var("FULLMAG_WEB_PUBLIC_PORT") {
        Ok(value) => value
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0 && value.bytes().all(|byte| byte.is_ascii_digit()))
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("FULLMAG_WEB_PUBLIC_PORT must contain digits in the range 1-65535, got '{value}'"),
                )
            })?,
        Err(std::env::VarError::NotPresent) => listen_port,
        Err(error) => return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, error)),
    };
    Ok(web_public_url(port))
}

pub(crate) fn internal_live_api_url(path: &str) -> String {
    format!(
        "{}/v1/internal/live/current/{}",
        api_base_url(),
        path.trim_start_matches('/')
    )
}

pub(crate) fn session_status_api_url_for_base(api_base: &str, session_id: &str) -> String {
    let encoded = live_publisher_scope::encode_uri_component(session_id);
    format!(
        "{}/v2/sessions/{encoded}/status",
        api_base.trim_end_matches('/')
    )
}

pub(crate) fn is_loopback_host(host: &str) -> bool {
    let normalized = normalize_api_auth_host(host);
    normalized == "localhost"
        || normalized
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// Resolve a trusted launcher-supplied expected API instance ID from
/// `FULLMAG_API_INSTANCE_ID` and/or `FULLMAG_ATTACHED_SESSION_SCOPE`.
/// Rejects malformed or conflicting values rather than trusting a self-asserted
/// `/healthz` header on loopback HTTP.
fn trusted_expected_api_instance_id() -> Result<Option<String>> {
    let env_instance = match std::env::var("FULLMAG_API_INSTANCE_ID") {
        Ok(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            if !restart_canonical_uuid(trimmed) {
                bail!("FULLMAG_API_INSTANCE_ID must be a canonical nonzero UUID");
            }
            Some(trimmed.to_string())
        }
        _ => None,
    };
    let scope_instance = match std::env::var(live_publisher_scope::ATTACHED_SCOPE_ENV) {
        Ok(raw) if !raw.trim().is_empty() => {
            let scope = live_publisher_scope::parse_expected_session_scope(&raw)
                .map_err(|error| anyhow::anyhow!("invalid {}: {error}", live_publisher_scope::ATTACHED_SCOPE_ENV))?;
            let (inst, _) = scope
                .request_scope_epoch
                .rsplit_once(':')
                .context("attached session scope missing API instance incarnation")?;
            let trimmed = inst.trim();
            if !restart_canonical_uuid(trimmed) {
                bail!("attached session scope API instance ID must be a canonical nonzero UUID");
            }
            Some(trimmed.to_string())
        }
        _ => None,
    };
    if let (Some(env_id), Some(scope_id)) = (env_instance.as_deref(), scope_instance.as_deref()) {
        if env_id != scope_id {
            bail!("FULLMAG_API_INSTANCE_ID differs from attached session scope API instance");
        }
    }
    Ok(env_instance.or(scope_instance))
}

pub(crate) fn ensure_transport_security_for_auth(scheme: &str, host: &str) -> Result<()> {
    if api_auth_token_from_env().is_some()
        && !scheme.eq_ignore_ascii_case("https")
        && !is_loopback_host(host)
    {
        bail!(
            "refusing to transmit {} over insecure '{}' to non-loopback host '{}'; use https://",
            API_AUTH_TOKEN_ENV,
            scheme,
            host
        );
    }
    Ok(())
}

pub(crate) fn ensure_url_transport_security_for_auth(url: &str) -> Result<()> {
    if api_auth_token_from_env().is_none() {
        return Ok(());
    }
    let Some(endpoint) = parse_api_auth_endpoint(url) else {
        bail!(
            "refusing to transmit {} to invalid API URL '{}'",
            API_AUTH_TOKEN_ENV,
            url
        );
    };
    ensure_transport_security_for_auth(&endpoint.scheme, &endpoint.host)
}

#[cfg(test)]
pub(crate) fn test_https_root_cert_pem() -> Option<Vec<u8>> {
    TEST_HTTPS_ROOT_CERT_PEM
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

pub(crate) fn build_https_probe_client_for_host(
    host: &str,
    timeout: Duration,
) -> Option<reqwest::blocking::Client> {
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(1);
    if is_loopback_host(host) {
        builder = builder.no_proxy();
    }
    #[cfg(test)]
    {
        if let Some(pem) = TEST_HTTPS_ROOT_CERT_PEM
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            if let Ok(cert) = reqwest::Certificate::from_pem(&pem) {
                builder = builder.add_root_certificate(cert);
            }
        }
    }
    builder.build().ok()
}

fn probe_https_fullmag_api_health_with_client(
    client: &reqwest::blocking::Client,
    endpoint: &ApiEndpoint,
) -> Option<(FullmagApiHealthIdentity, bool)> {
    let url = format!("{}/healthz", endpoint.base_url());
    let response = client
        .get(&url)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::CONNECTION, "keep-alive")
        .send()
        .ok()?;
    if response.status() != reqwest::StatusCode::OK {
        return None;
    }
    let will_close = response
        .headers()
        .get(reqwest::header::CONNECTION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("close"))
        });
    if let Some(contract) = response
        .headers()
        .get("x-api-contract-version")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if contract != "1.0.0" {
            return None;
        }
    }
    let instance_id = response
        .headers()
        .get("x-fullmag-api-instance")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let document = response.json::<serde_json::Value>().ok()?;
    let object = document.as_object()?;
    if object.get("status").and_then(serde_json::Value::as_str) != Some("ok")
        || object.get("service").and_then(serde_json::Value::as_str) != Some("fullmag-api")
    {
        return None;
    }
    Some((FullmagApiHealthIdentity { instance_id }, will_close))
}

fn probe_https_fullmag_api_health(endpoint: &ApiEndpoint) -> Option<FullmagApiHealthIdentity> {
    let client = build_https_probe_client_for_host(&endpoint.host, Duration::from_secs(2))?;
    probe_https_fullmag_api_health_with_client(&client, endpoint).map(|(identity, _)| identity)
}

fn resolve_api_endpoint_with_origin() -> Result<(ApiEndpoint, bool)> {
    if let Ok(raw) = std::env::var("FULLMAG_API_PORT") {
        let raw = raw.trim();
        let port = raw
            .parse::<u16>()
            .with_context(|| format!("FULLMAG_API_PORT must be a valid u16 port, got '{raw}'"))?;
        let host = api_host_from_configured(std::env::var("FULLMAG_API_HOST").ok().as_deref());
        if port == 0 {
            clear_pinned_api_auth_target();
            return Ok((
                ApiEndpoint {
                    scheme: "http".to_string(),
                    host,
                    port: 0,
                },
                true,
            ));
        }
        ensure_transport_security_for_auth("http", &host)?;
        let endpoint = ApiEndpoint {
            scheme: "http".to_string(),
            host,
            port,
        };
        if std::env::var_os("FULLMAG_ATTACHED_SESSION_ID").is_some() {
            // The scratch supervisor already verified this API before spawning
            // the attached child.  Re-reading the large OpenAPI document here
            // races with the first live snapshot on busy local Windows hosts,
            // so we perform only a lightweight unauthenticated `/healthz`
            // identity check and pin bearer auth ONLY when the observed
            // instance matches a trusted launcher-supplied expected UUID.
            let trusted_expected = trusted_expected_api_instance_id()?;
            if let Some(health) = probe_fullmag_api_health_for_endpoint(&endpoint) {
                if let Some(instance_id) = health
                    .instance_id
                    .as_deref()
                    .filter(|id| !id.trim().is_empty())
                {
                    let trusted_matches = trusted_expected.as_deref() == Some(instance_id);
                    if trusted_matches {
                        pin_verified_api_auth_target(
                            &endpoint.scheme,
                            &endpoint.host,
                            endpoint.port,
                            instance_id,
                        );
                    }
                }
            }
            return Ok((endpoint, true));
        }
        if api_bridge_is_ready_explicit_endpoint(&endpoint)
            || (is_loopback_host(&endpoint.host) && port_is_bindable(endpoint.port))
        {
            return Ok((endpoint, true));
        }
        bail!(
            "requested FULLMAG_API_PORT={} is not bindable and does not serve a compatible fullmag-api",
            endpoint.port
        );
    }

    if let Some(endpoint) = configured_explicit_api_url()? {
        if api_bridge_is_ready_explicit_endpoint(&endpoint)
            || (endpoint.scheme == "http"
                && is_loopback_host(&endpoint.host)
                && port_is_bindable(endpoint.port))
        {
            return Ok((endpoint, true));
        }
        bail!(
            "requested FULLMAG_API_URL={} does not serve a compatible fullmag-api",
            endpoint.base_url()
        );
    }

    // Auto port discovery: never transmit FULLMAG_API_AUTH_TOKEN while scanning
    // unpinned candidate ports, and never pin an auto-discovered backend for
    // bearer authentication. Only a backend explicitly configured or launched
    // & verified by this CLI process is pinned.
    clear_pinned_api_auth_target();
    let host = api_host_from_configured(std::env::var("FULLMAG_API_HOST").ok().as_deref());
    ensure_transport_security_for_auth("http", &host)?;
    let ep_8081 = ApiEndpoint {
        scheme: "http".to_string(),
        host: host.clone(),
        port: 8081,
    };
    if api_bridge_is_ready_for_discovery_endpoint(&ep_8081)
        || (is_loopback_host(&host) && port_is_bindable(8081))
    {
        return Ok((ep_8081, false));
    }

    const CANDIDATE_API_PORTS: &[u16] = &[8080, 8082, 8083, 8084, 8085, 8086, 8087, 8088, 8089];
    for &port in CANDIDATE_API_PORTS {
        let candidate = ApiEndpoint {
            scheme: "http".to_string(),
            host: host.clone(),
            port,
        };
        if api_bridge_is_ready_for_discovery_endpoint(&candidate) {
            return Ok((candidate, false));
        }
        if is_loopback_host(&host) && port_is_bindable(port) {
            return Ok((candidate, false));
        }
    }
    let port = allocate_ephemeral_api_port().with_context(|| {
        format!(
            "no free API port found in {:?}, and ephemeral loopback port allocation failed",
            CANDIDATE_API_PORTS
        )
    })?;
    Ok((
        ApiEndpoint {
            scheme: "http".to_string(),
            host,
            port,
        },
        false,
    ))
}

pub(crate) fn init_api_port() -> Result<()> {
    let (endpoint, explicit) = resolve_api_endpoint_with_origin()?;
    let _ = RESOLVED_API_PORT_EXPLICIT.set(explicit);
    RESOLVED_API_ENDPOINT
        .set(endpoint)
        .map_err(|_| anyhow::anyhow!("API endpoint already resolved"))
}

fn resolve_headless_api_port_with(
    raw: Option<&OsStr>,
    compatible: impl Fn(u16) -> bool,
) -> Result<u16> {
    let Some(raw) = raw else {
        return Ok(0);
    };
    let raw = raw.to_string_lossy();
    let port = raw
        .trim()
        .parse::<u16>()
        .with_context(|| format!("FULLMAG_API_PORT must be a valid u16 port, got '{raw}'"))?;
    if port == 0 {
        return Ok(0);
    }
    if !compatible(port) {
        bail!("headless FULLMAG_API_PORT={port} must already serve a compatible fullmag-api");
    }
    Ok(port)
}

pub(crate) fn init_headless_api_port() -> Result<()> {
    if std::env::var_os("FULLMAG_API_PORT").is_none() {
        if let Some(endpoint) = configured_explicit_api_url()? {
            if !api_bridge_is_ready_explicit_endpoint(&endpoint) {
                bail!(
                    "headless FULLMAG_API_URL={} must already serve a compatible fullmag-api",
                    endpoint.base_url()
                );
            }
            let _ = RESOLVED_API_PORT_EXPLICIT.set(true);
            return RESOLVED_API_ENDPOINT
                .set(endpoint)
                .map_err(|_| anyhow::anyhow!("API endpoint already resolved"));
        }
    }
    let host = api_host_from_configured(std::env::var("FULLMAG_API_HOST").ok().as_deref());
    let port = resolve_headless_api_port_with(
        std::env::var_os("FULLMAG_API_PORT").as_deref(),
        |port| {
            ensure_transport_security_for_auth("http", &host).is_ok()
                && api_bridge_is_ready_explicit_endpoint(&ApiEndpoint {
                    scheme: "http".to_string(),
                    host: host.clone(),
                    port,
                })
        },
    )?;
    if port != 0 {
        ensure_transport_security_for_auth("http", &host)?;
    }
    init_api_port_explicit(port)
}

pub(crate) fn init_api_port_explicit(port: u16) -> Result<()> {
    let (scheme, host) = api_scheme_and_host();
    let _ = RESOLVED_API_PORT_EXPLICIT.set(true);
    RESOLVED_API_ENDPOINT
        .set(ApiEndpoint { scheme, host, port })
        .map_err(|_| anyhow::anyhow!("API endpoint already resolved"))
}

#[cfg(test)]
mod headless_api_port_tests {
    use std::ffi::OsStr;

    use super::resolve_headless_api_port_with;

    #[test]
    fn absent_headless_api_port_stays_disabled() {
        assert_eq!(resolve_headless_api_port_with(None, |_| false).unwrap(), 0);
    }

    #[test]
    fn explicit_zero_headless_api_port_stays_disabled() {
        assert_eq!(
            resolve_headless_api_port_with(Some(OsStr::new("0")), |_| false).unwrap(),
            0
        );
    }

    #[test]
    fn explicit_nonzero_headless_api_port_requires_compatible_api() {
        assert_eq!(
            resolve_headless_api_port_with(Some(OsStr::new("18233")), |port| port == 18233)
                .unwrap(),
            18233
        );
        let error =
            resolve_headless_api_port_with(Some(OsStr::new("18233")), |_| false).unwrap_err();
        assert!(error.to_string().contains("compatible fullmag-api"));
    }

    #[test]
    fn malformed_headless_api_port_fails_closed() {
        let error =
            resolve_headless_api_port_with(Some(OsStr::new("invalid")), |_| true).unwrap_err();
        assert!(error.to_string().contains("valid u16 port"));
    }
}

trait GuardedProcess {
    fn terminate(&mut self);
}

struct ChildProcess(std::process::Child);

impl GuardedProcess for ChildProcess {
    fn terminate(&mut self) {
        terminate_child_process(&mut self.0);
    }
}

struct BootstrapProcessGuard<P: GuardedProcess> {
    process: Option<P>,
}

impl<P: GuardedProcess> BootstrapProcessGuard<P> {
    fn new(process: P) -> Self {
        Self {
            process: Some(process),
        }
    }

    fn process_mut(&mut self) -> &mut P {
        self.process
            .as_mut()
            .expect("bootstrap process guard must own a process")
    }

    fn release(mut self) -> P {
        self.process
            .take()
            .expect("bootstrap process guard must own a process")
    }
}

impl<P: GuardedProcess> Drop for BootstrapProcessGuard<P> {
    fn drop(&mut self) {
        if let Some(mut process) = self.process.take() {
            process.terminate();
        }
    }
}

fn emit_owner_probe_process_started(api_pid: u32, api_port: u16) -> Result<()> {
    let mut output = std::io::stdout().lock();
    serde_json::to_writer(
        &mut output,
        &serde_json::json!({
            "schema":"fullmag.development-cli-owner-progress.v1",
            "event":"owned_api_started",
            "api_pid":api_pid,
            "api_port":api_port,
        }),
    )?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

/// Wait for the exact committed API child without allowing guard Drop to turn
/// an unknown result into a force termination.
pub(crate) struct ControlRoomGuard {
    web_port: Option<u16>,
    api_child: Option<GuardedApiProcess>,
    frontend_child: Option<Box<dyn GuardedProcess>>,
    window_bridge: Option<LocalAuthorizedWindowBridge>,
    terminal_failure_lifetime: Option<Box<dyn FnOnce()>>,
    stop_frontend_on_drop: bool,
    development_restart_origin: Option<String>,
}

enum GuardedApiProcess {
    Native(ChildProcess),
    Development(crate::development_api_supervisor::DevelopmentApiSupervisor),
    #[cfg(test)]
    Test(Box<dyn GuardedProcess>),
}

/// One validated UI intent consumed by the private native restart coordinator.
/// Candidate paths and accepted-store configuration are deliberately absent.
pub(crate) struct DevelopmentRestartInput<'a> {
    pub(crate) request: &'a fullmag_session::development_restart_transport::RestartRequest,
    pub(crate) candidate_bundle_root: &'a Path,
}

pub(crate) enum DevelopmentRestartProgress {
    CandidatePreparationStarted {
        helper_pid: u32,
        api_instance_id: String,
        ready_build_id: String,
        ready_source_sha256: String,
    },
    HandoffStaged {
        helper_pid: u32,
    },
    OldApiExited {
        pid: u32,
        exit_code: Option<i32>,
    },
    RestorePreparationHelperWaited {
        helper_pid: u32,
    },
    Replacement(crate::development_api_replacement::ReplacementLaunchEvent),
}

/// A replacement is ready only after the candidate owns the restored authoring
/// state and the completion acknowledgement has reopened admission.
pub(crate) struct CompletedDevelopmentRestart {
    pub(crate) new_api_instance_id: String,
    pub(crate) session_id: Option<String>,
    pub(crate) session_epoch: u64,
    pub(crate) scene_document_sha256: String,
    pub(crate) editor: serde_json::Value,
    pub(crate) workspace: serde_json::Value,
    pub(crate) project_document: serde_json::Value,
    pub(crate) accepted: fullmag_session::store::DevelopmentHandoffCommit,
    pub(crate) staged_acknowledgement: serde_json::Value,
    pub(crate) commit_acknowledgement: Option<serde_json::Value>,
    pub(crate) stage_helper_pid: u32,
    pub(crate) readback_helper_pid: Option<u32>,
    pub(crate) old_api_terminal: std::process::ExitStatus,
    pub(crate) replacement: crate::development_api_replacement::DevelopmentReplacementReceipt,
}

struct ColdIdleReservation {
    proof: Option<fullmag_runtime_control::development_cold_idle::ColdIdleProof>,
    retain_fence: bool,
}

impl ColdIdleReservation {
    fn new(proof: fullmag_runtime_control::development_cold_idle::ColdIdleProof) -> Self {
        Self {
            proof: Some(proof),
            retain_fence: false,
        }
    }

    fn proof(&self) -> Result<&fullmag_runtime_control::development_cold_idle::ColdIdleProof> {
        self.proof
            .as_ref()
            .context("cold idle reservation was already consumed")
    }

    fn retain_fence(&mut self) {
        self.retain_fence = true;
    }

    fn abort_before_commit(&mut self) -> Result<()> {
        self.retain_fence = true;
        self.proof
            .take()
            .context("cold idle reservation was already consumed")?
            .release_fence()
    }

    fn release_kernel_guards_retaining_fence(&mut self) {
        self.retain_fence = true;
        drop(self.proof.take());
    }
}

impl Drop for ColdIdleReservation {
    fn drop(&mut self) {
        let Some(proof) = self.proof.take() else {
            return;
        };
        if !self.retain_fence {
            if let Err(error) = proof.release_fence() {
                terminal_logger().emit(
                    TerminalLogSource::Cli,
                    format!("precommit cold idle abort could not confirm fence release: {error:#}"),
                );
            }
        }
    }
}

fn restart_lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn restart_canonical_uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok_and(|parsed| !parsed.is_nil() && parsed.to_string() == value)
}

fn validate_development_restart_request(
    request: &fullmag_session::development_restart_transport::RestartRequest,
) -> Result<()> {
    use fullmag_session::development_restart_transport::RESTART_REQUEST_SCHEMA;

    if request.schema != RESTART_REQUEST_SCHEMA
        || !restart_canonical_uuid(&request.request_id)
        || !restart_lower_hex(&request.status_token_sha256, 64)
        || !restart_canonical_uuid(&request.old_api_instance_id)
        || !restart_lower_hex(&request.generation_id, 32)
    {
        bail!("development restart request has invalid identity pins");
    }
    if request.session_id.as_ref().is_some_and(|session_id| {
        session_id.is_empty()
            || session_id.len() > 512
            || session_id.bytes().any(|byte| byte.is_ascii_control())
    }) || (request.session_id.is_none() && request.session_epoch != 0)
        || (request.session_id.is_some() && request.session_epoch == 0)
    {
        bail!("development restart request has invalid session pins");
    }
    if !request.editor.is_object()
        || !request.workspace.is_object()
        || !request.project_document.is_object()
    {
        bail!("development restart request must contain all three UI objects");
    }
    let request_value = serde_json::to_value(request)
        .context("unable to encode development restart request for size validation")?;
    if fullmag_session::canonical_json_bytes(&request_value).len() > 32 * 1024 * 1024 {
        bail!("development restart request exceeds the 32 MiB transport limit");
    }
    Ok(())
}

fn validate_restart_acquisition(
    request: &fullmag_session::development_restart_transport::RestartRequest,
    old_api_instance_id: &str,
    acquisition: &crate::development_api_owner::AuthoringAcquisition,
) -> Result<(Option<String>, u64)> {
    let workspace = acquisition.workspace();
    let observed = match workspace.get("state").and_then(serde_json::Value::as_str) {
        Some("no_session") => {
            if workspace
                .get("session_epoch")
                .and_then(serde_json::Value::as_u64)
                != Some(0)
            {
                bail!("empty acquired workspace has an invalid session epoch");
            }
            (None, 0)
        }
        Some("session") => {
            let identity = workspace
                .get("identity")
                .and_then(serde_json::Value::as_object)
                .context("acquired workspace identity is missing")?;
            if identity
                .get("api_instance_id")
                .and_then(serde_json::Value::as_str)
                != Some(old_api_instance_id)
            {
                bail!("acquired workspace is pinned to another API instance");
            }
            let session_id = identity
                .get("session_id")
                .and_then(serde_json::Value::as_str)
                .context("acquired session identity is missing")?;
            if session_id.is_empty()
                || session_id.len() > 512
                || session_id.bytes().any(|byte| byte.is_ascii_control())
                || !workspace
                    .get("scene_sha256")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|value| restart_lower_hex(value, 64))
            {
                bail!("acquired workspace session identity is invalid");
            }
            let epoch = identity
                .get("session_epoch")
                .and_then(serde_json::Value::as_u64)
                .context("acquired session epoch is missing")?;
            (Some(session_id.to_owned()), epoch)
        }
        _ => bail!("acquired workspace has an unknown state"),
    };
    if request.old_api_instance_id.as_str() != old_api_instance_id
        || request.session_id.as_deref() != observed.0.as_deref()
        || request.session_epoch != observed.1
    {
        bail!("restart request no longer matches the acquired authoring identity");
    }
    Ok(observed)
}

fn emit_replacement_probe_progress(
    event: crate::development_api_replacement::ReplacementLaunchEvent,
) {
    use crate::development_api_replacement::ReplacementLaunchEvent;
    let mut frame = match event {
        ReplacementLaunchEvent::CandidateOwnerHelperWaited { pid } => serde_json::json!({
            "event":"candidate_owner_helper_waited", "pid":pid,"waited":true,"exit_code":0
        }),
        ReplacementLaunchEvent::ApiStarted { pid, port } => serde_json::json!({
            "event":"replacement_api_started", "pid":pid,"api_port":port,"waited":false
        }),
    };
    frame["schema"] = serde_json::json!("fullmag.development-cli-replacement-progress.v1");
    println!("{frame}");
}

fn emit_development_restart_probe_progress(event: DevelopmentRestartProgress) {
    match event {
        DevelopmentRestartProgress::CandidatePreparationStarted {
            helper_pid,
            api_instance_id,
            ready_build_id,
            ready_source_sha256,
        } => {
            println!(
                "{}",
                serde_json::json!({
                    "schema":"fullmag.development-cli-candidate-preparation-progress.v1",
                    "event":"started",
                    "helper_pid":helper_pid,
                    "api_instance_id":api_instance_id,
                    "ready_build_id":ready_build_id,
                    "ready_source_sha256":ready_source_sha256,
                })
            );
            let _ = std::io::stdout().flush();
        }
        DevelopmentRestartProgress::HandoffStaged { helper_pid } => println!(
            "{}",
            serde_json::json!({
                "schema":"fullmag.development-cli-restart-progress.v1",
                "event":"handoff_staged",
                "helper_pid":helper_pid,
                "waited":true,
                "exit_code":0,
            })
        ),
        DevelopmentRestartProgress::OldApiExited { pid, exit_code } => println!(
            "{}",
            serde_json::json!({
                "schema":"fullmag.development-cli-owned-api-exit.v1",
                "api_pid":pid,"waited":true,"exit_code":exit_code,
                "durable_commit_reconciled":true,
            })
        ),
        DevelopmentRestartProgress::RestorePreparationHelperWaited { helper_pid } => println!(
            "{}",
            serde_json::json!({
                "schema":"fullmag.development-cli-replacement-progress.v1",
                "event":"restore_preparation_helper_waited","pid":helper_pid,
                "waited":true,"exit_code":0,
            })
        ),
        DevelopmentRestartProgress::Replacement(event) => emit_replacement_probe_progress(event),
    }
}

impl GuardedProcess for GuardedApiProcess {
    fn terminate(&mut self) {
        match self {
            Self::Native(child) => child.terminate(),
            Self::Development(supervisor) => {
                if let Err(error) = supervisor.shutdown() {
                    terminal_logger().emit(TerminalLogSource::Cli,
                        format!("development API shutdown outcome is unknown; process retained: {error:#}"));
                }
            }
            #[cfg(test)]
            Self::Test(child) => child.terminate(),
        }
    }
}

impl ControlRoomGuard {
    pub fn inactive() -> Self {
        Self {
            web_port: None,
            api_child: None,
            frontend_child: None,
            window_bridge: None,
            terminal_failure_lifetime: None,
            stop_frontend_on_drop: false,
            development_restart_origin: None,
        }
    }

    pub fn active(
        web_port: u16,
        api_child: Option<std::process::Child>,
        frontend_child: Option<std::process::Child>,
    ) -> Self {
        let stop_frontend_on_drop = frontend_child.is_some();
        Self {
            web_port: Some(web_port),
            api_child: api_child.map(|child| GuardedApiProcess::Native(ChildProcess(child))),
            frontend_child: frontend_child
                .map(|child| Box::new(ChildProcess(child)) as Box<dyn GuardedProcess>),
            window_bridge: None,
            terminal_failure_lifetime: None,
            stop_frontend_on_drop,
            development_restart_origin: None,
        }
    }

    pub(crate) fn attach_window_bridge(&mut self, bridge: LocalAuthorizedWindowBridge) {
        self.window_bridge = Some(bridge);
    }

    pub(crate) fn adopt_development_owner(
        &mut self,
        owner: crate::development_api_owner::OwnedDevelopmentApi,
    ) -> Result<()> {
        match self.api_child.as_ref() {
            Some(GuardedApiProcess::Native(child)) if child.0.id() == owner.child_pid() => {}
            _ => bail!("development supervisor requires the exact owned API child"),
        }
        let Some(GuardedApiProcess::Native(child)) = self.api_child.take() else {
            bail!("owned development API changed before adoption");
        };
        let supervisor =
            crate::development_api_supervisor::DevelopmentApiSupervisor::new(child.0, owner)?;
        self.api_child = Some(GuardedApiProcess::Development(supervisor));
        Ok(())
    }

    fn development_supervisor_mut(
        &mut self,
    ) -> Result<&mut crate::development_api_supervisor::DevelopmentApiSupervisor> {
        match self.api_child.as_mut() {
            Some(GuardedApiProcess::Development(supervisor)) => Ok(supervisor),
            _ => bail!("development API supervisor is not adopted"),
        }
    }

    pub(crate) fn development_restart_scope(&self) -> Option<(PathBuf, String, String, String)> {
        match self.api_child.as_ref() {
            Some(GuardedApiProcess::Development(supervisor))
                if supervisor.state()
                    == crate::development_api_supervisor::DevelopmentApiSupervisorState::Running =>
            {
                Some(supervisor.owner().restart_transport_scope())
            }
            _ => None,
        }
    }

    pub(crate) fn start_development_candidate_preparation(
        &self,
        root: &Path,
        identity: crate::development_api_owner::CandidatePreparationIdentity,
    ) -> Result<crate::development_api_owner::CandidatePreparationJob> {
        match self.api_child.as_ref() {
            Some(GuardedApiProcess::Development(supervisor))
                if supervisor.state()
                    == crate::development_api_supervisor::DevelopmentApiSupervisorState::Running =>
            {
                supervisor
                    .owner()
                    .start_candidate_preparation(root, identity)
            }
            _ => bail!("candidate preparation requires the running owned API"),
        }
    }

    pub(crate) fn poll_development_candidate_preparation(
        &self,
        root: &Path,
        job: &mut crate::development_api_owner::CandidatePreparationJob,
    ) -> crate::development_api_owner::CandidatePreparationPoll {
        match self.api_child.as_ref() {
            Some(GuardedApiProcess::Development(supervisor))
                if supervisor.state()
                    == crate::development_api_supervisor::DevelopmentApiSupervisorState::Running
                    && supervisor.owner().api_instance_id() == job.identity.api_instance_id =>
            {
                supervisor.owner().poll_candidate_preparation(root, job)
            }
            _ => {
                job.cancel();
                match job.drain_after_cancel() {
                    Ok(true) => {
                        crate::development_api_owner::CandidatePreparationPoll::Unavailable
                    }
                    Ok(false) if job.cleanup_unconfirmed() => {
                        crate::development_api_owner::CandidatePreparationPoll::Unconfirmed
                    }
                    Ok(false) | Err(_) if job.helper_pid().is_some() => {
                        crate::development_api_owner::CandidatePreparationPoll::Pending
                    }
                    Ok(false) | Err(_) => {
                        crate::development_api_owner::CandidatePreparationPoll::Unavailable
                    }
                }
            }
        }
    }

    pub(crate) fn development_consumer_status(
        &self,
    ) -> Result<crate::development_api_owner::ConsumerReadinessStatus> {
        match self.api_child.as_ref() {
            Some(GuardedApiProcess::Development(supervisor))
                if supervisor.state()
                    == crate::development_api_supervisor::DevelopmentApiSupervisorState::Running =>
            {
                supervisor.owner().consumer_status()
            }
            _ => bail!("consumer readiness requires the running owned API"),
        }
    }

    pub(crate) fn confirm_development_consumer_readiness(
        &self,
        candidate: Option<&crate::development_api_owner::SelectedDevelopmentCandidate>,
    ) -> Result<crate::development_api_owner::ConsumerReadinessStatus> {
        match self.api_child.as_ref() {
            Some(GuardedApiProcess::Development(supervisor))
                if supervisor.state()
                    == crate::development_api_supervisor::DevelopmentApiSupervisorState::Running =>
            {
                supervisor.owner().confirm_consumer_readiness(candidate)
            }
            _ => bail!("consumer readiness requires the running owned API"),
        }
    }

    pub(crate) fn restart_failure_is_precommit(&self, old_api_instance_id: &str) -> bool {
        match self.api_child.as_ref() {
            Some(GuardedApiProcess::Development(supervisor)) => {
                supervisor.owner().api_instance_id() == old_api_instance_id
                    && matches!(
                        supervisor.state(),
                        crate::development_api_supervisor::DevelopmentApiSupervisorState::Running
                            | crate::development_api_supervisor::DevelopmentApiSupervisorState::CommitNotSent
                    )
            }
            _ => false,
        }
    }

    pub(crate) fn restart_failed_after_precommit_exit(&self, old_api_instance_id: &str) -> bool {
        matches!(self.api_child.as_ref(), Some(GuardedApiProcess::Development(supervisor))
            if supervisor.owner().api_instance_id() == old_api_instance_id
                && supervisor.state() == crate::development_api_supervisor::DevelopmentApiSupervisorState::ExitedBeforeCommit)
    }

    pub(crate) fn retains_unknown_development_custody(&self) -> bool {
        matches!(self.api_child.as_ref(), Some(GuardedApiProcess::Development(supervisor))
            if supervisor.is_outcome_unknown())
    }

    pub(crate) fn enable_development_restart_transport(&mut self, web_port: u16) -> Result<()> {
        if web_port == 0 || self.development_restart_scope().is_none() {
            bail!("development restart transport requires an owned managed API and UI port");
        }
        self.development_restart_origin = Some(format!("http://localhost:{web_port}"));
        Ok(())
    }

    fn replace_with_committed_candidate(
        &mut self,
        repo_root: &Path,
        prepared: &crate::development_api_owner::PreparedDevelopmentRestore,
        api_port: u16,
        log: fs::File,
        observe: impl FnMut(crate::development_api_replacement::ReplacementLaunchEvent),
    ) -> Result<crate::development_api_replacement::DevelopmentReplacementReceipt> {
        let restart_origin = self.development_restart_origin.clone();
        let mut restored = crate::development_api_replacement::launch_committed_replacement(
            self.development_supervisor_mut()?,
            repo_root,
            prepared,
            api_port,
            log,
            restart_origin.as_deref(),
            observe,
        )?;
        self.api_child = Some(GuardedApiProcess::Development(restored.supervisor));
        restored.receipt.completion = self
            .development_supervisor_mut()?
            .complete_restored_handoff(&mut restored.acquisition, prepared)?;
        Ok(restored.receipt)
    }

    /// Execute one validated UI intent while retaining custody of the exact
    /// development API process. The candidate and accepted-store roots are
    /// supplied only by the native launcher, never by the request payload.
    pub(crate) fn restart_development_api(
        &mut self,
        repo_root: &Path,
        input: DevelopmentRestartInput<'_>,
        timeout: Duration,
        observe: impl FnMut(DevelopmentRestartProgress),
    ) -> Result<CompletedDevelopmentRestart> {
        self.restart_development_api_inner(repo_root, input, timeout, false, || Ok(()), observe)
    }

    pub(crate) fn restart_development_api_with_quiescence(
        &mut self,
        repo_root: &Path,
        input: DevelopmentRestartInput<'_>,
        timeout: Duration,
        quiesce_observers: impl FnMut() -> Result<()>,
        observe: impl FnMut(DevelopmentRestartProgress),
    ) -> Result<CompletedDevelopmentRestart> {
        self.restart_development_api_inner(
            repo_root,
            input,
            timeout,
            false,
            quiesce_observers,
            observe,
        )
    }

    /// The only acknowledgement-discarding coordinator entry point is a
    /// managed diagnostic probe. Production request consumers use the normal
    /// one-shot method above.
    pub(crate) fn restart_development_api_lost_ack_probe(
        &mut self,
        repo_root: &Path,
        input: DevelopmentRestartInput<'_>,
        timeout: Duration,
        observe: impl FnMut(DevelopmentRestartProgress),
    ) -> Result<CompletedDevelopmentRestart> {
        if std::env::var("FULLMAG_DEVELOPMENT_OWNER_PROBE").as_deref() != Ok("1")
            || std::env::var("FULLMAG_DEVELOPMENT_OWNER_PROBE_LOST_ACK").as_deref() != Ok("1")
            || std::env::var("FULLMAG_DEVELOPMENT_OWNER_PROBE_REPLACEMENT").as_deref() != Ok("1")
        {
            bail!("lost-ack restart requires the managed native replacement probe");
        }
        self.restart_development_api_inner(repo_root, input, timeout, true, || Ok(()), observe)
    }

    fn restart_development_api_inner(
        &mut self,
        repo_root: &Path,
        input: DevelopmentRestartInput<'_>,
        timeout: Duration,
        discard_acknowledgement: bool,
        mut quiesce_observers: impl FnMut() -> Result<()>,
        mut observe: impl FnMut(DevelopmentRestartProgress),
    ) -> Result<CompletedDevelopmentRestart> {
        validate_development_restart_request(input.request)?;
        if !input.candidate_bundle_root.is_absolute() {
            bail!("replacement candidate must be selected by the native launcher");
        }

        let (old_api_instance_id, mut acquisition) = {
            let supervisor = self.development_supervisor_mut()?;
            if supervisor.state()
                != crate::development_api_supervisor::DevelopmentApiSupervisorState::Running
            {
                bail!("development restart requires the running owned API supervisor");
            }
            let owner = supervisor.owner();
            let old_api_instance_id = owner.api_instance_id().to_owned();
            if old_api_instance_id.as_str() != input.request.old_api_instance_id.as_str() {
                bail!("restart request is pinned to another API instance");
            }
            let nonce = uuid::Uuid::new_v4().to_string();
            (old_api_instance_id, owner.acquire(&nonce)?)
        };

        let (old_session_id, old_session_epoch) =
            validate_restart_acquisition(input.request, &old_api_instance_id, &acquisition)?;
        let frontend_payload = serde_json::json!({
            "api_instance_id": old_api_instance_id,
            "session_id": old_session_id,
            "session_epoch": old_session_epoch,
            "editor": input.request.editor,
            "workspace": input.request.workspace,
            "project_document": input.request.project_document,
        });
        let staged =
            acquisition.stage_handoff(repo_root, input.candidate_bundle_root, &frontend_payload)?;
        if staged.acknowledgement["binding"]["generation_id"].as_str()
            != Some(input.request.generation_id.as_str())
            || staged.acknowledgement["binding"]["api_instance_id"].as_str()
                != Some(old_api_instance_id.as_str())
        {
            bail!("restart request generation does not match the acquired API owner");
        }
        observe(DevelopmentRestartProgress::HandoffStaged {
            helper_pid: staged.helper_pid,
        });

        let state_root = runtime_state_root(repo_root);
        let store_root = fullmag_runtime_control::accepted_store::configured_submit_store_root(
            repo_root,
            &state_root,
        )
        .context("development restart requires the configured scoped accepted store")?;
        let proof = acquisition.acquire_cold_idle(&staged, &store_root)?;
        let mut reservation = ColdIdleReservation::new(proof);
        // Both authoring admission and accepted work are frozen before an
        // observer can acknowledge idle pause. A refusal releases only this
        // uncommitted reservation and leaves computation untouched.
        if let Err(error) = quiesce_observers() {
            if let Err(abort_error) = reservation.abort_before_commit() {
                self.development_supervisor_mut()?.retain_unknown_outcome();
                return Err(error.context(format!(
                    "observer pause refused and precommit fence abort is unconfirmed: {abort_error:#}"
                )));
            }
            return Err(error);
        }

        let outcome = {
            let supervisor = self.development_supervisor_mut()?;
            reservation.retain_fence();
            if discard_acknowledgement {
                supervisor.commit_and_wait_lost_ack_probe(
                    repo_root,
                    &mut acquisition,
                    &staged,
                    reservation.proof()?,
                    &store_root,
                    timeout,
                )
            } else {
                supervisor.commit_and_wait(
                    repo_root,
                    &mut acquisition,
                    &staged,
                    reservation.proof()?,
                    &store_root,
                    timeout,
                )
            }
        };
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                let state = self.development_supervisor_mut()?.state();
                let definitely_unsent = matches!(
                    state,
                    crate::development_api_supervisor::DevelopmentApiSupervisorState::Running
                        | crate::development_api_supervisor::DevelopmentApiSupervisorState::CommitNotSent
                        | crate::development_api_supervisor::DevelopmentApiSupervisorState::ExitedBeforeCommit
                );
                if definitely_unsent {
                    if let Err(release_error) = reservation.abort_before_commit() {
                        self.development_supervisor_mut()?.retain_unknown_outcome();
                        return Err(error.context(format!(
                            "cold commit was not sent, but explicit fence abort was not confirmed: {release_error:#}"
                        )));
                    }
                }
                return Err(error);
            }
        };
        observe(DevelopmentRestartProgress::OldApiExited {
            pid: self.development_supervisor_mut()?.owner().child_pid(),
            exit_code: outcome.terminal.code(),
        });

        let prepared = self
            .development_supervisor_mut()?
            .prepare_committed_restore(
                repo_root,
                &acquisition,
                &staged,
                reservation.proof()?,
                &store_root,
                outcome.acknowledgement.as_ref(),
            )?;
        observe(DevelopmentRestartProgress::RestorePreparationHelperWaited {
            helper_pid: prepared.helper_pid(),
        });
        let editor = prepared.editor().clone();
        let workspace = prepared.workspace().clone();
        let project_document = prepared.project_document().clone();
        let old_api_terminal = outcome.terminal;
        let accepted = outcome.accepted;
        let commit_acknowledgement = outcome.acknowledgement;
        let readback_helper_pid = outcome.readback_helper_pid;
        let stage_helper_pid = staged.helper_pid;
        let staged_acknowledgement = staged.acknowledgement.clone();

        // The API exit and accepted record are now confirmed. Release only the
        // kernel reservations before starting the replacement; the durable
        // fence remains until its authenticated completion acknowledgement.
        drop(acquisition);
        reservation.release_kernel_guards_retaining_fence();

        let replacement_log_path = fullmag_session::repository_path::checked_path(
            &state_root,
            &format!("development-restart-{}.log", uuid::Uuid::new_v4().simple()),
        )?;
        let replacement_log = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(replacement_log_path)
            .context("unable to create the replacement API log")?;
        let replacement = self.replace_with_committed_candidate(
            repo_root,
            &prepared,
            api_port(),
            replacement_log,
            |event| observe(DevelopmentRestartProgress::Replacement(event)),
        )?;
        let endpoint = api_endpoint();
        pin_verified_api_auth_target(
            &endpoint.scheme,
            &endpoint.host,
            endpoint.port,
            &replacement.api_instance_id,
        );

        Ok(CompletedDevelopmentRestart {
            new_api_instance_id: replacement.api_instance_id.clone(),
            session_id: replacement.session_id.clone(),
            session_epoch: replacement.session_epoch,
            scene_document_sha256: replacement.scene_sha256.clone(),
            editor,
            workspace,
            project_document,
            accepted,
            staged_acknowledgement,
            commit_acknowledgement,
            stage_helper_pid,
            readback_helper_pid,
            old_api_terminal,
            replacement,
        })
    }

    pub fn retain_terminal_failure_until_close(&mut self, wait_for_close: impl FnOnce() + 'static) {
        if self.api_child.is_none() && self.frontend_child.is_none() {
            return;
        }
        self.terminal_failure_lifetime = Some(Box::new(wait_for_close));
    }

    #[cfg(test)]
    fn active_for_test(
        api_child: Option<Box<dyn GuardedProcess>>,
        frontend_child: Option<Box<dyn GuardedProcess>>,
    ) -> Self {
        Self {
            web_port: None,
            api_child: api_child.map(GuardedApiProcess::Test),
            frontend_child,
            window_bridge: None,
            terminal_failure_lifetime: None,
            stop_frontend_on_drop: false,
            development_restart_origin: None,
        }
    }
}

impl Drop for ControlRoomGuard {
    fn drop(&mut self) {
        if let Some(wait_for_close) = self.terminal_failure_lifetime.take() {
            wait_for_close();
        }
        drop(self.window_bridge.take());
        let stop_frontend_on_drop = self.stop_frontend_on_drop;
        if let Some(mut child) = self.frontend_child.take() {
            child.terminate();
        }
        if let Some(mut child) = self.api_child.take() {
            child.terminate();
        }
        if !stop_frontend_on_drop {
            return;
        }
        let Some(web_port) = self.web_port else {
            return;
        };
        terminal_logger().emit(
            TerminalLogSource::Cli,
            format!("tearing down control room (port {web_port})"),
        );
        stop_control_room_frontend_processes(web_port);
    }
}

fn control_room_launch_signature(dev_mode: bool, api_base_url: &str) -> String {
    let mode = if dev_mode { "dev" } else { "static" };
    format!("{mode}\n{}", api_base_url.trim_end_matches('/'))
}

fn packaged_install_root(self_exe: &Path) -> Option<PathBuf> {
    let bin_dir = self_exe.parent()?;
    if !bin_dir
        .file_name()?
        .to_string_lossy()
        .eq_ignore_ascii_case("bin")
    {
        return None;
    }
    let install_root = bin_dir.parent()?.to_path_buf();
    (install_root.join(".fullmag").is_dir()
        || install_root.join("web").is_dir()
        || fullmag_runtime_control::python_runtime::packaged_windows_python(&install_root)
            .is_some())
    .then_some(install_root)
}

/// Return the writable per-user state directory used by the launcher.
///
/// Source checkouts keep the historical `.fullmag` directory in the checkout,
/// while installed bundles must never try to write beside binaries under
/// `Program Files` (or another read-only prefix).  `FULLMAG_STATE_ROOT` is an
/// explicit escape hatch for managed deployments and tests.
pub(crate) fn runtime_state_root(root: &Path) -> PathBuf {
    if let Some(configured) = fullmag_runtime_control::python_runtime::validated_state_override(
        std::env::var_os("FULLMAG_STATE_ROOT").map(PathBuf::from),
    )
    .expect("Fullmag state configuration is invalid")
    {
        return configured;
    }
    if let Some(state) = fullmag_runtime_control::python_runtime::packaged_windows_state_root(root)
        .expect("Windows package requires a configured per-user state directory")
    {
        return state;
    }

    let packaged = std::env::current_exe()
        .ok()
        .and_then(|path| packaged_install_root(&path))
        .is_some_and(|install_root| install_root == root);
    if !packaged {
        return root.join(".fullmag");
    }

    #[cfg(windows)]
    {
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local_app_data).join("Fullmag");
        }
        if let Some(user_profile) = std::env::var_os("USERPROFILE") {
            return PathBuf::from(user_profile)
                .join("AppData")
                .join("Local")
                .join("Fullmag");
        }
    }

    #[cfg(not(windows))]
    {
        if let Some(state_home) = std::env::var_os("XDG_STATE_HOME") {
            return PathBuf::from(state_home).join("fullmag");
        }
        if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
            return PathBuf::from(data_home).join("fullmag");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".local")
                .join("state")
                .join("fullmag");
        }
    }

    std::env::temp_dir().join("fullmag")
}

#[cfg(test)]
mod control_room_guard_tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::process::{Command as ProcessCommand, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::command_exists;
    use super::{
        api_openapi_response_is_compatible, browser_control_room_assets, browser_open_args,
        control_room_launch_signature, packaged_install_root, wait_for_api_ready,
        BootstrapProcessGuard, ControlRoomGuard, GuardedProcess,
    };
    use std::process::Command as TestCommand;

    struct RecordingProcess {
        events: Arc<Mutex<Vec<&'static str>>>,
        label: &'static str,
    }

    impl GuardedProcess for RecordingProcess {
        fn terminate(&mut self) {
            self.events.lock().unwrap().push(self.label);
        }
    }

    #[test]
    fn reused_frontend_is_not_stopped_on_drop() {
        let guard = ControlRoomGuard::active(3100, None, None);

        assert!(!guard.stop_frontend_on_drop);
    }

    #[test]
    fn frontend_reuse_signature_tracks_mode_and_api_target() {
        assert_ne!(
            control_room_launch_signature(true, "http://localhost:8080"),
            control_room_launch_signature(true, "http://localhost:8081"),
        );
        assert_ne!(
            control_room_launch_signature(true, "http://localhost:8081"),
            control_room_launch_signature(false, "http://localhost:8081"),
        );
    }

    #[test]
    fn wsl_windows_opener_uses_cmd_start_syntax() {
        assert_eq!(
            browser_open_args(
                "/mnt/c/Windows/System32/cmd.exe",
                "http://172.17.101.240:3100/",
            ),
            vec![
                "/C".to_string(),
                "start".to_string(),
                "".to_string(),
                "http://172.17.101.240:3100/".to_string(),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn native_windows_command_lookup_finds_cmd() {
        assert!(command_exists("cmd.exe"));
    }

    #[test]
    fn terminal_failure_lifetime_precedes_owned_process_termination() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let mut guard = ControlRoomGuard::active_for_test(
            Some(Box::new(RecordingProcess {
                events: Arc::clone(&events),
                label: "api-terminated",
            })),
            Some(Box::new(RecordingProcess {
                events: Arc::clone(&events),
                label: "frontend-terminated",
            })),
        );
        let failure_events = Arc::clone(&events);
        guard.retain_terminal_failure_until_close(move || {
            failure_events.lock().unwrap().push("explicit-close");
        });

        drop(guard);

        assert_eq!(
            *events.lock().unwrap(),
            vec!["explicit-close", "frontend-terminated", "api-terminated"]
        );
    }

    #[test]
    fn ordinary_owned_process_cleanup_does_not_wait_for_failure_close() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let guard = ControlRoomGuard::active_for_test(
            Some(Box::new(RecordingProcess {
                events: Arc::clone(&events),
                label: "api-terminated",
            })),
            None,
        );

        drop(guard);

        assert_eq!(*events.lock().unwrap(), vec!["api-terminated"]);
    }

    #[test]
    fn bootstrap_process_guard_terminates_unreleased_processes_only() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let guard = BootstrapProcessGuard::new(RecordingProcess {
            events: Arc::clone(&events),
            label: "bootstrap-terminated",
        });

        drop(guard);
        assert_eq!(*events.lock().unwrap(), vec!["bootstrap-terminated"]);

        events.lock().unwrap().clear();
        let guard = BootstrapProcessGuard::new(RecordingProcess {
            events: Arc::clone(&events),
            label: "released-process",
        });
        let mut released = guard.release();

        assert!(events.lock().unwrap().is_empty());
        released.terminate();
        assert_eq!(*events.lock().unwrap(), vec!["released-process"]);
    }

    #[test]
    fn api_reuse_rejects_health_only_or_stale_openapi_responses() {
        let stale = concat!(
            "HTTP/1.1 200 OK\r\n",
            "x-api-contract-version: 1.0.0\r\n\r\n",
            "{\"paths\":{",
            "\"/v2/sessions/current/model/scene\":{},",
            "\"/v2/sessions/current/data/mesh-region-memberships\":{},",
            "\"/v2/sessions/current/simulation/objects/{object_id}/metrics\":{}",
            "},\"x-fullmag-study-primitive-stage-kinds\":",
            "[\"relax\",\"run\",\"change_device\"]}",
        );
        assert!(!api_openapi_response_is_compatible(stale));

        let identity = fullmag_build_info::identity();
        let current = format!(
            concat!(
                "HTTP/1.1 200 OK\r\n",
                "x-api-contract-version: 1.0.0\r\n\r\n",
                "{{\"paths\":{{",
                "\"/v2/sessions/current/model/scene\":{{}},",
                "\"/v2/sessions/current/data/mesh-region-memberships\":{{}},",
                "\"/v2/sessions/current/simulation/objects/{{object_id}}/metrics\":{{}}",
                "}},\"x-fullmag-study-primitive-stage-kinds\":",
                "[\"add_field_drive\",\"add_mask_field_drive\",\"update_mask_field_drive\",\"remove_field_drive\",\"table_autosave\",\"autosave\",\"fft_response\"],",
                "\"x-fullmag-build-identity\":{{",
                "\"built_at_utc\":\"{}\",",
                "\"git_commit\":\"{}\",",
                "\"worktree_state\":\"{}\",",
                "\"source_snapshot_sha256\":\"{}\"",
                "}}}}"
            ),
            identity.built_at_utc,
            identity.git_commit,
            identity.worktree_state,
            identity.source_snapshot_sha256,
        );
        if identity.source_snapshot_sha256 == "unknown" {
            assert!(!api_openapi_response_is_compatible(&current));
        } else {
            assert!(api_openapi_response_is_compatible(&current));
        }

        let foreign = current.replacen(identity.git_commit, &"0".repeat(40), 1);
        assert!(!api_openapi_response_is_compatible(&foreign));

        let mismatched_snapshot = if identity.source_snapshot_sha256 == "0".repeat(64) {
            "1".repeat(64)
        } else {
            "0".repeat(64)
        };
        let foreign_snapshot =
            current.replacen(identity.source_snapshot_sha256, &mismatched_snapshot, 1);
        assert!(!api_openapi_response_is_compatible(&foreign_snapshot));

        let missing_identity = current
            .split_once(",\"x-fullmag-build-identity\"")
            .map(|(prefix, _)| format!("{prefix}}}"))
            .expect("fixture should contain build identity");
        assert!(!api_openapi_response_is_compatible(&missing_identity));
    }

    #[test]
    fn startup_wait_rejects_health_only_api_without_contract() {
        let listener = TcpListener::bind((std::net::Ipv4Addr::from(super::LOOPBACK_V4_OCTETS), 0))
            .expect("readiness fixture should bind");
        listener
            .set_nonblocking(true)
            .expect("readiness fixture should be nonblocking");
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = Arc::clone(&stop);
        let server = thread::spawn(move || {
            while !server_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut request = [0_u8; 4096];
                        let _ = stream.read(&mut request);
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                        );
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(_) => break,
                }
            }
        });
        let mut child = if cfg!(windows) {
            TestCommand::new("cmd.exe")
                .args(["/C", "ping -n 3 127.0.0.1 > NUL"])
                .spawn()
        } else {
            TestCommand::new("sh").args(["-c", "sleep 2"]).spawn()
        }
        .expect("readiness fixture child should start");

        let result = wait_for_api_ready(port, &mut child, Duration::from_millis(500));

        stop.store(true, Ordering::Release);
        let _ = child.kill();
        let _ = child.wait();
        let _ = server.join();

        assert!(
            result.is_err(),
            "health-only API must not be accepted as a compatible runtime: {result:?}"
        );
    }

    use super::TEST_AUTH_ENV_LOCK as AUTH_TEST_LOCK;

    #[test]
    fn api_auth_token_attaches_bearer_header_to_backend_probes_and_requests() {
        // Pure request formatting tests (no global env mutation needed).
        let unauth_bridge = super::build_api_bridge_probe_request(None);
        assert!(
            !unauth_bridge.to_ascii_lowercase().contains("authorization:"),
            "unauthenticated bridge probe must omit Authorization: {unauth_bridge}"
        );
        let unauth_openapi = super::build_api_openapi_probe_request(Some("   "));
        assert!(
            !unauth_openapi.to_ascii_lowercase().contains("authorization:"),
            "whitespace-only token must omit Authorization: {unauth_openapi}"
        );
        let invalid_crlf = super::build_api_openapi_probe_request(Some("bad\r\nX-Injected: 1"));
        assert!(
            !invalid_crlf.to_ascii_lowercase().contains("authorization:"),
            "CR/LF token must be rejected: {invalid_crlf}"
        );

        let auth_bridge = super::build_api_bridge_probe_request(Some("  cli-secret-token  "));
        assert!(
            auth_bridge.contains("Authorization: Bearer cli-secret-token\r\n"),
            "bridge probe must include trimmed Bearer token: {auth_bridge}"
        );
        let auth_openapi = super::build_api_openapi_probe_request(Some("cli-secret-token"));
        assert!(
            auth_openapi.contains("Authorization: Bearer cli-secret-token\r\n"),
            "OpenAPI probe must include Bearer token: {auth_openapi}"
        );

        // End-to-end loopback verification with FULLMAG_API_AUTH_TOKEN set.
        let _env_guard = AUTH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let previous = std::env::var_os(super::API_AUTH_TOKEN_ENV);
        let previous_host = std::env::var_os("FULLMAG_API_HOST");
        let previous_url = std::env::var_os("FULLMAG_API_URL");
        std::env::remove_var("FULLMAG_API_HOST");
        std::env::remove_var("FULLMAG_API_URL");
        std::env::set_var(super::API_AUTH_TOKEN_ENV, "  loopback-cli-token  ");
        super::clear_pinned_api_auth_target();

        let listener = TcpListener::bind((std::net::Ipv4Addr::from(super::LOOPBACK_V4_OCTETS), 0))
            .expect("auth probe listener should bind");
        let port = listener.local_addr().unwrap().port();
        let captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let captured_server = Arc::clone(&captured);
        let server = thread::spawn(move || {
            for _ in 0..3 {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0_u8; 4096];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    captured_server
                        .lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    );
                }
            }
        });

        let status_url = format!("http://127.0.0.1:{port}/v2/sessions/current/status");
        // Unpinned request MUST NOT attach Authorization.
        let unpinned_resp = super::with_api_auth_for_url(
            super::current_live_api_client().get(&status_url),
            &status_url,
        )
        .send()
        .expect("unpinned reqwest request should succeed");
        assert!(unpinned_resp.status().is_success());

        // Pin the verified (scheme, host, port, api_instance_id) target.
        super::pin_verified_api_auth_target("http", "127.0.0.1", port, "verified-inst-1");
        let _ = super::api_openapi_is_compatible_with_policy(port, true, true, None);
        let resp = super::with_api_auth_for_url(
            super::current_live_api_client().get(&status_url),
            &status_url,
        )
        .send()
        .expect("pinned reqwest with_api_auth_for_url request should succeed");
        assert!(resp.status().is_success());
        let _ = server.join();

        super::clear_pinned_api_auth_target();
        match previous {
            Some(val) => std::env::set_var(super::API_AUTH_TOKEN_ENV, val),
            None => std::env::remove_var(super::API_AUTH_TOKEN_ENV),
        }
        match previous_host {
            Some(val) => std::env::set_var("FULLMAG_API_HOST", val),
            None => std::env::remove_var("FULLMAG_API_HOST"),
        }
        match previous_url {
            Some(val) => std::env::set_var("FULLMAG_API_URL", val),
            None => std::env::remove_var("FULLMAG_API_URL"),
        }

        let requests = captured.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(
            !requests[0].to_ascii_lowercase().contains("authorization:"),
            "unpinned request MUST NOT attach Authorization: {}",
            requests[0]
        );
        assert!(
            !requests[0].to_ascii_lowercase().contains("x-fullmag-api-instance:"),
            "unpinned request MUST NOT attach x-fullmag-api-instance: {}",
            requests[0]
        );
        for req in &requests[1..] {
            assert!(
                req.to_ascii_lowercase()
                    .contains("authorization: bearer loopback-cli-token"),
                "pinned backend request missing expected Bearer header: {req}"
            );
        }
        assert!(
            requests[2]
                .to_ascii_lowercase()
                .contains("x-fullmag-api-instance: verified-inst-1"),
            "with_api_auth_for_url MUST attach x-fullmag-api-instance alongside Bearer: {}",
            requests[2]
        );
    }

    #[test]
    fn api_auth_token_never_sent_to_foreign_healthz_or_unpinned_discovery_listener() {
        let _env_guard = AUTH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let previous = std::env::var_os(super::API_AUTH_TOKEN_ENV);
        let previous_host = std::env::var_os("FULLMAG_API_HOST");
        let previous_url = std::env::var_os("FULLMAG_API_URL");
        let previous_instance = std::env::var_os("FULLMAG_API_INSTANCE_ID");
        let previous_scope = std::env::var_os(super::live_publisher_scope::ATTACHED_SCOPE_ENV);
        std::env::remove_var("FULLMAG_API_HOST");
        std::env::remove_var("FULLMAG_API_URL");
        std::env::remove_var("FULLMAG_API_INSTANCE_ID");
        std::env::remove_var(super::live_publisher_scope::ATTACHED_SCOPE_ENV);
        std::env::set_var(super::API_AUTH_TOKEN_ENV, "cli-secret-must-not-leak");
        super::clear_pinned_api_auth_target();

        // 1. A foreign server that answers HTTP 200 on /healthz without Fullmag's
        //    /healthz payload/identity MUST NEVER receive Authorization under any probe mode.
        let foreign_listener =
            TcpListener::bind((std::net::Ipv4Addr::from(super::LOOPBACK_V4_OCTETS), 0))
                .expect("foreign listener should bind");
        foreign_listener.set_nonblocking(true).unwrap();
        let foreign_port = foreign_listener.local_addr().unwrap().port();
        let foreign_stop = Arc::new(AtomicBool::new(false));
        let foreign_stop_srv = Arc::clone(&foreign_stop);
        let foreign_captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let foreign_captured_srv = Arc::clone(&foreign_captured);
        let foreign_server = thread::spawn(move || {
            while !foreign_stop_srv.load(Ordering::Acquire) {
                match foreign_listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut buf = [0_u8; 4096];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        foreign_captured_srv
                            .lock()
                            .unwrap()
                            .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
                        );
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        assert!(!super::api_is_ready(foreign_port));
        assert!(!super::api_bridge_is_ready_for_discovery(foreign_port));
        assert!(!super::api_bridge_is_ready_explicit(foreign_port));
        assert!(!super::api_bridge_is_ready_for_startup(foreign_port, None));

        foreign_stop.store(true, Ordering::Release);
        let _ = foreign_server.join();
        {
            let requests = foreign_captured.lock().unwrap();
            assert!(!requests.is_empty(), "foreign server should have seen /healthz probes");
            for req in requests.iter() {
                assert!(
                    req.starts_with("GET /healthz "),
                    "foreign /healthz listener must not receive follow-up probes: {req}"
                );
                assert!(
                    !req.to_ascii_lowercase().contains("authorization:"),
                    "foreign /healthz listener MUST NEVER receive Authorization header: {req}"
                );
            }
        }

        // 2. Even a listener that mimics Fullmag's /healthz headers + JSON on an
        //    explicit loopback HTTP port MUST NEVER receive Authorization during
        //    discovery OR explicit reuse WITHOUT a matching trusted launcher
        //    FULLMAG_API_INSTANCE_ID. Only when FULLMAG_API_INSTANCE_ID matches
        //    the /healthz instance on the same keep-alive socket may Bearer be sent.
        let spoof_instance = "55555555-6666-4777-8888-999999999999";
        let spoof_listener =
            TcpListener::bind((std::net::Ipv4Addr::from(super::LOOPBACK_V4_OCTETS), 0))
                .expect("spoof listener should bind");
        spoof_listener.set_nonblocking(true).unwrap();
        let spoof_port = spoof_listener.local_addr().unwrap().port();
        let spoof_stop = Arc::new(AtomicBool::new(false));
        let spoof_stop_srv = Arc::clone(&spoof_stop);
        let spoof_captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let spoof_captured_srv = Arc::clone(&spoof_captured);
        let spoof_server = thread::spawn(move || {
            while !spoof_stop_srv.load(Ordering::Acquire) {
                match spoof_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
                        loop {
                            let mut buf = [0_u8; 4096];
                            let n = match stream.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => n,
                            };
                            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                            let is_healthz = req.starts_with("GET /healthz ");
                            let client_wants_close = req
                                .to_ascii_lowercase()
                                .contains("connection: close");
                            spoof_captured_srv.lock().unwrap().push(req);
                            if is_healthz {
                                let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                                let conn = if client_wants_close { "close" } else { "keep-alive" };
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {spoof_instance}\r\nContent-Length: {}\r\nConnection: {conn}\r\n\r\n{}",
                                    body.len(),
                                    body
                                );
                                let _ = stream.write_all(resp.as_bytes());
                                if client_wants_close {
                                    break;
                                }
                            } else {
                                let _ = stream.write_all(
                                    b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                                );
                                break;
                            }
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        assert!(super::api_is_ready(spoof_port));
        assert!(!super::api_bridge_is_ready_for_discovery(spoof_port));

        // Explicit loopback HTTP reuse WITHOUT trusted FULLMAG_API_INSTANCE_ID MUST
        // fail closed after /healthz and NEVER transmit Authorization: Bearer!
        assert!(!super::api_bridge_is_ready_explicit(spoof_port));
        assert!(super::pinned_api_auth_instance_for_url(&format!(
            "http://127.0.0.1:{spoof_port}/v2/platform/openapi.json"
        ))
        .is_none());

        // With matching trusted FULLMAG_API_INSTANCE_ID, explicit loopback HTTP
        // verifies /healthz == expected first and then sends Bearer on the same socket.
        std::env::set_var("FULLMAG_API_INSTANCE_ID", spoof_instance);
        assert!(!super::api_bridge_is_ready_explicit(spoof_port));

        spoof_stop.store(true, Ordering::Release);
        let _ = spoof_server.join();

        super::clear_pinned_api_auth_target();
        match previous {
            Some(val) => std::env::set_var(super::API_AUTH_TOKEN_ENV, val),
            None => std::env::remove_var(super::API_AUTH_TOKEN_ENV),
        }
        match previous_host {
            Some(val) => std::env::set_var("FULLMAG_API_HOST", val),
            None => std::env::remove_var("FULLMAG_API_HOST"),
        }
        match previous_url {
            Some(val) => std::env::set_var("FULLMAG_API_URL", val),
            None => std::env::remove_var("FULLMAG_API_URL"),
        }
        match previous_instance {
            Some(val) => std::env::set_var("FULLMAG_API_INSTANCE_ID", val),
            None => std::env::remove_var("FULLMAG_API_INSTANCE_ID"),
        }
        match previous_scope {
            Some(val) => std::env::set_var(super::live_publisher_scope::ATTACHED_SCOPE_ENV, val),
            None => std::env::remove_var(super::live_publisher_scope::ATTACHED_SCOPE_ENV),
        }

        let spoof_requests = spoof_captured.lock().unwrap();
        // Requests seen:
        // [0] api_is_ready -> GET /healthz (no auth)
        // [1] discovery -> GET /healthz (no auth)
        // [2] discovery -> GET /v2/platform/openapi.json (NO auth!)
        // [3] explicit (NO FULLMAG_API_INSTANCE_ID) -> GET /healthz (no auth; stops before OpenAPI!)
        // [4] explicit (MATCHING FULLMAG_API_INSTANCE_ID) -> GET /healthz (no auth)
        // [5] explicit (MATCHING FULLMAG_API_INSTANCE_ID) -> GET /v2/platform/openapi.json (WITH auth)
        assert_eq!(
            spoof_requests.len(),
            6,
            "expected discovery + unverified explicit abort + verified explicit auth probe, got {:?}",
            *spoof_requests
        );
        for req in &spoof_requests[..5] {
            assert!(
                !req.to_ascii_lowercase().contains("authorization:"),
                "discovery, unverified explicit, and /healthz probes MUST NEVER send Authorization header: {req}"
            );
        }
        assert!(
            spoof_requests[3].starts_with("GET /healthz "),
            "explicit probe without trusted FULLMAG_API_INSTANCE_ID must stop after /healthz: {}",
            spoof_requests[3]
        );
        assert!(
            spoof_requests[4].starts_with("GET /healthz "),
            "verified explicit /healthz pre-check must precede OpenAPI: {}",
            spoof_requests[4]
        );
        assert!(
            spoof_requests[5].starts_with("GET /v2/platform/openapi.json ")
                && spoof_requests[5]
                    .to_ascii_lowercase()
                    .contains("authorization: bearer cli-secret-must-not-leak")
                && spoof_requests[5]
                    .to_ascii_lowercase()
                    .contains(&format!("x-fullmag-api-instance: {spoof_instance}")),
            "explicit probe with matching trusted FULLMAG_API_INSTANCE_ID must send Bearer + instance header: {}",
            spoof_requests[5]
        );
    }

    #[test]
    fn api_auth_token_first_live_publication_pinned_vs_unpinned_and_mismatched_host() {
        let _env_guard = AUTH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let previous = std::env::var_os(super::API_AUTH_TOKEN_ENV);
        let previous_host = std::env::var_os("FULLMAG_API_HOST");
        let previous_url = std::env::var_os("FULLMAG_API_URL");
        std::env::remove_var("FULLMAG_API_HOST");
        std::env::remove_var("FULLMAG_API_URL");
        std::env::set_var(super::API_AUTH_TOKEN_ENV, "publish-secret-token");
        super::clear_pinned_api_auth_target();

        let identity = fullmag_build_info::identity();
        let openapi_body = format!(
            concat!(
                "{{\"paths\":{{",
                "\"/v2/sessions/current/model/scene\":{{}},",
                "\"/v2/sessions/current/data/mesh-region-memberships\":{{}},",
                "\"/v2/sessions/current/simulation/objects/{{object_id}}/metrics\":{{}}",
                "}},\"x-fullmag-study-primitive-stage-kinds\":",
                "[\"add_field_drive\",\"add_mask_field_drive\",\"update_mask_field_drive\",\"remove_field_drive\",\"table_autosave\",\"autosave\",\"fft_response\"],",
                "\"x-fullmag-build-identity\":{{",
                "\"built_at_utc\":\"{}\",",
                "\"git_commit\":\"{}\",",
                "\"worktree_state\":\"{}\",",
                "\"source_snapshot_sha256\":\"{}\"",
                "}}}}"
            ),
            identity.built_at_utc,
            identity.git_commit,
            identity.worktree_state,
            identity.source_snapshot_sha256,
        );

        let spawn_mock_api = |instance_id: &'static str, openapi_json: String| {
            let listener =
                TcpListener::bind((std::net::Ipv4Addr::from(super::LOOPBACK_V4_OCTETS), 0))
                    .expect("mock api listener should bind");
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_srv = Arc::clone(&stop);
            let captured = Arc::new(Mutex::new(Vec::<String>::new()));
            let captured_srv = Arc::clone(&captured);
            let handle = thread::spawn(move || {
                while !stop_srv.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                            loop {
                                let mut buf = [0_u8; 8192];
                                let n = match stream.read(&mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => n,
                                };
                                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                                let client_wants_close = req
                                    .to_ascii_lowercase()
                                    .contains("connection: close");
                                captured_srv.lock().unwrap().push(req.clone());
                                let (status, body) = if req.starts_with("GET /healthz ") {
                                    ("200 OK", r#"{"status":"ok","service":"fullmag-api"}"#.to_string())
                                } else if req.starts_with("GET /v2/platform/openapi.json ") {
                                    ("200 OK", openapi_json.clone())
                                } else if req.starts_with("POST /v1/internal/live/current/snapshot ") {
                                    (
                                        "200 OK",
                                        format!(
                                            "{{\"status\":\"ok\",\"revision\":1,\"session_scope\":{{\"session_id\":\"sess-pub-1\",\"session_epoch\":\"sess-pub-1@rev1\",\"request_scope_epoch\":\"{instance_id}:1\"}}}}"
                                        ),
                                    )
                                } else {
                                    ("404 Not Found", "{}".to_string())
                                };
                                let conn = if client_wants_close { "close" } else { "keep-alive" };
                                let resp = format!(
                                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: {conn}\r\n\r\n{}",
                                    body.len(),
                                    body
                                );
                                if stream.write_all(resp.as_bytes()).is_err() || client_wants_close {
                                    break;
                                }
                            }
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => break,
                    }
                }
            });
            (port, stop, captured, handle)
        };

        // 1. Auto-discovered / unpinned listener: passes discovery compatibility check,
        //    must NOT become pinned, and MUST NOT receive Authorization on first
        //    LivePublisherScope::send!
        let (unpinned_port, unpinned_stop, unpinned_captured, unpinned_handle) =
            spawn_mock_api("discovered-inst-1", openapi_body.clone());
        assert!(super::api_bridge_is_ready_with_policy_for_host(
            "127.0.0.1",
            unpinned_port,
            true,
            false,
        ));
        let unpinned_url = format!("http://127.0.0.1:{unpinned_port}/v1/internal/live/current/snapshot");
        let unpinned_scope = super::LivePublisherScope::new("sess-pub-1");
        unpinned_scope
            .send(
                "sess-pub-1",
                &unpinned_url,
                super::current_live_api_client()
                    .post(&unpinned_url)
                    .json(&serde_json::json!({ "session_id": "sess-pub-1" })),
            )
            .expect("unpinned first publication should succeed without auth");

        // 2. Launched / explicitly verified listener on 127.0.0.1: passes startup
        //    verification and gets pinned to ("http", "127.0.0.1", pinned_port, "pinned-inst-1").
        let (pinned_port, pinned_stop, pinned_captured, pinned_handle) =
            spawn_mock_api("pinned-inst-1", openapi_body);
        assert!(super::api_bridge_is_ready_for_startup_for_host(
            "127.0.0.1",
            pinned_port,
            Some("pinned-inst-1"),
        ));

        // 2a. First publication to a MISMATCHED host (`localhost` vs pinned `127.0.0.1`)
        //     or a different port MUST NOT attach Authorization!
        let mismatched_host_url =
            format!("http://localhost:{pinned_port}/v1/internal/live/current/snapshot");
        let mismatch_scope = super::LivePublisherScope::new("sess-pub-1");
        let _ = mismatch_scope.send(
            "sess-pub-1",
            &mismatched_host_url,
            super::current_live_api_client()
                .post(&mismatched_host_url)
                .json(&serde_json::json!({ "session_id": "sess-pub-1" })),
        );
        // Also verify a different port on 127.0.0.1 does not receive Authorization.
        let wrong_port_scope = super::LivePublisherScope::new("sess-pub-1");
        wrong_port_scope
            .send(
                "sess-pub-1",
                &unpinned_url,
                super::current_live_api_client()
                    .post(&unpinned_url)
                    .json(&serde_json::json!({ "session_id": "sess-pub-1" })),
            )
            .expect("different-port publication should complete without auth");

        // 2b. First publication to the EXACT pinned target ("http", "127.0.0.1", pinned_port)
        //     MUST attach Authorization: Bearer publish-secret-token!
        let pinned_url =
            format!("http://127.0.0.1:{pinned_port}/v1/internal/live/current/snapshot");
        let pinned_scope = super::LivePublisherScope::new("sess-pub-1");
        pinned_scope
            .send(
                "sess-pub-1",
                &pinned_url,
                super::current_live_api_client()
                    .post(&pinned_url)
                    .json(&serde_json::json!({ "session_id": "sess-pub-1" })),
            )
            .expect("pinned first publication should succeed with bearer auth");

        unpinned_stop.store(true, Ordering::Release);
        pinned_stop.store(true, Ordering::Release);
        let _ = unpinned_handle.join();
        let _ = pinned_handle.join();
        super::clear_pinned_api_auth_target();

        match previous {
            Some(val) => std::env::set_var(super::API_AUTH_TOKEN_ENV, val),
            None => std::env::remove_var(super::API_AUTH_TOKEN_ENV),
        }
        match previous_host {
            Some(val) => std::env::set_var("FULLMAG_API_HOST", val),
            None => std::env::remove_var("FULLMAG_API_HOST"),
        }
        match previous_url {
            Some(val) => std::env::set_var("FULLMAG_API_URL", val),
            None => std::env::remove_var("FULLMAG_API_URL"),
        }

        let unpinned_reqs = unpinned_captured.lock().unwrap();
        assert!(
            unpinned_reqs
                .iter()
                .any(|req| req.starts_with("POST /v1/internal/live/current/snapshot ")),
            "unpinned listener should have observed snapshot publications: {:?}",
            *unpinned_reqs
        );
        for req in unpinned_reqs.iter() {
            assert!(
                !req.to_ascii_lowercase().contains("authorization:"),
                "unpinned / different-port listener MUST NEVER receive Authorization: {req}"
            );
        }

        let pinned_reqs = pinned_captured.lock().unwrap();
        // Check mismatched-host request (if localhost resolved to 127.0.0.1 on this host)
        // never carried Authorization.
        for req in pinned_reqs
            .iter()
            .filter(|req| req.to_ascii_lowercase().contains(&format!("host: localhost:{pinned_port}")))
        {
            assert!(
                !req.to_ascii_lowercase().contains("authorization:"),
                "mismatched-host request MUST NEVER carry Authorization: {req}"
            );
        }
        let matching_pub = pinned_reqs
            .iter()
            .filter(|req| {
                req.starts_with("POST /v1/internal/live/current/snapshot ")
                    && req.contains(&format!("127.0.0.1:{pinned_port}"))
                    && req.contains("\"session_id\"")
            })
            .collect::<Vec<_>>();
        assert_eq!(
            matching_pub.len(),
            1,
            "expected exactly one pinned LivePublisherScope::send snapshot request, got {:?}",
            *pinned_reqs
        );
        assert!(
            matching_pub[0]
                .to_ascii_lowercase()
                .contains("authorization: bearer publish-secret-token"),
            "pinned first LivePublisherScope::send MUST attach Bearer token: {}",
            matching_pub[0]
        );
        assert!(
            matching_pub[0]
                .to_ascii_lowercase()
                .contains("x-fullmag-api-instance: pinned-inst-1"),
            "pinned first LivePublisherScope::send MUST attach x-fullmag-api-instance before sending: {}",
            matching_pub[0]
        );
    }

    #[test]
    fn live_publisher_scope_attaches_api_instance_on_first_publication_and_refuses_non_loopback_http() {
        let _env_guard = AUTH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev_token = std::env::var_os(super::API_AUTH_TOKEN_ENV);
        std::env::set_var(super::API_AUTH_TOKEN_ENV, "live-pub-secret");
        super::clear_pinned_api_auth_target();

        let listener =
            TcpListener::bind((std::net::Ipv4Addr::from(super::LOOPBACK_V4_OCTETS), 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let cap_srv = Arc::clone(&captured);
        let server = thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                loop {
                    let mut buf = [0_u8; 8192];
                    let n = match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                    cap_srv.lock().unwrap().push(req.clone());
                    let (body, conn) = if req.starts_with("GET /healthz ") {
                        (r#"{"status":"ok","service":"fullmag-api"}"#, "keep-alive")
                    } else {
                        (
                            r#"{"status":"ok","revision":1,"session_scope":{"session_id":"sess-first-1","session_epoch":"sess-first-1@rev1","request_scope_epoch":"inst-first-pub:1"}}"#,
                            "close",
                        )
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: inst-first-pub\r\nContent-Length: {}\r\nConnection: {conn}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    if stream.write_all(resp.as_bytes()).is_err() || conn == "close" {
                        break;
                    }
                }
            }
        });

        super::pin_verified_api_auth_target("http", "127.0.0.1", port, "inst-first-pub");
        let url = format!("http://127.0.0.1:{port}/v1/internal/live/current/snapshot");
        let scope = super::LivePublisherScope::new("sess-first-1");
        scope
            .send(
                "sess-first-1",
                &url,
                super::current_live_api_client()
                    .post(&url)
                    .json(&serde_json::json!({ "session_id": "sess-first-1" })),
            )
            .expect("first pinned publication must succeed");
        let _ = server.join();

        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 2, "expected /healthz then snapshot on same socket: {:?}", *reqs);
        assert!(reqs[0].starts_with("GET /healthz "));
        assert!(
            !reqs[0].to_ascii_lowercase().contains("authorization:"),
            "/healthz probe must be unauthenticated: {}",
            reqs[0]
        );
        let lower = reqs[1].to_ascii_lowercase();
        assert!(
            lower.contains("x-fullmag-api-instance: inst-first-pub"),
            "first publication must attach x-fullmag-api-instance before sending: {}",
            reqs[1]
        );
        assert!(
            lower.contains("authorization: bearer live-pub-secret"),
            "first pinned publication must attach Bearer auth: {}",
            reqs[1]
        );

        let remote_url = "http://203.0.113.42:8081/v1/internal/live/current/snapshot";
        let remote_err = scope
            .send(
                "sess-first-1",
                remote_url,
                super::current_live_api_client()
                    .post(remote_url)
                    .json(&serde_json::json!({ "session_id": "sess-first-1" })),
            )
            .expect_err("LivePublisherScope::send must refuse non-loopback http:// with token");
        assert!(remote_err.to_string().contains("https://"), "{remote_err}");

        super::clear_pinned_api_auth_target();
        match prev_token {
            Some(v) => std::env::set_var(super::API_AUTH_TOKEN_ENV, v),
            None => std::env::remove_var(super::API_AUTH_TOKEN_ENV),
        }
    }

    #[test]
    fn api_auth_token_rejects_non_loopback_http_without_sending_token() {
        let _env_guard = AUTH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev_token = std::env::var_os(super::API_AUTH_TOKEN_ENV);
        let prev_host = std::env::var_os("FULLMAG_API_HOST");
        let prev_port = std::env::var_os("FULLMAG_API_PORT");
        let prev_url = std::env::var_os("FULLMAG_API_URL");

        std::env::set_var(super::API_AUTH_TOKEN_ENV, "remote-secret-never-http");
        std::env::remove_var("FULLMAG_API_HOST");
        std::env::remove_var("FULLMAG_API_PORT");
        std::env::set_var("FULLMAG_API_URL", "http://192.0.2.10:8081");
        super::clear_pinned_api_auth_target();

        let url_err = super::configured_explicit_api_url()
            .expect_err("non-loopback http:// FULLMAG_API_URL with token must fail closed");
        assert!(url_err.to_string().contains("https://"), "{url_err}");

        let resolve_err = super::resolve_api_endpoint_with_origin()
            .expect_err("resolve_api_endpoint_with_origin must reject non-loopback http:// with token");
        assert!(resolve_err.to_string().contains("https://"), "{resolve_err}");

        // Also reject non-loopback FULLMAG_API_HOST + FULLMAG_API_PORT over http://
        std::env::remove_var("FULLMAG_API_URL");
        std::env::set_var("FULLMAG_API_HOST", "192.0.2.10");
        std::env::set_var("FULLMAG_API_PORT", "8081");
        let host_err = super::resolve_api_endpoint_with_origin()
            .expect_err("non-loopback FULLMAG_API_HOST over http:// with token must fail closed");
        assert!(host_err.to_string().contains("https://"), "{host_err}");

        // Pinning and LivePublisherScope::send also fail closed without transmitting.
        super::pin_verified_api_auth_target("http", "192.0.2.10", 8081, "inst-remote");
        assert!(super::pinned_api_auth_instance_for_url("http://192.0.2.10:8081/healthz").is_none());

        let scope = super::LivePublisherScope::new("sess-remote-1");
        let remote_url = "http://192.0.2.10:8081/v1/internal/live/current/snapshot";
        let send_err = scope
            .send(
                "sess-remote-1",
                remote_url,
                super::current_live_api_client()
                    .post(remote_url)
                    .json(&serde_json::json!({ "session_id": "sess-remote-1" })),
            )
            .expect_err("LivePublisherScope::send must refuse non-loopback http:// when token is set");
        assert!(send_err.to_string().contains("https://"), "{send_err}");

        super::clear_pinned_api_auth_target();
        match prev_token {
            Some(v) => std::env::set_var(super::API_AUTH_TOKEN_ENV, v),
            None => std::env::remove_var(super::API_AUTH_TOKEN_ENV),
        }
        match prev_host {
            Some(v) => std::env::set_var("FULLMAG_API_HOST", v),
            None => std::env::remove_var("FULLMAG_API_HOST"),
        }
        match prev_port {
            Some(v) => std::env::set_var("FULLMAG_API_PORT", v),
            None => std::env::remove_var("FULLMAG_API_PORT"),
        }
        match prev_url {
            Some(v) => std::env::set_var("FULLMAG_API_URL", v),
            None => std::env::remove_var("FULLMAG_API_URL"),
        }
    }

    #[test]
    fn https_endpoint_preserved_across_resolution_and_readiness_recheck() {
        let _env_guard = AUTH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev_token = std::env::var_os(super::API_AUTH_TOKEN_ENV);
        let prev_host = std::env::var_os("FULLMAG_API_HOST");
        let prev_port = std::env::var_os("FULLMAG_API_PORT");
        let prev_url = std::env::var_os("FULLMAG_API_URL");
        let prev_instance = std::env::var_os("FULLMAG_API_INSTANCE_ID");
        let prev_scope = std::env::var_os(super::live_publisher_scope::ATTACHED_SCOPE_ENV);
        std::env::remove_var("FULLMAG_API_INSTANCE_ID");
        std::env::remove_var(super::live_publisher_scope::ATTACHED_SCOPE_ENV);

        let tempdir = tempfile::tempdir().expect("tempdir for TLS fixture");
        let ca_cert_path = tempdir.path().join("ca.pem");
        let ca_key_path = tempdir.path().join("ca.key");
        let leaf_cert_path = tempdir.path().join("leaf.pem");
        let leaf_key_path = tempdir.path().join("leaf.key");
        let leaf_csr_path = tempdir.path().join("leaf.csr");
        let leaf_ext_path = tempdir.path().join("leaf.ext");
        let log_path = tempdir.path().join("requests.jsonl");
        let port_path = tempdir.path().join("port.txt");

        let ca_status = std::process::Command::new("openssl")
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
                "/CN=FullmagTestCA",
                "-addext",
                "basicConstraints=critical,CA:TRUE",
                "-addext",
                "keyUsage=critical,keyCertSign,cRLSign",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("openssl should run");
        assert!(ca_status.success(), "openssl CA cert generation must succeed");

        let csr_status = std::process::Command::new("openssl")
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
            .expect("openssl should run");
        assert!(csr_status.success(), "openssl leaf CSR generation must succeed");

        std::fs::write(
            &leaf_ext_path,
            "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=IP:127.0.0.1\n",
        )
        .unwrap();

        let sign_status = std::process::Command::new("openssl")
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
            .expect("openssl should run");
        assert!(sign_status.success(), "openssl leaf cert signing must succeed");

        let identity = fullmag_build_info::identity();
        let openapi_body = serde_json::json!({
            "paths": {
                "/v2/sessions/current/model/scene": {},
                "/v2/sessions/current/data/mesh-region-memberships": {},
                "/v2/sessions/current/simulation/objects/{object_id}/metrics": {}
            },
            "x-fullmag-study-primitive-stage-kinds": [
                "add_field_drive",
                "add_mask_field_drive",
                "update_mask_field_drive",
                "remove_field_drive",
                "table_autosave",
                "autosave",
                "fft_response"
            ],
            "x-fullmag-build-identity": {
                "built_at_utc": identity.built_at_utc,
                "git_commit": identity.git_commit,
                "worktree_state": identity.worktree_state,
                "source_snapshot_sha256": identity.source_snapshot_sha256
            }
        })
        .to_string();
        let openapi_path = tempdir.path().join("openapi.json");
        std::fs::write(&openapi_path, &openapi_body).unwrap();

        let py_script = tempdir.path().join("https_mock.py");
        std::fs::write(
            &py_script,
            r#"import http.server, json, ssl, sys
cert, key, openapi_path, log_path, port_path = sys.argv[1:6]
openapi_bytes = open(openapi_path, "rb").read()
instance_id = "https-verified-inst-1"

class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def _record(self, method):
        with open(log_path, "a", encoding="utf-8") as f:
            f.write(json.dumps({
                "method": method,
                "path": self.path,
                "auth": self.headers.get("Authorization"),
                "instance": self.headers.get("x-fullmag-api-instance"),
            }) + "\n")
    def _send(self, code, body_bytes):
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("x-api-contract-version", "1.0.0")
        self.send_header("x-fullmag-api-instance", instance_id)
        self.send_header("Content-Length", str(len(body_bytes)))
        self.send_header("Connection", "keep-alive")
        self.end_headers()
        self.wfile.write(body_bytes)
    def do_GET(self):
        self._record("GET")
        if self.path == "/healthz":
            self._send(200, b'{"status":"ok","service":"fullmag-api"}')
        elif self.path == "/v2/platform/openapi.json":
            self._send(200, openapi_bytes)
        else:
            self._send(404, b'{}')
    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        if length:
            self.rfile.read(length)
        self._record("POST")
        if self.path == "/v1/internal/live/current/snapshot":
            self._send(422, b'{"code":"validation_error"}')
        else:
            self._send(404, b'{}')
    def log_message(self, fmt, *args):
        pass

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(certfile=cert, keyfile=key)
server.socket = ctx.wrap_socket(server.socket, server_side=True)
with open(port_path, "w", encoding="utf-8") as f:
    f.write(str(server.server_address[1]))
server.serve_forever()
"#,
        )
        .unwrap();

        let mut py_child = ProcessCommand::new("python3")
            .args([
                "-B",
                py_script.to_str().unwrap(),
                leaf_cert_path.to_str().unwrap(),
                leaf_key_path.to_str().unwrap(),
                openapi_path.to_str().unwrap(),
                log_path.to_str().unwrap(),
                port_path.to_str().unwrap(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("python3 HTTPS mock should spawn");

        let deadline = Instant::now() + Duration::from_secs(5);
        let https_port = loop {
            if let Ok(text) = std::fs::read_to_string(&port_path) {
                if let Ok(p) = text.trim().parse::<u16>() {
                    break p;
                }
            }
            assert!(Instant::now() < deadline, "HTTPS mock server did not start in time");
            thread::sleep(Duration::from_millis(20));
        };

        let ca_cert_pem = std::fs::read(&ca_cert_path).unwrap();
        *super::TEST_HTTPS_ROOT_CERT_PEM.write().unwrap() = Some(ca_cert_pem);
        std::env::set_var(super::API_AUTH_TOKEN_ENV, "https-bearer-secret");
        std::env::remove_var("FULLMAG_API_HOST");
        std::env::remove_var("FULLMAG_API_PORT");
        std::env::set_var("FULLMAG_API_URL", format!("https://127.0.0.1:{https_port}"));
        super::clear_pinned_api_auth_target();

        let (resolved_endpoint, explicit) = super::resolve_api_endpoint_with_origin()
            .expect("HTTPS FULLMAG_API_URL must resolve cleanly");
        assert!(explicit);
        assert_eq!(resolved_endpoint.scheme, "https");
        assert_eq!(resolved_endpoint.host, "127.0.0.1");
        assert_eq!(resolved_endpoint.port, https_port);

        // Re-checking readiness using the preserved ApiEndpoint MUST stay on HTTPS and succeed!
        assert!(
            super::api_bridge_is_ready_explicit_endpoint(&resolved_endpoint),
            "readiness re-check for resolved HTTPS endpoint must probe over HTTPS and succeed"
        );
        assert_eq!(
            super::pinned_api_auth_instance_for_url(&format!(
                "https://127.0.0.1:{https_port}/v1/internal/live/current/snapshot"
            ))
            .as_deref(),
            Some("https-verified-inst-1")
        );

        let log_entries: Vec<serde_json::Value> = std::fs::read_to_string(&log_path)
            .expect("HTTPS request log should exist")
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).expect("valid log entry JSON"))
            .collect();
        assert_eq!(log_entries.len(), 6, "two full 3-step HTTPS probe cycles expected");
        for cycle in log_entries.chunks_exact(3) {
            assert_eq!(cycle[0]["path"], "/healthz");
            assert!(cycle[0]["auth"].is_null(), "/healthz must never send bearer token");
            assert_eq!(cycle[1]["path"], "/v2/platform/openapi.json");
            assert_eq!(cycle[1]["auth"], "Bearer https-bearer-secret");
            assert_eq!(cycle[1]["instance"], "https-verified-inst-1");
            assert_eq!(cycle[2]["path"], "/v1/internal/live/current/snapshot");
            assert_eq!(cycle[2]["auth"], "Bearer https-bearer-secret");
            assert_eq!(cycle[2]["instance"], "https-verified-inst-1");
        }

        let _ = py_child.kill();
        let _ = py_child.wait();
        *super::TEST_HTTPS_ROOT_CERT_PEM.write().unwrap() = None;
        super::clear_pinned_api_auth_target();

        match prev_token {
            Some(v) => std::env::set_var(super::API_AUTH_TOKEN_ENV, v),
            None => std::env::remove_var(super::API_AUTH_TOKEN_ENV),
        }
        match prev_host {
            Some(v) => std::env::set_var("FULLMAG_API_HOST", v),
            None => std::env::remove_var("FULLMAG_API_HOST"),
        }
        match prev_port {
            Some(v) => std::env::set_var("FULLMAG_API_PORT", v),
            None => std::env::remove_var("FULLMAG_API_PORT"),
        }
        match prev_url {
            Some(v) => std::env::set_var("FULLMAG_API_URL", v),
            None => std::env::remove_var("FULLMAG_API_URL"),
        }
        match prev_instance {
            Some(v) => std::env::set_var("FULLMAG_API_INSTANCE_ID", v),
            None => std::env::remove_var("FULLMAG_API_INSTANCE_ID"),
        }
        match prev_scope {
            Some(v) => std::env::set_var(super::live_publisher_scope::ATTACHED_SCOPE_ENV, v),
            None => std::env::remove_var(super::live_publisher_scope::ATTACHED_SCOPE_ENV),
        }

        let log_lines = std::fs::read_to_string(&log_path).expect("HTTPS request log exists");
        let records: Vec<serde_json::Value> = log_lines
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert!(records.len() >= 6, "expected 2 full 3-step HTTPS probes, got {records:?}");
        for rec in &records {
            match rec["path"].as_str().unwrap() {
                "/healthz" => assert!(rec["auth"].is_null(), "/healthz must be unauthenticated"),
                "/v2/platform/openapi.json" | "/v1/internal/live/current/snapshot" => {
                    assert_eq!(rec["auth"].as_str(), Some("Bearer https-bearer-secret"));
                    assert_eq!(rec["instance"].as_str(), Some("https-verified-inst-1"));
                }
                other => panic!("unexpected HTTPS request path {other}"),
            }
        }
    }

    #[test]
    fn startup_probe_rejects_mismatched_expected_instance_and_connection_close_without_sending_bearer() {
        let _env_guard = AUTH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev_token = std::env::var_os(super::API_AUTH_TOKEN_ENV);
        let prev_host = std::env::var_os("FULLMAG_API_HOST");
        let prev_url = std::env::var_os("FULLMAG_API_URL");
        std::env::remove_var("FULLMAG_API_HOST");
        std::env::remove_var("FULLMAG_API_URL");
        std::env::set_var(super::API_AUTH_TOKEN_ENV, "startup-secret-never-leaked");
        super::clear_pinned_api_auth_target();

        // 1. Mismatched x-fullmag-api-instance on /healthz during managed startup wait.
        let mismatch_listener =
            TcpListener::bind((std::net::Ipv4Addr::from(super::LOOPBACK_V4_OCTETS), 0)).unwrap();
        mismatch_listener.set_nonblocking(true).unwrap();
        let mismatch_port = mismatch_listener.local_addr().unwrap().port();
        let stop_1 = Arc::new(AtomicBool::new(false));
        let stop_1_srv = Arc::clone(&stop_1);
        let cap_1 = Arc::new(Mutex::new(Vec::<String>::new()));
        let cap_1_srv = Arc::clone(&cap_1);
        let srv_1 = thread::spawn(move || {
            while !stop_1_srv.load(Ordering::Acquire) {
                match mismatch_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
                        loop {
                            let mut buf = [0_u8; 4096];
                            let n = match stream.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => n,
                            };
                            cap_1_srv
                                .lock()
                                .unwrap()
                                .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                            let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: wrong-hijacker-uuid\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            if stream.write_all(resp.as_bytes()).is_err() {
                                break;
                            }
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        assert!(!super::api_bridge_is_ready_for_startup_for_host(
            "127.0.0.1",
            mismatch_port,
            Some("expected-launcher-uuid"),
        ));
        stop_1.store(true, Ordering::Release);
        let _ = srv_1.join();

        let reqs_1 = cap_1.lock().unwrap();
        assert_eq!(reqs_1.len(), 1, "must stop right after /healthz mismatch: {reqs_1:?}");
        assert!(reqs_1[0].starts_with("GET /healthz "));
        assert!(!reqs_1[0].to_ascii_lowercase().contains("authorization:"));

        // 2. Server returns Connection: close on /healthz -> must abort before sending Bearer!
        let close_listener =
            TcpListener::bind((std::net::Ipv4Addr::from(super::LOOPBACK_V4_OCTETS), 0)).unwrap();
        close_listener.set_nonblocking(true).unwrap();
        let close_port = close_listener.local_addr().unwrap().port();
        let stop_2 = Arc::new(AtomicBool::new(false));
        let stop_2_srv = Arc::clone(&stop_2);
        let cap_2 = Arc::new(Mutex::new(Vec::<String>::new()));
        let cap_2_srv = Arc::clone(&cap_2);
        let srv_2 = thread::spawn(move || {
            while !stop_2_srv.load(Ordering::Acquire) {
                match close_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
                        let mut buf = [0_u8; 4096];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        if n > 0 {
                            cap_2_srv
                                .lock()
                                .unwrap()
                                .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                            let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: close-inst-1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes());
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        assert!(!super::api_bridge_is_ready_explicit(close_port));
        stop_2.store(true, Ordering::Release);
        let _ = srv_2.join();

        let reqs_2 = cap_2.lock().unwrap();
        assert_eq!(reqs_2.len(), 1, "Connection: close on /healthz must abort without reconnecting: {reqs_2:?}");
        assert!(reqs_2[0].starts_with("GET /healthz "));
        assert!(!reqs_2[0].to_ascii_lowercase().contains("authorization:"));

        super::clear_pinned_api_auth_target();
        match prev_token {
            Some(v) => std::env::set_var(super::API_AUTH_TOKEN_ENV, v),
            None => std::env::remove_var(super::API_AUTH_TOKEN_ENV),
        }
        match prev_host {
            Some(v) => std::env::set_var("FULLMAG_API_HOST", v),
            None => std::env::remove_var("FULLMAG_API_HOST"),
        }
        match prev_url {
            Some(v) => std::env::set_var("FULLMAG_API_URL", v),
            None => std::env::remove_var("FULLMAG_API_URL"),
        }
    }

    #[test]
    fn fullmag_ui_launcher_threads_verified_target_for_remote_https_and_protected_loopback() {
        struct AuthEnvReset {
            vars: Vec<(&'static str, Option<std::ffi::OsString>)>,
        }
        impl Drop for AuthEnvReset {
            fn drop(&mut self) {
                *super::TEST_HTTPS_ROOT_CERT_PEM
                    .write()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                super::clear_pinned_api_auth_target();
                for (key, value) in &self.vars {
                    match value {
                        Some(v) => std::env::set_var(key, v),
                        None => std::env::remove_var(key),
                    }
                }
            }
        }
        let _env_guard = AUTH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _reset = AuthEnvReset {
            vars: [
                super::API_AUTH_TOKEN_ENV,
                "FULLMAG_API_HOST",
                "FULLMAG_API_PORT",
                "FULLMAG_API_URL",
                "FULLMAG_API_INSTANCE_ID",
                super::live_publisher_scope::ATTACHED_SCOPE_ENV,
                "FULLMAG_RUNTIME_SERVICE_CONFIG",
            ]
            .into_iter()
            .map(|k| (k, std::env::var_os(k)))
            .collect(),
        };

        let tempdir = tempfile::tempdir().expect("tempdir for launcher target test");
        let identity = fullmag_build_info::identity();
        let openapi_body = serde_json::json!({
            "paths": {
                "/v2/sessions/current/model/scene": {},
                "/v2/sessions/current/data/mesh-region-memberships": {},
                "/v2/sessions/current/simulation/objects/{object_id}/metrics": {}
            },
            "x-fullmag-study-primitive-stage-kinds": [
                "add_field_drive",
                "add_mask_field_drive",
                "update_mask_field_drive",
                "remove_field_drive",
                "table_autosave",
                "autosave",
                "fft_response"
            ],
            "x-fullmag-build-identity": {
                "built_at_utc": identity.built_at_utc,
                "git_commit": identity.git_commit,
                "worktree_state": identity.worktree_state,
                "source_snapshot_sha256": identity.source_snapshot_sha256
            }
        })
        .to_string();

        // === Path A: Remote/HTTPS API (protected with Bearer) ===
        let https_instance = "66666666-7777-4888-8999-aaaaaaaaaaaa";
        let ca_cert_path = tempdir.path().join("ca.pem");
        let ca_key_path = tempdir.path().join("ca.key");
        let leaf_cert_path = tempdir.path().join("leaf.pem");
        let leaf_key_path = tempdir.path().join("leaf.key");
        let leaf_csr_path = tempdir.path().join("leaf.csr");
        let leaf_ext_path = tempdir.path().join("leaf.ext");
        let log_path = tempdir.path().join("https_launcher_requests.jsonl");
        let port_path = tempdir.path().join("https_launcher_port.txt");
        let openapi_path = tempdir.path().join("openapi.json");
        std::fs::write(&openapi_path, &openapi_body).unwrap();

        assert!(std::process::Command::new("openssl")
            .args([
                "req", "-x509", "-newkey", "rsa:2048",
                "-keyout", ca_key_path.to_str().unwrap(),
                "-out", ca_cert_path.to_str().unwrap(),
                "-days", "1", "-nodes", "-subj", "/CN=FullmagLauncherCA",
                "-addext", "basicConstraints=critical,CA:TRUE",
                "-addext", "keyUsage=critical,keyCertSign,cRLSign",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success());
        assert!(std::process::Command::new("openssl")
            .args([
                "req", "-newkey", "rsa:2048",
                "-keyout", leaf_key_path.to_str().unwrap(),
                "-out", leaf_csr_path.to_str().unwrap(),
                "-nodes", "-subj", "/CN=127.0.0.1",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success());
        std::fs::write(
            &leaf_ext_path,
            "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=IP:127.0.0.1\n",
        )
        .unwrap();
        assert!(std::process::Command::new("openssl")
            .args([
                "x509", "-req",
                "-in", leaf_csr_path.to_str().unwrap(),
                "-CA", ca_cert_path.to_str().unwrap(),
                "-CAkey", ca_key_path.to_str().unwrap(),
                "-CAcreateserial",
                "-out", leaf_cert_path.to_str().unwrap(),
                "-days", "1",
                "-extfile", leaf_ext_path.to_str().unwrap(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success());

        let py_script = tempdir.path().join("https_launcher_mock.py");
        std::fs::write(
            &py_script,
            r#"import http.server, json, ssl, sys
cert, key, openapi_path, log_path, port_path, instance_id, expected_token = sys.argv[1:8]
openapi_bytes = open(openapi_path, "rb").read()

class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def _record(self, method):
        with open(log_path, "a", encoding="utf-8") as f:
            f.write(json.dumps({
                "method": method,
                "path": self.path,
                "auth": self.headers.get("Authorization"),
                "instance": self.headers.get("x-fullmag-api-instance"),
            }) + "\n")
    def _send(self, code, body_bytes, conn="keep-alive"):
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("x-api-contract-version", "1.0.0")
        self.send_header("x-fullmag-api-instance", instance_id)
        self.send_header("Content-Length", str(len(body_bytes)))
        self.send_header("Connection", conn)
        self.end_headers()
        self.wfile.write(body_bytes)
    def do_GET(self):
        self._record("GET")
        if self.path == "/healthz":
            self._send(200, b'{"status":"ok","service":"fullmag-api"}')
        elif self.path == "/v2/platform/openapi.json":
            if self.headers.get("Authorization") != f"Bearer {expected_token}":
                self._send(401, b'{}', "close")
                return
            self._send(200, openapi_bytes)
        else:
            self._send(404, b'{}', "close")
    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        if length:
            self.rfile.read(length)
        self._record("POST")
        if self.path == "/v1/internal/live/current/snapshot":
            if self.headers.get("Authorization") != f"Bearer {expected_token}":
                self._send(401, b'{}', "close")
                return
            self._send(422, b'{"code":"validation_error"}')
        else:
            self._send(404, b'{}', "close")
    def log_message(self, fmt, *args):
        pass

server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(certfile=cert, keyfile=key)
server.socket = ctx.wrap_socket(server.socket, server_side=True)
with open(port_path, "w", encoding="utf-8") as f:
    f.write(str(server.server_address[1]))
server.serve_forever()
"#,
        )
        .unwrap();

        let mut py_child = ProcessCommand::new("python3")
            .args([
                "-B",
                py_script.to_str().unwrap(),
                leaf_cert_path.to_str().unwrap(),
                leaf_key_path.to_str().unwrap(),
                openapi_path.to_str().unwrap(),
                log_path.to_str().unwrap(),
                port_path.to_str().unwrap(),
                https_instance,
                "ui-https-secret",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("python3 HTTPS launcher mock should spawn");

        let deadline = Instant::now() + Duration::from_secs(5);
        let https_port = loop {
            if let Ok(text) = std::fs::read_to_string(&port_path) {
                if let Ok(p) = text.trim().parse::<u16>() {
                    break p;
                }
            }
            assert!(Instant::now() < deadline, "HTTPS launcher mock did not start");
            thread::sleep(Duration::from_millis(20));
        };

        *super::TEST_HTTPS_ROOT_CERT_PEM.write().unwrap() =
            Some(std::fs::read(&ca_cert_path).unwrap());
        std::env::set_var(super::API_AUTH_TOKEN_ENV, "ui-https-secret");
        std::env::remove_var("FULLMAG_API_HOST");
        std::env::remove_var("FULLMAG_API_PORT");
        std::env::remove_var("FULLMAG_API_INSTANCE_ID");
        std::env::remove_var(super::live_publisher_scope::ATTACHED_SCOPE_ENV);
        std::env::remove_var("FULLMAG_RUNTIME_SERVICE_CONFIG");
        std::env::set_var("FULLMAG_API_URL", format!("https://127.0.0.1:{https_port}"));
        super::clear_pinned_api_auth_target();

        let (https_endpoint, explicit) = super::resolve_api_endpoint_with_origin()
            .expect("remote HTTPS endpoint should resolve");
        assert!(explicit);
        let https_target = super::api_connection_target_for_endpoint(&https_endpoint);
        assert_eq!(https_target.scheme, "https");
        assert_eq!(https_target.expected_instance_id.as_deref(), Some(https_instance));
        assert_eq!(https_target.bearer_token.as_deref(), Some("ui-https-secret"));
        assert!(https_target.has_https_transport());

        let https_binding =
            fullmag_runtime_control::application_attach::prepare_for_authoring_with_target(
                tempdir.path(),
                tempdir.path(),
                https_target,
            )
            .expect("prepare_for_authoring_with_target must succeed over verified HTTPS with Bearer");
        assert_eq!(https_binding.api_instance_id(), https_instance);

        let ready_https = super::ControlPlaneReady {
            api_port: https_endpoint.port,
            api_endpoint: https_endpoint.clone(),
            web_url: "http://localhost:3000/".to_string(),
            web_port: 3000,
            api_child: None,
            frontend_child: None,
            development_owner: None,
            window_bridge: None,
        };
        let tauri_env_https =
            super::build_open_in_tauri_env(&ready_https, "hub", https_binding.api_instance_id())
                .expect("build_open_in_tauri_env must accept verified HTTPS target");
        assert!(tauri_env_https.iter().any(|(k, v)| {
            k == "FULLMAG_API_BASE" && v == &format!("https://127.0.0.1:{https_port}/")
        }));
        assert!(tauri_env_https.iter().any(|(k, v)| {
            k == "FULLMAG_API_URL" && v == &format!("https://127.0.0.1:{https_port}")
        }));
        assert!(tauri_env_https
            .iter()
            .any(|(k, v)| k == "FULLMAG_API_INSTANCE_ID" && v == https_instance));

        let _ = py_child.kill();
        let _ = py_child.wait();
        *super::TEST_HTTPS_ROOT_CERT_PEM.write().unwrap() = None;

        let https_records: Vec<serde_json::Value> = std::fs::read_to_string(&log_path)
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        // Expect 3 requests from resolve_api_endpoint_with_origin + 1 OpenAPI from prepare_for_authoring_with_target.
        assert_eq!(https_records.len(), 4, "HTTPS records: {https_records:?}");
        assert_eq!(https_records[3]["path"], "/v2/platform/openapi.json");
        assert_eq!(https_records[3]["auth"], "Bearer ui-https-secret");
        assert_eq!(https_records[3]["instance"], https_instance);

        // === Path B: Protected Loopback HTTP API (requiring Bearer + trusted expected instance) ===
        let loopback_instance = "77777777-8888-4999-8aaa-bbbbbbbbbbbb";
        let lb_listener =
            TcpListener::bind((std::net::Ipv4Addr::from(super::LOOPBACK_V4_OCTETS), 0)).unwrap();
        lb_listener.set_nonblocking(true).unwrap();
        let lb_port = lb_listener.local_addr().unwrap().port();
        let lb_stop = Arc::new(AtomicBool::new(false));
        let lb_stop_srv = Arc::clone(&lb_stop);
        let lb_seen = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        let lb_seen_srv = Arc::clone(&lb_seen);
        let lb_openapi = openapi_body;
        let lb_server = thread::spawn(move || {
            while !lb_stop_srv.load(Ordering::Acquire) {
                match lb_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        let mut conn_reqs = Vec::new();
                        loop {
                            let mut buf = [0u8; 8192];
                            let n = match stream.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => n,
                            };
                            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                            let lower = req.to_ascii_lowercase();
                            let wants_close = lower.contains("connection: close");
                            conn_reqs.push(req.clone());
                            let (status, body, conn) = if req.starts_with("GET /healthz ") {
                                (
                                    "200 OK",
                                    r#"{"status":"ok","service":"fullmag-api"}"#.to_string(),
                                    if wants_close { "close" } else { "keep-alive" },
                                )
                            } else if req.starts_with("GET /v2/platform/openapi.json ") {
                                if !lower.contains("authorization: bearer ui-loopback-secret") {
                                    ("401 Unauthorized", "{}".to_string(), "close")
                                } else {
                                    (
                                        "200 OK",
                                        lb_openapi.clone(),
                                        if wants_close { "close" } else { "keep-alive" },
                                    )
                                }
                            } else if req.starts_with("POST /v1/internal/live/current/snapshot ") {
                                if !lower.contains("authorization: bearer ui-loopback-secret") {
                                    ("401 Unauthorized", "{}".to_string(), "close")
                                } else {
                                    ("422 Unprocessable Entity", r#"{"code":"validation_error"}"#.to_string(), "close")
                                }
                            } else {
                                ("404 Not Found", "{}".to_string(), "close")
                            };
                            let resp = format!(
                                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {loopback_instance}\r\nContent-Length: {}\r\nConnection: {conn}\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            if stream.write_all(resp.as_bytes()).is_err() || conn == "close" {
                                break;
                            }
                        }
                        lb_seen_srv.lock().unwrap().push(conn_reqs);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        super::clear_pinned_api_auth_target();
        std::env::set_var(super::API_AUTH_TOKEN_ENV, "ui-loopback-secret");
        std::env::remove_var("FULLMAG_API_URL");
        std::env::set_var("FULLMAG_API_PORT", lb_port.to_string());
        std::env::remove_var("FULLMAG_API_INSTANCE_ID");

        // 1. Without trusted FULLMAG_API_INSTANCE_ID, reuse MUST fail closed without sending Bearer.
        assert!(super::resolve_api_endpoint_with_origin().is_err());

        // 2. With matching FULLMAG_API_INSTANCE_ID, fullmag ui verifies keep-alive,
        //    pins target, and prepare_for_authoring_with_target gets 200 (not 401!).
        std::env::set_var("FULLMAG_API_INSTANCE_ID", loopback_instance);
        let (lb_endpoint, lb_explicit) = super::resolve_api_endpoint_with_origin()
            .expect("protected loopback with matching FULLMAG_API_INSTANCE_ID must resolve");
        assert!(lb_explicit);
        let lb_target = super::api_connection_target_for_endpoint(&lb_endpoint);
        assert_eq!(lb_target.expected_instance_id.as_deref(), Some(loopback_instance));
        assert_eq!(lb_target.bearer_token.as_deref(), Some("ui-loopback-secret"));

        let lb_binding =
            fullmag_runtime_control::application_attach::prepare_for_authoring_with_target(
                tempdir.path(),
                tempdir.path(),
                lb_target,
            )
            .expect("protected loopback prepare_for_authoring_with_target must return 200, not 401");
        assert_eq!(lb_binding.api_instance_id(), loopback_instance);

        let ready_lb = super::ControlPlaneReady {
            api_port: lb_endpoint.port,
            api_endpoint: lb_endpoint.clone(),
            web_url: "http://localhost:3000/".to_string(),
            web_port: 3000,
            api_child: None,
            frontend_child: None,
            development_owner: None,
            window_bridge: None,
        };
        let tauri_env_lb =
            super::build_open_in_tauri_env(&ready_lb, "hub", lb_binding.api_instance_id())
                .expect("build_open_in_tauri_env must accept verified loopback target");
        assert!(tauri_env_lb.iter().any(|(k, v)| {
            k == "FULLMAG_API_BASE" && v == &format!("http://127.0.0.1:{lb_port}/")
        }));
        assert!(tauri_env_lb
            .iter()
            .any(|(k, v)| k == "FULLMAG_API_INSTANCE_ID" && v == loopback_instance));

        lb_stop.store(true, Ordering::Release);
        lb_server.join().unwrap();
        drop(_reset);

        let lb_conns = lb_seen.lock().unwrap();
        // Conn 0: unverified explicit probe -> single unauth /healthz only!
        // Conn 1: verified explicit probe -> /healthz (unauth) + OpenAPI (Bearer) + snapshot (Bearer) on ONE socket!
        // Conn 2: prepare_for_authoring_with_target -> /healthz (unauth) + OpenAPI (Bearer) on ONE socket!
        assert_eq!(lb_conns.len(), 3, "loopback connections: {lb_conns:?}");
        assert_eq!(lb_conns[0].len(), 1);
        assert!(lb_conns[0][0].starts_with("GET /healthz "));
        assert!(!lb_conns[0][0].to_ascii_lowercase().contains("authorization:"));

        assert_eq!(lb_conns[1].len(), 3);
        assert!(lb_conns[1][0].starts_with("GET /healthz "));
        assert!(!lb_conns[1][0].to_ascii_lowercase().contains("authorization:"));
        assert!(lb_conns[1][1]
            .to_ascii_lowercase()
            .contains("authorization: bearer ui-loopback-secret"));
        assert!(lb_conns[1][2]
            .to_ascii_lowercase()
            .contains("authorization: bearer ui-loopback-secret"));

        assert_eq!(lb_conns[2].len(), 2);
        assert!(lb_conns[2][0].starts_with("GET /healthz "));
        assert!(!lb_conns[2][0].to_ascii_lowercase().contains("authorization:"));
        assert!(lb_conns[2][1].starts_with("GET /v2/platform/openapi.json "));
        assert!(lb_conns[2][1]
            .to_ascii_lowercase()
            .contains("authorization: bearer ui-loopback-secret"));
        assert!(lb_conns[2][1]
            .to_ascii_lowercase()
            .contains(&format!("x-fullmag-api-instance: {loopback_instance}")));
    }

    #[test]
    fn static_control_room_https_endpoint_uses_verified_tls_and_https_web_url() {
        struct TlsReset;
        impl Drop for TlsReset {
            fn drop(&mut self) {
                *super::TEST_HTTPS_ROOT_CERT_PEM
                    .write()
                    .unwrap_or_else(|e| e.into_inner()) = None;
            }
        }

        let _env_guard = AUTH_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _tls_reset = TlsReset;

        let remote_http = super::ApiEndpoint {
            scheme: "http".to_string(),
            host: "192.0.2.10".to_string(),
            port: 8081,
        };
        assert_eq!(
            super::static_control_room_web_url(&remote_http),
            "http://192.0.2.10:8081/"
        );

        let tempdir = tempfile::tempdir().expect("tempdir for static HTTPS test");
        let ca_cert = tempdir.path().join("ca.pem");
        let ca_key = tempdir.path().join("ca.key");
        let leaf_cert = tempdir.path().join("leaf.pem");
        let leaf_key = tempdir.path().join("leaf.key");
        let leaf_csr = tempdir.path().join("leaf.csr");
        let leaf_ext = tempdir.path().join("leaf.ext");
        let port_path = tempdir.path().join("port.txt");

        assert!(std::process::Command::new("openssl")
            .args([
                "req", "-x509", "-newkey", "rsa:2048",
                "-keyout", ca_key.to_str().unwrap(),
                "-out", ca_cert.to_str().unwrap(),
                "-days", "1", "-nodes", "-subj", "/CN=FullmagStaticCA",
                "-addext", "basicConstraints=critical,CA:TRUE",
                "-addext", "keyUsage=critical,keyCertSign,cRLSign",
            ])
            .status()
            .unwrap()
            .success());
        assert!(std::process::Command::new("openssl")
            .args([
                "req", "-newkey", "rsa:2048",
                "-keyout", leaf_key.to_str().unwrap(),
                "-out", leaf_csr.to_str().unwrap(),
                "-nodes", "-subj", "/CN=127.0.0.1",
            ])
            .status()
            .unwrap()
            .success());
        std::fs::write(&leaf_ext, "subjectAltName=IP:127.0.0.1,DNS:localhost\n").unwrap();
        assert!(std::process::Command::new("openssl")
            .args([
                "x509", "-req",
                "-in", leaf_csr.to_str().unwrap(),
                "-CA", ca_cert.to_str().unwrap(),
                "-CAkey", ca_key.to_str().unwrap(),
                "-CAcreateserial",
                "-out", leaf_cert.to_str().unwrap(),
                "-days", "1",
                "-extfile", leaf_ext.to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .success());

        let instance_id = "bbbbbbbb-2222-4333-8444-cccccccccccc";
        let server_script = r#"
import http.server, ssl, sys
cert, key, port_file, instance_id = sys.argv[1:5]
root_calls = 0

class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def do_GET(self):
        global root_calls
        if self.path == "/healthz":
            body = b'{"status":"ok","service":"fullmag-api"}'
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("x-api-contract-version", "1.0.0")
            self.send_header("x-fullmag-api-instance", instance_id)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)
        elif self.path == "/":
            root_calls += 1
            if root_calls == 1:
                body = b"<!doctype html><html><body>Fullmag Control Room</body></html>"
                self.send_response(200)
                self.send_header("Content-Type", "text/html")
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(body)
            else:
                self.send_response(302)
                self.send_header("Location", "http://127.0.0.1/downgrade")
                self.send_header("Content-Length", "0")
                self.send_header("Connection", "close")
                self.end_headers()
        else:
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
    def log_message(self, fmt, *args):
        pass

srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(certfile=cert, keyfile=key)
srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
with open(port_file, "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
"#;
        let mut child = std::process::Command::new("python3")
            .args([
                "-c",
                server_script,
                leaf_cert.to_str().unwrap(),
                leaf_key.to_str().unwrap(),
                port_path.to_str().unwrap(),
                instance_id,
            ])
            .spawn()
            .expect("spawn HTTPS static control room mock");

        let mut https_port = 0u16;
        for _ in 0..100 {
            if let Ok(text) = std::fs::read_to_string(&port_path) {
                if let Ok(p) = text.trim().parse::<u16>() {
                    https_port = p;
                    break;
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert_ne!(https_port, 0, "HTTPS mock server did not write port");

        let https_endpoint = super::ApiEndpoint {
            scheme: "https".to_string(),
            host: "127.0.0.1".to_string(),
            port: https_port,
        };
        assert_eq!(
            super::static_control_room_web_url(&https_endpoint),
            format!("https://127.0.0.1:{https_port}/"),
            "static packaged HTTPS control room web_url must use https:// endpoint, never http://localhost"
        );

        // Without trusted CA, verified TLS readiness must fail closed.
        assert!(
            !super::static_control_room_is_ready_for_endpoint(&https_endpoint, Duration::from_secs(3)),
            "static HTTPS readiness must reject untrusted certificates"
        );

        // With trusted CA installed, verified TLS readiness succeeds on 200 OK
        // and rejects a 302 redirect (redirect::Policy::none()).
        *super::TEST_HTTPS_ROOT_CERT_PEM.write().unwrap() = Some(std::fs::read(&ca_cert).unwrap());
        assert!(
            super::static_control_room_is_ready_for_endpoint(&https_endpoint, Duration::from_secs(5)),
            "static HTTPS readiness must succeed over verified TLS on 200 OK"
        );
        assert!(
            !super::static_control_room_is_ready_for_endpoint(&https_endpoint, Duration::from_secs(5)),
            "static HTTPS readiness must not follow redirects"
        );

        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn packaged_install_root_is_derived_from_bin_executable() {
        let root =
            std::env::temp_dir().join(format!("fullmag-packaged-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::create_dir_all(root.join(".fullmag")).unwrap();

        assert_eq!(
            packaged_install_root(&root.join("bin").join("fullmag")),
            Some(root.clone())
        );
        assert_eq!(
            packaged_install_root(&root.join("target").join("fullmag")),
            None
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_canonical_control_room_dev_server_fails_closed_without_legacy_fallback() {
        let root = std::env::temp_dir().join(format!(
            "fullmag-control-room-missing-v2-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let legacy_root = root.join("apps").join("legacy".to_string() + "_web");
        std::fs::create_dir_all(&legacy_root).unwrap();
        std::fs::write(legacy_root.join("dev-server.mjs"), "legacy").unwrap();

        let error = browser_control_room_assets(&root, true).unwrap_err();

        let error_text = error.to_string().replace('\\', "/");
        assert!(error_text.contains("apps/control-room/dev-server.mjs"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn canonical_control_room_wins_when_reference_tree_exists() {
        let root = std::env::temp_dir().join(format!(
            "fullmag-control-room-canonical-v2-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("apps/control-room")).unwrap();
        let legacy_root = root.join("apps").join("legacy".to_string() + "_web");
        std::fs::create_dir_all(&legacy_root).unwrap();
        std::fs::write(root.join("apps/control-room/dev-server.mjs"), "v2").unwrap();
        std::fs::write(legacy_root.join("dev-server.mjs"), "legacy").unwrap();

        let (web_dir, _, _, _available) = browser_control_room_assets(&root, true).unwrap();

        assert_eq!(web_dir, root.join("apps/control-room"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn packaged_static_control_room_uses_bundled_web_tree() {
        let root = std::env::temp_dir().join(format!(
            "fullmag-control-room-packaged-v2-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let web = root.join(".fullmag").join("local").join("web");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(web.join("index.html"), "static").unwrap();
        std::fs::write(web.join("dev-server.mjs"), "server").unwrap();

        let (web_dir, static_root, _, available) =
            browser_control_room_assets(&root, false).unwrap();

        assert_eq!(web_dir, web);
        assert_eq!(static_root, web);
        assert_eq!(available, command_exists("node"));
        std::fs::remove_dir_all(root).unwrap();
    }
}

pub(crate) struct ControlPlaneReady {
    pub api_port: u16,
    pub api_endpoint: ApiEndpoint,
    pub web_url: String,
    pub web_port: u16,
    pub api_child: Option<std::process::Child>,
    pub frontend_child: Option<std::process::Child>,
    pub development_owner: Option<crate::development_api_owner::OwnerLaunch>,
    pub window_bridge: Option<LocalAuthorizedWindowBridge>,
}

fn control_room_node_program(root: &Path, dev_mode: bool) -> Option<PathBuf> {
    if !dev_mode {
        let bundled = root.join("bin").join(format!("node{EXE_SUFFIX}"));
        if bundled.is_file() {
            return Some(bundled);
        }
    }
    command_exists("node").then(|| PathBuf::from("node"))
}

fn browser_control_room_assets(
    root: &Path,
    dev_mode: bool,
) -> Result<(PathBuf, PathBuf, PathBuf, bool)> {
    // The v2 Control Room is the only supported runtime frontend. Legacy paths
    // remain reference material and must never be selected by the launcher.
    let mut v2_dir = root.join("apps").join("control-room");
    let mut dev_server = v2_dir.join("dev-server.mjs");
    // Installed bundles keep only the exported web tree.  The small Node
    // wrapper is staged beside it so static Control Room startup does not
    // depend on the build checkout being present on the target machine.
    if !dev_mode && !dev_server.is_file() {
        for candidate in [
            root.join("web").join("dev-server.mjs"),
            root.join(".fullmag")
                .join("local")
                .join("web")
                .join("dev-server.mjs"),
        ] {
            if candidate.is_file() {
                v2_dir = candidate
                    .parent()
                    .expect("dev-server candidate should have a parent")
                    .to_path_buf();
                dev_server = candidate;
                break;
            }
        }
    }
    if dev_mode && !dev_server.is_file() {
        bail!(
            "canonical Control Room frontend is unavailable: expected {}",
            dev_server.display()
        );
    }
    let repo_local_static_web_root = root.join(".fullmag").join("local").join("web");
    let repo_built_static_web_root = if v2_dir.ends_with("web") {
        v2_dir.clone()
    } else {
        v2_dir.join("out")
    };
    let static_web_root = if repo_local_static_web_root.join("index.html").is_file() {
        repo_local_static_web_root
    } else {
        repo_built_static_web_root
    };
    let external_control_room_available = if dev_mode {
        control_room_node_program(root, dev_mode).is_some() && dev_server.is_file()
    } else {
        control_room_node_program(root, dev_mode).is_some()
            && dev_server.is_file()
            && static_web_root.join("index.html").is_file()
    };
    Ok((
        v2_dir,
        static_web_root,
        root.join(".fullmag").join("control-room-mode.txt"),
        external_control_room_available,
    ))
}

pub(crate) fn bootstrap_control_plane(
    session_id: &str,
    dev_mode: bool,
    requested_port: Option<u16>,
    live_workspace: Option<&LocalLiveWorkspace>,
) -> Result<ControlPlaneReady> {
    let restore_from_stdin = development_restore_requested(dev_mode, live_workspace.is_some())?;
    let root = repo_root();
    let state_root = runtime_state_root(&root);
    let log_dir = state_root.join("logs");
    let url_file = state_root.join("control-room-url.txt");
    let listen_port_file = state_root.join("control-room-listen-port.txt");
    let log_suffix = session_id
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
        .collect::<String>();
    let log_suffix = if log_suffix.is_empty() {
        "session".to_string()
    } else {
        log_suffix
    };
    let api_log_path = log_dir.join(format!("fullmag-api-{log_suffix}.log"));
    let web_log_path = log_dir.join(format!("control-room-{log_suffix}.log"));
    let (web_dir, static_web_root, _mode_file, external_control_room_available) =
        browser_control_room_assets(&root, dev_mode)?;
    // When FULLMAG_API_AUTH_TOKEN is configured in non-dev (packaged/static)
    // mode, serve the packaged UI from fullmag-api behind LocalAuthorizedWindowBridge
    // instead of an unauthenticated Node dev-server proxy.
    let external_control_room_available =
        external_control_room_available && (dev_mode || api_auth_token_from_env().is_none());
    let mode_file = state_root.join("control-room-mode.txt");
    fs::create_dir_all(&log_dir)?;
    prune_control_room_logs(&log_dir);

    let stream_api_logs_to_terminal = dev_mode
        || std::env::var("FULLMAG_API_LOG_TO_TERMINAL")
            .ok()
            .map(|raw| {
                let value = raw.trim().to_ascii_lowercase();
                value == "1" || value == "true" || value == "yes" || value == "on"
            })
            .unwrap_or(false);
    let stream_web_logs_to_terminal = dev_mode
        || std::env::var("FULLMAG_WEB_LOG_TO_TERMINAL")
            .ok()
            .map(|raw| {
                let value = raw.trim().to_ascii_lowercase();
                value == "1" || value == "true" || value == "yes" || value == "on"
            })
            .unwrap_or(false);

    let web_port = resolve_web_port(requested_port, &listen_port_file)?;
    let mut development_owner = None;
    let endpoint = api_endpoint();
    let api_child = if endpoint.port != 0 && api_bridge_is_ready_for_resolved_endpoint(&endpoint) {
        if restore_from_stdin {
            bail!("private development restore requires a newly owned API; refusing API reuse");
        }
        terminal_logger().emit(
            TerminalLogSource::Api,
            format!("reusing fullmag-api at {} ...", endpoint.base_url()),
        );
        None
    } else {
        if endpoint.scheme != "http" || !is_loopback_host(&endpoint.host) {
            bail!(
                "configured remote/HTTPS API {} is not ready; refusing to spawn a local fallback API",
                endpoint.base_url()
            );
        }
        development_owner = crate::development_api_owner::OwnerLaunch::from_environment(
            dev_mode,
            live_workspace.is_some(),
        )?;
        terminal_logger().emit(
            TerminalLogSource::Api,
            format!("starting fullmag-api on :{} ...", api_port()),
        );
        let api_log = fs::File::create(&api_log_path).context("failed to create api log")?;
        let api_err = api_log.try_clone()?;
        if stream_api_logs_to_terminal {
            terminal_logger().emit(
                TerminalLogSource::Api,
                format!(
                    "streaming fullmag-api logs to terminal in compact labeled mode (full log still saved to {})",
                    api_log_path.display()
                ),
            );
        } else {
            terminal_logger().emit(
                TerminalLogSource::Api,
                format!("fullmag-api logs: {}", api_log_path.display()),
            );
        }

        let self_exe = std::env::current_exe().unwrap_or_default();
        let restart_origin = development_owner
            .as_ref()
            .map(|_| format!("http://localhost:{web_port}"));
        let expected_instance_id = uuid::Uuid::new_v4().to_string();
        let mut api_child = BootstrapProcessGuard::new(ChildProcess(spawn_fullmag_api(
            &root,
            &self_exe,
            api_log,
            api_err,
            external_control_room_available,
            stream_api_logs_to_terminal,
            restore_from_stdin,
            development_owner.as_ref().map(|owner| owner.token()),
            restart_origin.as_deref(),
            Some(&expected_instance_id),
        )?));
        wait_for_api_ready_with_expected_instance(
            api_port(),
            &mut api_child.process_mut().0,
            Duration::from_secs(60),
            Some(&expected_instance_id),
        )?;
        Some(api_child)
    };

    if let Some(live_workspace) = live_workspace {
        // The publisher is already running and has a pending snapshot from
        // workspace startup.  Keep the first sync off the bootstrap critical
        // path so a busy API cannot delay or abort Control Room startup.
        live_workspace.publish_snapshot();
    }

    let desired_signature = control_room_launch_signature(dev_mode, &api_base_url());

    if external_control_room_available {
        let public_url = frontend_public_url(web_port)?;
        let web_cache_dir = web_dir.join(".next");
        let current_mode = fs::read_to_string(&mode_file).ok();

        if port_is_listening(web_port)
            && (!frontend_is_ready(web_port)
                || current_mode.as_deref().map(str::trim) != Some(desired_signature.as_str()))
        {
            terminal_logger().emit(
                TerminalLogSource::Web,
                format!("restarting control room on :{} ...", web_port),
            );
            stop_control_room_frontend_processes(web_port);
            if dev_mode {
                let _ = fs::remove_dir_all(&web_cache_dir);
            }
        }

        let mut frontend_child = None;
        if !frontend_is_ready(web_port) {
            terminal_logger().emit(
                TerminalLogSource::Web,
                format!("starting control room on :{} ...", web_port),
            );
            let web_log =
                fs::File::create(&web_log_path).context("failed to create frontend log")?;
            let web_err = web_log.try_clone()?;
            let terminal_log_file = if stream_web_logs_to_terminal {
                Some(
                    web_log
                        .try_clone()
                        .context("failed to clone frontend log file for terminal streaming")?,
                )
            } else {
                None
            };

            let node_program = control_room_node_program(&root, dev_mode)
                .context("Control Room Node runtime is unavailable")?;
            let mut command = ProcessCommand::new(node_program);
            command
                .args([
                    "dev-server.mjs",
                    "--hostname",
                    "0.0.0.0",
                    "--port",
                    &web_port.to_string(),
                    "--api-target",
                    &api_base_url(),
                ])
                .current_dir(&web_dir)
                .env("FULLMAG_API_PROXY_TARGET", api_base_url())
                .env("FULLMAG_WEB_PUBLIC_HOST", web_public_host())
                .stdin(Stdio::null());
            if stream_web_logs_to_terminal {
                terminal_logger().emit(
                    TerminalLogSource::Web,
                    format!(
                        "streaming control room logs to terminal in compact labeled mode (full log still saved to {})",
                        web_log_path.display()
                    ),
                );
                command.stdout(Stdio::piped()).stderr(Stdio::piped());
            } else {
                terminal_logger().emit(
                    TerminalLogSource::Web,
                    format!("control room logs: {}", web_log_path.display()),
                );
                command.stdout(web_log).stderr(web_err);
            }
            configure_child_process(&mut command);

            if !dev_mode {
                command
                    .arg("--static-root")
                    .arg(&static_web_root)
                    .env("FULLMAG_STATIC_WEB_ROOT", &static_web_root);
            }

            let mut child = BootstrapProcessGuard::new(ChildProcess(
                command
                    .spawn()
                    .context("failed to spawn control room server")?,
            ));
            if let Some(log_file) = terminal_log_file {
                terminal_logger().attach_child(
                    &mut child.process_mut().0,
                    TerminalLogSource::Web,
                    log_file,
                )?;
            }
            frontend_child = Some(child);

            let _ = fs::write(&mode_file, &desired_signature);

            let bootstrap_deadline = Instant::now() + Duration::from_secs(90);
            let frontend_ready = loop {
                if Instant::now() >= bootstrap_deadline {
                    break false;
                }
                if frontend_is_ready_for_bootstrap(web_port) {
                    break true;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            };
            if !frontend_ready {
                bail!("control room did not become ready on :{}", web_port);
            }
        } else {
            terminal_logger().emit(
                TerminalLogSource::Web,
                format!("reusing control room on :{}", web_port),
            );
        }

        let _ = fs::write(&url_file, &public_url);
        let _ = fs::write(&listen_port_file, web_port.to_string());

        return Ok(ControlPlaneReady {
            api_port: endpoint.port,
            api_endpoint: endpoint,
            web_url: format!("{public_url}/"),
            web_port,
            api_child: api_child.map(|child| child.release().0),
            frontend_child: frontend_child.map(|child| child.release().0),
            development_owner,
            window_bridge: None,
        });
    }

    if !dev_mode {
        if let Some(auth_token) = api_auth_token_from_env() {
            let expected_instance_id = pinned_api_auth_instance_for_url(&endpoint.base_url())
                .or_else(|| trusted_expected_api_instance_id().ok().flatten())
                .context(
                    "packaged Control Room with FULLMAG_API_AUTH_TOKEN requires a verified pinned API instance",
                )?;
            let bridge = LocalAuthorizedWindowBridge::start(
                endpoint.clone(),
                expected_instance_id,
                auth_token,
            )?;
            if !bridge.verify_static_root_ready(Duration::from_secs(20)) {
                bail!(
                    "built control room did not become ready through the local authorized window bridge for {}; rebuild the static control room with `make web-build-static` or `just build-static-control-room`, or run `fullmag --dev ...`",
                    endpoint.base_url()
                );
            }
            let bridge_web_url = bridge.web_url();
            let bridge_port = bridge.port();
            return Ok(ControlPlaneReady {
                api_port: endpoint.port,
                api_endpoint: endpoint,
                web_url: bridge_web_url,
                web_port: bridge_port,
                api_child: api_child.map(|child| child.release().0),
                frontend_child: None,
                development_owner,
                window_bridge: Some(bridge),
            });
        }

        if !static_control_room_is_ready_for_endpoint(&endpoint, Duration::from_secs(20)) {
            bail!(
                "built control room did not become ready at {}; rebuild the static control room with `make web-build-static` or `just build-static-control-room`, or run `fullmag --dev ...`",
                endpoint.base_url()
            );
        }

        let static_web_url = static_control_room_web_url(&endpoint);
        return Ok(ControlPlaneReady {
            api_port: endpoint.port,
            api_endpoint: endpoint,
            web_url: static_web_url,
            web_port,
            api_child: api_child.map(|child| child.release().0),
            frontend_child: None,
            development_owner,
            window_bridge: None,
        });
    }

    bail!(
        "control room dev mode requires the canonical Control Room frontend at apps/control-room/dev-server.mjs; run `just build-static-control-room` and omit `--dev`, or install the Control Room dependencies"
    )
}

fn prune_control_room_logs(log_dir: &Path) {
    let retention_days = std::env::var("FULLMAG_LOG_RETENTION_DAYS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(14)
        .clamp(1, 3650);
    let cutoff = std::time::SystemTime::now()
        .checked_sub(Duration::from_secs(retention_days.saturating_mul(86_400)));
    let Ok(entries) = fs::read_dir(log_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_session_log = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                (name.starts_with("fullmag-api-") || name.starts_with("control-room-"))
                    && name.ends_with(".log")
            });
        if !is_session_log {
            continue;
        }
        let should_remove = cutoff
            .zip(
                fs::metadata(&path)
                    .and_then(|metadata| metadata.modified())
                    .ok(),
            )
            .is_some_and(|(cutoff, modified)| modified < cutoff);
        if should_remove {
            let _ = fs::remove_file(path);
        }
    }
}

pub(crate) fn open_in_browser(ready: &ControlPlaneReady) {
    terminal_logger().emit(
        TerminalLogSource::Web,
        format!("gui server: {}", ready.web_url),
    );
    terminal_logger().emit(
        TerminalLogSource::Api,
        format!("swagger ui: {}", swagger_ui_url()),
    );
    terminal_logger().emit(
        TerminalLogSource::Api,
        format!("openapi json: {}", openapi_json_url()),
    );
    match which_opener() {
        Ok(opener) => {
            let args = browser_open_args(&opener, &ready.web_url);
            if let Err(error) = ProcessCommand::new(&opener)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                terminal_logger().emit(
                    TerminalLogSource::Cli,
                    format!(
                        "browser auto-launch failed via {opener}: {error}; open {} manually",
                        ready.web_url
                    ),
                );
            }
        }
        Err(error) => {
            terminal_logger().emit(
                TerminalLogSource::Cli,
                format!(
                    "browser auto-launch unavailable: {error}; open {} manually",
                    ready.web_url
                ),
            );
        }
    }
}

fn find_fullmag_ui_binary() -> Result<PathBuf> {
    let root = repo_root();
    let self_exe = std::env::current_exe().unwrap_or_default();
    let candidates = [
        self_exe.with_file_name(format!("fullmag-ui{EXE_SUFFIX}")),
        root.join(".fullmag")
            .join("local")
            .join("bin")
            .join(format!("fullmag-ui{EXE_SUFFIX}")),
        root.join("target")
            .join("debug")
            .join(format!("fullmag-ui{EXE_SUFFIX}")),
        root.join("target")
            .join("release")
            .join(format!("fullmag-ui{EXE_SUFFIX}")),
        root.join("target")
            .join(std::env::consts::ARCH)
            .join("debug")
            .join(format!("fullmag-ui{EXE_SUFFIX}")),
        root.join("target")
            .join("x86_64-pc-windows-msvc")
            .join("debug")
            .join(format!("fullmag-ui{EXE_SUFFIX}")),
        root.join("target")
            .join("x86_64-pc-windows-msvc")
            .join("release")
            .join(format!("fullmag-ui{EXE_SUFFIX}")),
    ];
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| anyhow::anyhow!("fullmag-ui not built yet"))
}

fn build_open_in_tauri_env(
    ready: &ControlPlaneReady,
    intent: &str,
    api_instance_id: &str,
) -> Result<Vec<(String, String)>> {
    let instance = uuid::Uuid::parse_str(api_instance_id).context("invalid API instance pin")?;
    if instance.is_nil() || instance.to_string() != api_instance_id {
        bail!("API instance pin must be a canonical nonzero UUID");
    }
    let ui_url = format!(
        "{}workspace/?fullmag_api_instance={api_instance_id}",
        ready.web_url.trim_end_matches('/').to_owned() + "/"
    );
    let (api_base_url, is_bridged) = match ready.window_bridge.as_ref() {
        Some(bridge) => (bridge.base_url(), true),
        None => (ready.api_endpoint.base_url(), false),
    };
    let mut env = vec![
        ("FULLMAG_UI_URL".to_string(), ui_url),
        ("FULLMAG_API_BASE".to_string(), format!("{api_base_url}/")),
        (
            "FULLMAG_API_INSTANCE_ID".to_string(),
            api_instance_id.to_string(),
        ),
        ("FULLMAG_LAUNCH_INTENT".to_string(), intent.to_string()),
    ];
    if !is_bridged
        && (ready.api_endpoint.scheme.eq_ignore_ascii_case("https")
            || !is_loopback_host(&ready.api_endpoint.host))
    {
        env.push(("FULLMAG_API_URL".to_string(), api_base_url));
    }
    Ok(env)
}

pub(crate) fn open_in_tauri(
    ready: &ControlPlaneReady,
    intent: &str,
    api_instance_id: &str,
) -> Result<std::process::Child> {
    let env = build_open_in_tauri_env(ready, intent, api_instance_id)?;
    let ui_exe = find_fullmag_ui_binary()?;
    let mut command = ProcessCommand::new(&ui_exe);
    for (key, value) in env {
        command.env(key, value);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    configure_child_process(&mut command);
    let child = command
        .spawn()
        .with_context(|| format!("failed to launch fullmag-ui: {}", ui_exe.display()))?;
    Ok(child)
}

pub(crate) fn spawn_control_room(
    session_id: &str,
    dev_mode: bool,
    requested_port: Option<u16>,
    live_workspace: &LocalLiveWorkspace,
    ui_plan: crate::script_launch::UiPlan,
) -> Result<(
    u16,
    Option<std::process::Child>,
    Option<std::process::Child>,
    Option<LocalAuthorizedWindowBridge>,
)> {
    use crate::script_launch::UiPlan;
    let ready =
        bootstrap_control_plane(session_id, dev_mode, requested_port, Some(live_workspace))?;
    match ui_plan {
        UiPlan::Browser | UiPlan::None => open_in_browser(&ready),
        // The launching host opens its own window for this API.
        UiPlan::DesktopHost => {}
        UiPlan::DesktopSelf => {
            let root = repo_root();
            let opened =
                fullmag_runtime_control::application_attach::prepare_for_authoring_with_target(
                    &root,
                    &runtime_state_root(&root),
                    api_connection_target_for_endpoint(&ready.api_endpoint),
                )
                .map_err(anyhow::Error::from)
                .and_then(|binding| open_in_tauri(&ready, "workspace", binding.api_instance_id()));
            if let Err(error) = opened {
                eprintln!(
                    "[fullmag] could not open the desktop window ({error:#}); opening the browser"
                );
                open_in_browser(&ready);
            }
        }
    }
    Ok((
        ready.web_port,
        ready.api_child,
        ready.frontend_child,
        ready.window_bridge,
    ))
}

fn resolve_web_port(requested: Option<u16>, listen_port_file: &Path) -> Result<u16> {
    const CANDIDATE_PORTS: &[u16] = &[3000, 3001, 3002, 3003, 3004, 3005, 3010];

    if let Some(port) = requested {
        if port_is_listening(port) || port_is_bindable(port) {
            return Ok(port);
        }
        bail!(
            "requested --web-port={port} is not available for the 0.0.0.0 frontend listener; choose another port or stop the process using it"
        );
    }

    if let Ok(stored) = fs::read_to_string(listen_port_file) {
        if let Ok(port) = stored.trim().parse::<u16>() {
            if port != 0 && (port_is_listening(port) || port_is_bindable(port)) {
                return Ok(port);
            }
        }
    }

    for &port in CANDIDATE_PORTS {
        if port_is_listening(port) {
            return Ok(port);
        }
    }

    for &port in CANDIDATE_PORTS {
        if port_is_bindable(port) {
            return Ok(port);
        }
    }

    bail!("no free port found in {:?}", CANDIDATE_PORTS)
}

pub(crate) fn port_is_listening(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(200),
    )
    .is_ok()
}

pub(crate) fn port_is_bindable(port: u16) -> bool {
    std::net::TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, port)).is_ok()
}

#[cfg(test)]
mod web_port_tests {
    use super::{port_is_bindable, resolve_web_port};
    use std::net::TcpListener;

    #[test]
    fn wildcard_occupied_port_is_not_reported_as_bindable() {
        let listener = TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, 0))
            .expect("wildcard test listener should bind");
        let port = listener
            .local_addr()
            .expect("wildcard test listener should have an address")
            .port();

        assert!(!port_is_bindable(port));
    }

    #[test]
    fn explicit_occupied_web_port_is_rejected_before_frontend_spawn() {
        let listener = TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, 0))
            .expect("wildcard test listener should bind");
        let port = listener
            .local_addr()
            .expect("wildcard test listener should have an address")
            .port();
        let url_file = std::env::temp_dir().join(format!(
            "fullmag-control-room-port-test-{}",
            std::process::id()
        ));

        let error = resolve_web_port(Some(port), &url_file)
            .expect_err("an occupied explicit web port must fail before spawning Next");
        assert!(error.to_string().contains("--web-port"));
    }
}

fn allocate_ephemeral_api_port() -> Result<u16> {
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::from(LOOPBACK_V4_OCTETS), 0))?;
    let port = listener.local_addr()?.port();
    if port == 0 {
        bail!("kernel returned port 0 for loopback API listener probe");
    }
    Ok(port)
}

fn frontend_is_ready(port: u16) -> bool {
    frontend_is_ready_with_timeout(port, Duration::from_millis(500))
}

fn frontend_is_ready_for_bootstrap(port: u16) -> bool {
    frontend_is_ready_with_timeout(port, Duration::from_secs(20))
}

fn static_control_room_web_url(endpoint: &ApiEndpoint) -> String {
    if endpoint.scheme.eq_ignore_ascii_case("https") || !is_loopback_host(&endpoint.host) {
        format!("{}/", endpoint.base_url())
    } else {
        format!("{}/", web_public_url(endpoint.port))
    }
}

fn static_control_room_is_ready_for_endpoint(endpoint: &ApiEndpoint, timeout: Duration) -> bool {
    if probe_fullmag_api_health_for_endpoint(endpoint).is_none() {
        return false;
    }

    let client = if endpoint.scheme.eq_ignore_ascii_case("https") {
        let Some(client) = build_https_probe_client_for_host(&endpoint.host, timeout) else {
            return false;
        };
        client
    } else {
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none());
        if is_loopback_host(&endpoint.host) {
            builder = builder.no_proxy();
        }
        let Ok(client) = builder.build() else {
            return false;
        };
        client
    };

    let url = format!("{}/", endpoint.base_url());
    client
        .get(&url)
        .send()
        .map(|response| response.status().is_success())
        .unwrap_or(false)
}

fn frontend_is_ready_with_timeout(port: u16, timeout: Duration) -> bool {
    if !port_is_listening(port) {
        return false;
    }

    // Disable redirect following: a 3xx response means the server is up and responding.
    // Without this, a Next.js dev server that redirects / -> /workspace would cause reqwest
    // to follow the redirect. The redirect target is compiled lazily and may not be ready
    // within the timeout, producing a false-negative that triggers an unnecessary restart.
    reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("frontend readiness client should build")
        .get(format!("http://{LOCALHOST_HTTP_HOST}:{port}/"))
        .send()
        .map(|response| {
            let status = response.status();
            status.is_success() || status.is_redirection()
        })
        .unwrap_or(false)
}

fn stop_control_room_frontend_processes(port: u16) {
    #[cfg(windows)]
    {
        let needle = format!(":{port}");
        if let Ok(output) = ProcessCommand::new("netstat")
            .args(["-ano", "-p", "tcp"])
            .stdin(Stdio::null())
            .output()
        {
            let text = String::from_utf8_lossy(&output.stdout);
            let mut pids = std::collections::BTreeSet::new();
            for line in text.lines() {
                let fields = line.split_whitespace().collect::<Vec<_>>();
                if fields.len() >= 5
                    && fields[0].eq_ignore_ascii_case("TCP")
                    && fields[1].contains(&needle)
                    && fields[3].eq_ignore_ascii_case("LISTENING")
                {
                    if let Ok(pid) = fields[4].parse::<u32>() {
                        pids.insert(pid);
                    }
                }
            }
            for pid in pids {
                let _ = ProcessCommand::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }

    #[cfg(not(windows))]
    {
        let hosts = [
            "0.0.0.0".to_string(),
            std::net::Ipv4Addr::from(LOOPBACK_V4_OCTETS).to_string(),
            LOCALHOST_HTTP_HOST.to_string(),
        ];
        for host in hosts {
            for pattern in [
                format!("next dev --hostname {host} --port {port}"),
                format!("next dev .*--hostname {host}.*--port {port}"),
                format!("next dev .*--hostname {host}.*-p {port}"),
                format!("next dev .*--port {port}"),
                format!("next dev .*-p {port}"),
                format!("node dev-server.mjs --hostname {host} --port {port}"),
                format!("node dev-server.mjs .*--hostname {host}.*--port {port}"),
            ] {
                let _ = ProcessCommand::new("pkill")
                    .args(["-f", &pattern])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }

    let deadline = Instant::now() + Duration::from_secs(5);
    while port_is_listening(port) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FullmagApiHealthIdentity {
    instance_id: Option<String>,
}

fn header_value_case_insensitive<'a>(headers: &'a str, name: &str) -> Option<&'a str> {
    for line in headers.lines().skip(1) {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case(name) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn connect_api_tcp(host: &str, port: u16, timeout: Duration) -> Option<std::net::TcpStream> {
    use std::net::ToSocketAddrs;
    let normalized = host.trim().trim_start_matches('[').trim_end_matches(']');
    if normalized.is_empty() {
        return None;
    }
    if let Ok(ip) = normalized.parse::<std::net::IpAddr>() {
        return std::net::TcpStream::connect_timeout(&std::net::SocketAddr::new(ip, port), timeout)
            .ok();
    }
    let addrs = (normalized, port).to_socket_addrs().ok()?;
    for addr in addrs {
        if let Ok(stream) = std::net::TcpStream::connect_timeout(&addr, timeout) {
            return Some(stream);
        }
    }
    None
}

fn format_http_host_header(host: &str, port: u16) -> String {
    format!("{}:{port}", format_url_host(host))
}

struct RawHttpResponse {
    status_code: u16,
    headers_raw: String,
    body: Vec<u8>,
    will_close: bool,
}

fn read_http_response(
    reader: &mut BufReader<&mut std::net::TcpStream>,
    max_body_bytes: usize,
) -> Option<RawHttpResponse> {
    const MAX_HEADER_BYTES: usize = 64 * 1024;
    let mut header_buf = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line).ok()?;
        if n == 0 {
            return None;
        }
        header_buf.extend_from_slice(&line);
        if header_buf.len() > MAX_HEADER_BYTES {
            return None;
        }
        if header_buf.ends_with(b"\r\n\r\n") || header_buf.ends_with(b"\n\n") {
            break;
        }
    }
    let headers_raw = String::from_utf8(header_buf).ok()?;
    let first_line = headers_raw.lines().next()?;
    let mut parts = first_line.split_whitespace();
    let version = parts.next()?;
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return None;
    }
    let status_code = parts.next()?.parse::<u16>().ok()?;

    let connection =
        header_value_case_insensitive(&headers_raw, "connection").map(|v| v.to_ascii_lowercase());
    let mut will_close = if version == "HTTP/1.0" {
        !connection
            .as_deref()
            .is_some_and(|v| v.split(',').any(|token| token.trim() == "keep-alive"))
    } else {
        connection
            .as_deref()
            .is_some_and(|v| v.split(',').any(|token| token.trim() == "close"))
    };

    let transfer_encoding = header_value_case_insensitive(&headers_raw, "transfer-encoding")
        .map(|v| v.to_ascii_lowercase());
    let is_chunked = transfer_encoding
        .as_deref()
        .is_some_and(|v| v.split(',').any(|token| token.trim() == "chunked"));

    let mut body = Vec::new();
    if is_chunked {
        loop {
            let mut size_line = String::new();
            if reader.read_line(&mut size_line).ok()? == 0 {
                return None;
            }
            let size_hex = size_line.split(';').next()?.trim();
            let chunk_size = usize::from_str_radix(size_hex, 16).ok()?;
            if chunk_size == 0 {
                loop {
                    let mut trailer = String::new();
                    let n = reader.read_line(&mut trailer).ok()?;
                    if n == 0 || trailer == "\r\n" || trailer == "\n" {
                        break;
                    }
                }
                break;
            }
            if body.len().checked_add(chunk_size)? > max_body_bytes {
                return None;
            }
            let start = body.len();
            body.resize(start + chunk_size, 0);
            reader.read_exact(&mut body[start..]).ok()?;
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf).ok()?;
            if &crlf != b"\r\n" {
                return None;
            }
        }
    } else if let Some(len_str) = header_value_case_insensitive(&headers_raw, "content-length") {
        let content_len = len_str.parse::<usize>().ok()?;
        if content_len > max_body_bytes {
            return None;
        }
        body.resize(content_len, 0);
        reader.read_exact(&mut body).ok()?;
    } else {
        will_close = true;
        reader
            .take((max_body_bytes + 1) as u64)
            .read_to_end(&mut body)
            .ok()?;
        if body.len() > max_body_bytes {
            return None;
        }
    }

    Some(RawHttpResponse {
        status_code,
        headers_raw,
        body,
        will_close,
    })
}

fn parse_fullmag_api_health_parts(
    status_code: u16,
    headers: &str,
    body: &[u8],
) -> Option<FullmagApiHealthIdentity> {
    if status_code != 200 {
        return None;
    }
    let body_str = std::str::from_utf8(body).ok()?;
    let document = serde_json::from_str::<serde_json::Value>(body_str.trim()).ok()?;
    let object = document.as_object()?;
    if object.get("status").and_then(serde_json::Value::as_str) != Some("ok")
        || object.get("service").and_then(serde_json::Value::as_str) != Some("fullmag-api")
    {
        return None;
    }
    if let Some(contract) = header_value_case_insensitive(headers, "x-api-contract-version") {
        if contract != "1.0.0" {
            return None;
        }
    }
    let instance_id = header_value_case_insensitive(headers, "x-fullmag-api-instance")
        .filter(|id| !id.contains(['\r', '\n']))
        .map(str::to_string);
    Some(FullmagApiHealthIdentity { instance_id })
}

fn probe_fullmag_api_health_for_host(host: &str, port: u16) -> Option<FullmagApiHealthIdentity> {
    let mut stream = connect_api_tcp(host, port, Duration::from_millis(250))?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let host_header = format_http_host_header(host, port);
    let request =
        format!("GET /healthz HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    let mut reader = BufReader::new(&mut stream);
    let response = read_http_response(&mut reader, 64 * 1024)?;
    parse_fullmag_api_health_parts(response.status_code, &response.headers_raw, &response.body)
}

fn probe_fullmag_api_health_for_endpoint(endpoint: &ApiEndpoint) -> Option<FullmagApiHealthIdentity> {
    if endpoint.scheme.eq_ignore_ascii_case("https") {
        probe_https_fullmag_api_health(endpoint)
    } else {
        probe_fullmag_api_health_for_host(&endpoint.host, endpoint.port)
    }
}

fn probe_fullmag_api_health(port: u16) -> Option<FullmagApiHealthIdentity> {
    if let Some(endpoint) = RESOLVED_API_ENDPOINT.get() {
        if endpoint.port == port {
            return probe_fullmag_api_health_for_endpoint(endpoint);
        }
    }
    let (scheme, host) = api_scheme_and_host();
    probe_fullmag_api_health_for_endpoint(&ApiEndpoint { scheme, host, port })
}

pub(crate) fn api_is_ready(port: u16) -> bool {
    probe_fullmag_api_health(port).is_some()
}

/// Probe an unpinned candidate endpoint during auto-discovery. Never transmits
/// `FULLMAG_API_AUTH_TOKEN` to an unverified listener and never pins it.
fn api_bridge_is_ready_for_discovery_endpoint(endpoint: &ApiEndpoint) -> bool {
    api_bridge_is_ready_with_policy_for_endpoint(endpoint, false, false, None)
}

#[cfg(test)]
fn api_bridge_is_ready_for_discovery(port: u16) -> bool {
    let (scheme, host) = api_scheme_and_host();
    api_bridge_is_ready_for_discovery_endpoint(&ApiEndpoint { scheme, host, port })
}

/// Probe an explicitly configured `FULLMAG_API_PORT`/`FULLMAG_API_URL` backend.
/// On HTTPS, TLS verifies the recipient before authenticating. On loopback HTTP,
/// requires a trusted launcher-supplied expected instance ID (`FULLMAG_API_INSTANCE_ID`
/// or `FULLMAG_ATTACHED_SESSION_SCOPE`) confirmed by unauthenticated `/healthz` on
/// the same persistent keep-alive connection before sending `FULLMAG_API_AUTH_TOKEN`,
/// and pins `(scheme, host, port, api_instance_id)` only after full verification.
fn api_bridge_is_ready_explicit_endpoint(endpoint: &ApiEndpoint) -> bool {
    let Ok(expected_instance) = trusted_expected_api_instance_id() else {
        return false;
    };
    let allow_unknown_snapshot = endpoint.scheme.eq_ignore_ascii_case("https")
        || !is_loopback_host(&endpoint.host)
        || expected_instance.is_some();
    api_bridge_is_ready_with_policy_for_endpoint(
        endpoint,
        allow_unknown_snapshot,
        true,
        expected_instance.as_deref(),
    )
}

#[cfg(test)]
fn api_bridge_is_ready_explicit(port: u16) -> bool {
    let (scheme, host) = api_scheme_and_host();
    api_bridge_is_ready_explicit_endpoint(&ApiEndpoint { scheme, host, port })
}

fn api_bridge_is_ready_for_resolved_endpoint(endpoint: &ApiEndpoint) -> bool {
    if api_port_is_explicit() {
        api_bridge_is_ready_explicit_endpoint(endpoint)
    } else {
        clear_pinned_api_auth_target();
        api_bridge_is_ready_for_discovery_endpoint(endpoint)
    }
}

// A freshly spawned API may be compiled directly with `cargo run` and thus
// have an unknown source snapshot.  It is still safe to accept that child
// when its commit matches the launcher and the complete API contract matches;
// reuse of an already listening process remains strict and fail-closed.
fn api_bridge_is_ready_for_startup_endpoint(
    endpoint: &ApiEndpoint,
    expected_instance_id: Option<&str>,
) -> bool {
    api_bridge_is_ready_with_policy_for_endpoint(endpoint, true, true, expected_instance_id)
}

fn api_bridge_is_ready_for_startup_for_host(
    host: &str,
    port: u16,
    expected_instance_id: Option<&str>,
) -> bool {
    api_bridge_is_ready_for_startup_endpoint(
        &ApiEndpoint {
            scheme: "http".to_string(),
            host: host.to_string(),
            port,
        },
        expected_instance_id,
    )
}

fn api_bridge_is_ready_for_startup(port: u16, expected_instance_id: Option<&str>) -> bool {
    let host = api_host();
    api_bridge_is_ready_for_startup_for_host(&host, port, expected_instance_id)
}

pub(crate) const API_AUTH_TOKEN_ENV: &str = "FULLMAG_API_AUTH_TOKEN";

pub(crate) fn api_auth_token_from_env() -> Option<String> {
    std::env::var(API_AUTH_TOKEN_ENV)
        .ok()
        .map(|raw| raw.trim().to_string())
        .filter(|trimmed| !trimmed.is_empty() && !trimmed.contains(['\r', '\n']))
}

fn format_api_auth_header_line(token: Option<&str>) -> String {
    match token
        .map(str::trim)
        .filter(|trimmed| !trimmed.is_empty() && !trimmed.contains(['\r', '\n']))
    {
        Some(token) => format!("Authorization: Bearer {token}\r\n"),
        None => String::new(),
    }
}

fn format_api_instance_header_line(instance_id: Option<&str>) -> String {
    match instance_id
        .map(str::trim)
        .filter(|trimmed| !trimmed.is_empty() && !trimmed.contains(['\r', '\n']))
    {
        Some(id) => format!("x-fullmag-api-instance: {id}\r\n"),
        None => String::new(),
    }
}

fn build_api_bridge_probe_request_for_host(
    host_header: &str,
    token: Option<&str>,
    instance_id: Option<&str>,
    keep_alive: bool,
) -> String {
    let conn = if keep_alive { "keep-alive" } else { "close" };
    format!(
        "POST /v1/internal/live/current/snapshot HTTP/1.1\r\nHost: {host_header}\r\n{}{}Content-Type: application/json\r\nContent-Length: 2\r\nConnection: {conn}\r\n\r\n{{}}",
        format_api_auth_header_line(token),
        format_api_instance_header_line(instance_id),
    )
}

fn build_api_openapi_probe_request_for_host(
    host_header: &str,
    token: Option<&str>,
    instance_id: Option<&str>,
    keep_alive: bool,
) -> String {
    let conn = if keep_alive { "keep-alive" } else { "close" };
    format!(
        "GET /v2/platform/openapi.json HTTP/1.1\r\nHost: {host_header}\r\n{}{}Connection: {conn}\r\n\r\n",
        format_api_auth_header_line(token),
        format_api_instance_header_line(instance_id),
    )
}

#[cfg(test)]
fn build_api_bridge_probe_request(token: Option<&str>) -> String {
    build_api_bridge_probe_request_for_host("localhost", token, None, false)
}

#[cfg(test)]
fn build_api_openapi_probe_request(token: Option<&str>) -> String {
    build_api_openapi_probe_request_for_host("localhost", token, None, false)
}

/// Attach `x-fullmag-api-instance: <pinned_instance>` and (when configured)
/// `Authorization: Bearer <token>` ONLY when `url`'s `(scheme, host, port)`
/// matches the verified pinned Fullmag API target (explicitly configured or
/// launched & verified by this CLI process). Never attaches credentials to an
/// unpinned/auto-discovered, mismatched-host, or non-loopback `http://` target.
#[cfg(test)]
pub(crate) fn with_api_auth_for_url(
    mut request: reqwest::blocking::RequestBuilder,
    url: &str,
) -> reqwest::blocking::RequestBuilder {
    let Some(pinned_instance) = pinned_api_auth_instance_for_url(url) else {
        return request;
    };
    request = request.header("x-fullmag-api-instance", pinned_instance);
    match api_auth_token_from_env() {
        Some(token) => request.bearer_auth(token),
        None => request,
    }
}

fn api_bridge_is_ready_with_policy_for_endpoint(
    endpoint: &ApiEndpoint,
    allow_unknown_snapshot: bool,
    allow_auth: bool,
    expected_instance_id: Option<&str>,
) -> bool {
    if allow_auth && ensure_transport_security_for_auth(&endpoint.scheme, &endpoint.host).is_err() {
        return false;
    }
    if endpoint.scheme.eq_ignore_ascii_case("https") {
        return api_bridge_is_ready_https_keepalive(
            endpoint,
            allow_unknown_snapshot,
            allow_auth,
            expected_instance_id,
        );
    }
    api_bridge_is_ready_http_keepalive(
        &endpoint.host,
        endpoint.port,
        allow_unknown_snapshot,
        allow_auth,
        expected_instance_id,
    )
}

#[cfg(test)]
fn api_bridge_is_ready_with_policy_for_host(
    host: &str,
    port: u16,
    allow_unknown_snapshot: bool,
    allow_auth: bool,
) -> bool {
    api_bridge_is_ready_with_policy_for_endpoint(
        &ApiEndpoint {
            scheme: "http".to_string(),
            host: host.to_string(),
            port,
        },
        allow_unknown_snapshot,
        allow_auth,
        None,
    )
}

/// Verify an HTTP Fullmag API endpoint over a SINGLE persistent HTTP/1.1 keep-alive
/// TCP connection: unauthenticated `/healthz` -> `/v2/platform/openapi.json` ->
/// `/v1/internal/live/current/snapshot`. Never opens a second TCP connection if the
/// server closes the socket or returns a mismatched `x-fullmag-api-instance`.
fn api_bridge_is_ready_http_keepalive(
    host: &str,
    port: u16,
    allow_unknown_snapshot: bool,
    allow_auth: bool,
    expected_instance_id: Option<&str>,
) -> bool {
    let mut stream = match connect_api_tcp(host, port, Duration::from_millis(500)) {
        Some(stream) => stream,
        None => return false,
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let host_header = format_http_host_header(host, port);

    // 1. Unauthenticated /healthz on the keep-alive socket.
    let health_req =
        format!("GET /healthz HTTP/1.1\r\nHost: {host_header}\r\nConnection: keep-alive\r\n\r\n");
    if stream.write_all(health_req.as_bytes()).is_err() {
        return false;
    }
    let mut reader = BufReader::new(&mut stream);
    let Some(health_resp) = read_http_response(&mut reader, 64 * 1024) else {
        return false;
    };
    let Some(health) = parse_fullmag_api_health_parts(
        health_resp.status_code,
        &health_resp.headers_raw,
        &health_resp.body,
    ) else {
        return false;
    };
    let instance_id = health
        .instance_id
        .as_deref()
        .filter(|id| !id.trim().is_empty());
    if let Some(expected) = expected_instance_id {
        if instance_id != Some(expected) {
            return false;
        }
    }
    if health_resp.will_close {
        return false;
    }

    let has_auth_token = api_auth_token_from_env().is_some();
    let trusted_instance_matches = expected_instance_id
        .map(str::trim)
        .filter(|expected| !expected.is_empty())
        .is_some_and(|expected| instance_id == Some(expected));
    // On plaintext loopback HTTP, NEVER transmit FULLMAG_API_AUTH_TOKEN and
    // NEVER pin the listener for bearer auth unless /healthz on THIS EXACT
    // keep-alive socket confirmed a trusted launcher-supplied expected instance.
    if allow_auth && has_auth_token && !trusted_instance_matches {
        return false;
    }
    let send_auth = allow_auth && trusted_instance_matches;
    let token = (send_auth && has_auth_token)
        .then(api_auth_token_from_env)
        .flatten();

    // 2. OpenAPI compatibility check on the EXACT SAME live socket, carrying x-fullmag-api-instance.
    let _ = reader
        .get_mut()
        .set_read_timeout(Some(Duration::from_secs(5)));
    let _ = reader
        .get_mut()
        .set_write_timeout(Some(Duration::from_millis(750)));
    let openapi_req = build_api_openapi_probe_request_for_host(
        &host_header,
        token.as_deref(),
        instance_id,
        true,
    );
    if reader.get_mut().write_all(openapi_req.as_bytes()).is_err() {
        return false;
    }
    let Some(openapi_resp) = read_http_response(&mut reader, 16 * 1024 * 1024) else {
        return false;
    };
    if openapi_resp.status_code != 200 {
        return false;
    }
    if let Some(expected_instance) = instance_id {
        if header_value_case_insensitive(&openapi_resp.headers_raw, "x-fullmag-api-instance")
            != Some(expected_instance)
        {
            return false;
        }
    }
    if !api_openapi_parts_are_compatible(
        &openapi_resp.headers_raw,
        &openapi_resp.body,
        allow_unknown_snapshot,
    ) {
        return false;
    }
    if openapi_resp.will_close {
        return false;
    }

    // 3. Bridge snapshot probe on the EXACT SAME live socket, carrying x-fullmag-api-instance.
    let _ = reader
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(750)));
    let bridge_req = build_api_bridge_probe_request_for_host(
        &host_header,
        token.as_deref(),
        instance_id,
        false,
    );
    if reader.get_mut().write_all(bridge_req.as_bytes()).is_err() {
        return false;
    }
    let Some(bridge_resp) = read_http_response(&mut reader, 1024 * 1024) else {
        return false;
    };
    if !matches!(bridge_resp.status_code, 200 | 400 | 422) {
        return false;
    }
    if let Some(expected_instance) = instance_id {
        if let Some(observed_instance) =
            header_value_case_insensitive(&bridge_resp.headers_raw, "x-fullmag-api-instance")
        {
            if observed_instance != expected_instance {
                return false;
            }
        }
    }
    if send_auth {
        if let Some(verified_instance) = instance_id {
            pin_verified_api_auth_target("http", host, port, verified_instance);
        }
    }
    true
}

/// Verify an HTTPS Fullmag API endpoint over a keep-alive TLS client (no redirects):
/// unauthenticated `/healthz` -> `/v2/platform/openapi.json` -> `/v1/internal/live/current/snapshot`.
fn api_bridge_is_ready_https_keepalive(
    endpoint: &ApiEndpoint,
    allow_unknown_snapshot: bool,
    allow_auth: bool,
    expected_instance_id: Option<&str>,
) -> bool {
    let Some(client) = build_https_probe_client_for_host(&endpoint.host, Duration::from_secs(5))
    else {
        return false;
    };
    let Some((health, will_close)) = probe_https_fullmag_api_health_with_client(&client, endpoint)
    else {
        return false;
    };
    let Some(instance_id) = health
        .instance_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
    else {
        return false;
    };
    if let Some(expected) = expected_instance_id {
        if instance_id != expected {
            return false;
        }
    }
    if will_close {
        return false;
    }

    let token = allow_auth.then(api_auth_token_from_env).flatten();
    let base = endpoint.base_url();

    // 2. OpenAPI compatibility over HTTPS with x-fullmag-api-instance pin.
    let mut openapi_req = client
        .get(format!("{base}/v2/platform/openapi.json"))
        .header("x-fullmag-api-instance", instance_id)
        .header(reqwest::header::CONNECTION, "keep-alive");
    if let Some(ref t) = token {
        openapi_req = openapi_req.bearer_auth(t);
    }
    let Ok(openapi_resp) = openapi_req.send() else {
        return false;
    };
    if openapi_resp.status() != reqwest::StatusCode::OK {
        return false;
    }
    if openapi_resp
        .headers()
        .get("x-api-contract-version")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        != Some("1.0.0")
    {
        return false;
    }
    if openapi_resp
        .headers()
        .get("x-fullmag-api-instance")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        != Some(instance_id)
    {
        return false;
    }
    let openapi_will_close = openapi_resp
        .headers()
        .get(reqwest::header::CONNECTION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case("close")));
    let Ok(document) = openapi_resp.json::<serde_json::Value>() else {
        return false;
    };
    if !api_openapi_document_is_compatible(&document, allow_unknown_snapshot) || openapi_will_close
    {
        return false;
    }

    // 3. Bridge snapshot probe over HTTPS with x-fullmag-api-instance pin.
    let mut bridge_req = client
        .post(format!("{base}/v1/internal/live/current/snapshot"))
        .header("x-fullmag-api-instance", instance_id)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body("{}");
    if let Some(ref t) = token {
        bridge_req = bridge_req.bearer_auth(t);
    }
    let Ok(bridge_resp) = bridge_req.send() else {
        return false;
    };
    let status = bridge_resp.status().as_u16();
    if !matches!(status, 200 | 400 | 422) {
        return false;
    }
    if let Some(observed) = bridge_resp
        .headers()
        .get("x-fullmag-api-instance")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        if observed != instance_id {
            return false;
        }
    }
    if allow_auth {
        pin_verified_api_auth_target(&endpoint.scheme, &endpoint.host, endpoint.port, instance_id);
    }
    true
}

#[cfg(test)]
fn api_openapi_is_compatible_with_policy_for_host(
    host: &str,
    port: u16,
    allow_unknown_snapshot: bool,
    allow_auth: bool,
    expected_instance_id: Option<&str>,
) -> bool {
    let mut stream = match connect_api_tcp(host, port, Duration::from_millis(500)) {
        Some(stream) => stream,
        None => return false,
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(750)));
    let token = allow_auth.then(api_auth_token_from_env).flatten();
    let host_header = format_http_host_header(host, port);
    let request = build_api_openapi_probe_request_for_host(
        &host_header,
        token.as_deref(),
        expected_instance_id,
        false,
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut reader = BufReader::new(&mut stream);
    let Some(response) = read_http_response(&mut reader, 16 * 1024 * 1024) else {
        return false;
    };
    if response.status_code != 200 {
        return false;
    }
    if let Some(expected_instance) = expected_instance_id {
        if header_value_case_insensitive(&response.headers_raw, "x-fullmag-api-instance")
            != Some(expected_instance)
        {
            return false;
        }
    }
    api_openapi_parts_are_compatible(&response.headers_raw, &response.body, allow_unknown_snapshot)
}

#[cfg(test)]
fn api_openapi_is_compatible_with_policy(
    port: u16,
    allow_unknown_snapshot: bool,
    allow_auth: bool,
    expected_instance_id: Option<&str>,
) -> bool {
    let host = api_host();
    api_openapi_is_compatible_with_policy_for_host(
        &host,
        port,
        allow_unknown_snapshot,
        allow_auth,
        expected_instance_id,
    )
}

#[cfg(test)]
fn api_openapi_response_is_compatible(response: &str) -> bool {
    api_openapi_response_is_compatible_with_identity(response, false)
}

#[cfg(test)]
fn api_openapi_response_is_compatible_with_identity(
    response: &str,
    allow_unknown_snapshot: bool,
) -> bool {
    let Some((headers, body)) = response.split_once("\r\n\r\n") else {
        return false;
    };
    if !(response.starts_with("HTTP/1.1 200") || response.starts_with("HTTP/1.0 200")) {
        return false;
    }
    api_openapi_parts_are_compatible(headers, body.as_bytes(), allow_unknown_snapshot)
}

fn api_openapi_parts_are_compatible(
    headers: &str,
    body: &[u8],
    allow_unknown_snapshot: bool,
) -> bool {
    if header_value_case_insensitive(headers, "x-api-contract-version") != Some("1.0.0") {
        return false;
    }
    let Ok(document) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    api_openapi_document_is_compatible(&document, allow_unknown_snapshot)
}

fn api_openapi_document_is_compatible(
    document: &serde_json::Value,
    allow_unknown_snapshot: bool,
) -> bool {
    const REQUIRED_STAGE_KINDS: [&str; 7] = [
        "add_field_drive",
        "add_mask_field_drive",
        "update_mask_field_drive",
        "remove_field_drive",
        "table_autosave",
        "autosave",
        "fft_response",
    ];
    let Some(paths) = document.get("paths").and_then(serde_json::Value::as_object) else {
        return false;
    };
    let Some(stage_kinds) = document
        .get("x-fullmag-study-primitive-stage-kinds")
        .and_then(serde_json::Value::as_array)
    else {
        return false;
    };
    if !api_build_identity_is_compatible_with_unknown(document, allow_unknown_snapshot) {
        return false;
    }

    paths.contains_key("/v2/sessions/current/model/scene")
        && paths.contains_key("/v2/sessions/current/data/mesh-region-memberships")
        && paths.contains_key("/v2/sessions/current/simulation/objects/{object_id}/metrics")
        && REQUIRED_STAGE_KINDS.iter().all(|required| {
            stage_kinds
                .iter()
                .any(|kind| kind.as_str() == Some(required))
        })
}

fn api_build_identity_is_compatible_with_unknown(
    document: &serde_json::Value,
    allow_unknown_snapshot: bool,
) -> bool {
    let Some(remote) = document
        .get("x-fullmag-build-identity")
        .and_then(serde_json::Value::as_object)
    else {
        return false;
    };
    let Some(remote_commit) = remote.get("git_commit").and_then(serde_json::Value::as_str) else {
        return false;
    };
    let Some(remote_snapshot) = remote
        .get("source_snapshot_sha256")
        .and_then(serde_json::Value::as_str)
    else {
        return false;
    };
    let local = fullmag_build_info::identity();
    if remote_commit != local.git_commit {
        return false;
    }

    // A health check plus the commit is not enough for reuse: two dirty
    // worktrees can share the same HEAD while compiling different API code.
    // Unknown snapshots therefore fail closed and force a fresh API process.
    if local.source_snapshot_sha256 == "unknown" || remote_snapshot == "unknown" {
        return allow_unknown_snapshot
            && local.source_snapshot_sha256 == "unknown"
            && remote_snapshot == "unknown";
    }
    remote_snapshot == local.source_snapshot_sha256
}

pub(crate) fn current_live_api_client() -> &'static reqwest::blocking::Client {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("current live API client should build")
    })
}

fn current_live_snapshot_api_client() -> &'static reqwest::blocking::Client {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(180))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("current live snapshot API client should build")
    })
}

pub(crate) fn sync_current_live_snapshot(
    session_id: &str,
    payload: &CurrentLiveSnapshotPayload,
    scope: &LivePublisherScope,
) -> Result<()> {
    sync_current_live_snapshot_with_owner(session_id, payload, None, scope)
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct TerminalSnapshotOwner {
    pub session_id: String,
    pub run_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_epoch: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_scope_epoch: Option<String>,
    pub require_empty: bool,
}

pub(crate) fn capture_terminal_snapshot_owner_with_scope(
    session_id: &str,
    run_id: &str,
    publisher_scope: Option<&LivePublisherScope>,
) -> Result<Option<TerminalSnapshotOwner>> {
    capture_terminal_snapshot_owner_at_base(&api_base_url(), session_id, run_id, publisher_scope)
}

fn capture_terminal_snapshot_owner_at_base(
    api_base: &str,
    session_id: &str,
    run_id: &str,
    publisher_scope: Option<&LivePublisherScope>,
) -> Result<Option<TerminalSnapshotOwner>> {
    let url = session_status_api_url_for_base(api_base, session_id);
    ensure_url_transport_security_for_auth(&url)?;
    let pinned_instance = pinned_api_auth_instance_for_url(&url);
    let mut extra_headers = Vec::new();
    let mut fallback_instance = None;
    if let Some(scope) = publisher_scope {
        if let Some(scope_header) = scope.current_scope_header_for_session(session_id)? {
            extra_headers.push((live_publisher_scope::HEADER_NAME.to_string(), scope_header));
        }
        if pinned_instance.is_none() && api_auth_token_from_env().is_none() {
            fallback_instance = scope.current_api_instance_id();
        }
    }
    let response = send_verified_api_request(
        "GET",
        &url,
        &extra_headers,
        None,
        fallback_instance.as_deref(),
        Duration::from_secs(20),
        DEFAULT_MAX_API_RESPONSE_BYTES,
    )
    .context("terminal owner status request failed")?;
    if response.status == 404 {
        return Ok(None);
    }
    response
        .error_for_status()
        .context("terminal owner status unavailable")?;
    let status: serde_json::Value = response
        .json()
        .context("terminal owner status malformed")?;
    terminal_snapshot_owner_from_status(&status, session_id, run_id).map(Some)
}

fn terminal_snapshot_owner_from_status(status: &serde_json::Value, session_id: &str, run_id: &str) -> Result<TerminalSnapshotOwner> {
    if session_id.is_empty() || run_id.is_empty()
        || status.pointer("/session/session_id").and_then(serde_json::Value::as_str) != Some(session_id)
        || status.pointer("/run/run_id").and_then(serde_json::Value::as_str) != Some(run_id) {
        bail!("terminal publication current session/run owner changed");
    }
    let scope = status.pointer("/session/request_scope_epoch").and_then(serde_json::Value::as_str)
        .context("terminal request scope missing")?;
    let (instance, counter) = scope.rsplit_once(':').context("terminal request scope malformed")?;
    if instance.is_empty() { bail!("terminal request scope instance missing"); }
    let epoch: u64 = counter.parse().context("terminal request scope counter malformed")?;
    Ok(TerminalSnapshotOwner { session_id: session_id.into(), run_id: run_id.into(),
        session_epoch: Some(epoch), request_scope_epoch: Some(scope.into()), require_empty: false })
}

pub(crate) fn sync_current_live_terminal_snapshot(session_id: &str, payload: &CurrentLiveSnapshotPayload,
    owner: &TerminalSnapshotOwner, scope: &LivePublisherScope) -> Result<()> {
    if owner.session_id != session_id { bail!("terminal snapshot owner/session mismatch"); }
    sync_current_live_snapshot_with_owner(session_id, payload, Some(owner), scope)
}

fn sync_current_live_snapshot_with_owner(session_id: &str, payload: &CurrentLiveSnapshotPayload,
    owner: Option<&TerminalSnapshotOwner>, scope: &LivePublisherScope) -> Result<()> {
    let url = internal_live_api_url("snapshot");
    let mut request = current_live_snapshot_api_client().post(&url);
    if let Some(owner) = owner {
        request = request.header("x-fullmag-terminal-owner", serde_json::to_string(owner)?);
    }
    scope.send(session_id, &url, request
        .json(&CurrentLiveSnapshotRequest {
            session_id,
            session: payload.session.as_ref(),
            session_status: payload.session_status.as_deref(),
            metadata: payload.metadata.as_ref(),
            mesh_workspace: payload.mesh_workspace.as_ref(),
            stage_execution: payload.stage_execution.as_ref(),
            simulation_preparation: payload.simulation_preparation.as_ref(),
            run: payload.run.as_ref(),
            live_state: payload.live_state.as_ref(),
            frozen_spins_runtime_status: payload.frozen_spins_runtime_status.as_ref(),
            latest_scalar_row: payload.latest_scalar_row.as_ref(),
            latest_fields: payload.latest_fields.as_ref(),
            replace_latest_fields: payload.replace_latest_fields,
            field_generation: payload.field_generation.as_ref(),
            preview_fields: payload.preview_fields.as_deref(),
            clear_preview_cache: payload.clear_preview_cache,
            engine_log: payload.engine_log.as_deref(),
            solver_profile: payload.solver_profile.as_ref(),
            fem_mesh: payload.fem_mesh.as_ref(),
        })
    )
}

#[cfg(test)]
mod terminal_snapshot_owner_tests {
    use super::*;

    fn status(scope: &str) -> serde_json::Value {
        serde_json::json!({
            "session": { "session_id": "session", "session_epoch": "scientific-epoch",
                "request_scope_epoch": scope },
            "run": { "run_id": "run" }
        })
    }

    #[test]
    fn pins_atomic_counter_from_request_scope_not_scientific_epoch() {
        let owner = terminal_snapshot_owner_from_status(&status("instance:17"), "session", "run").unwrap();
        assert_eq!(owner.session_epoch, Some(17));
        assert_eq!(owner.request_scope_epoch.as_deref(), Some("instance:17"));
        assert!(!owner.require_empty);
    }

    #[test]
    fn invalid_owner_or_scope_is_rejected() {
        for scope in ["", "instance", ":17", "instance:invalid"] {
            assert!(terminal_snapshot_owner_from_status(&status(scope), "session", "run").is_err());
        }
        assert!(terminal_snapshot_owner_from_status(&status("instance:17"), "other", "run").is_err());
        assert!(terminal_snapshot_owner_from_status(&status("instance:17"), "session", "other").is_err());
    }

    #[test]
    fn empty_admission_omits_unobserved_epoch_fields() {
        let owner = TerminalSnapshotOwner { session_id: "session".into(), run_id: "run".into(),
            session_epoch: None, request_scope_epoch: None, require_empty: true };
        assert_eq!(serde_json::to_value(owner).unwrap(), serde_json::json!({
            "session_id": "session", "run_id": "run", "require_empty": true
        }));
    }

    #[test]
    fn capture_terminal_snapshot_owner_targets_explicit_session_status_with_scope_and_auth() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        struct AuthReset(Option<std::ffi::OsString>);
        impl Drop for AuthReset {
            fn drop(&mut self) {
                super::clear_pinned_api_auth_target();
                match &self.0 {
                    Some(v) => std::env::set_var(super::API_AUTH_TOKEN_ENV, v),
                    None => std::env::remove_var(super::API_AUTH_TOKEN_ENV),
                }
            }
        }

        let _guard = super::TEST_AUTH_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _reset = AuthReset(std::env::var_os(super::API_AUTH_TOKEN_ENV));
        let instance_id = "cccccccc-1111-4222-8333-dddddddddddd";
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let captured_srv = std::sync::Arc::clone(&captured);

        let body = serde_json::json!({
            "session": {
                "session_id": "session-b",
                "session_epoch": "session-b@epoch-9",
                "request_scope_epoch": format!("{instance_id}:9")
            },
            "run": { "run_id": "run-b" }
        })
        .to_string();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept terminal owner probe");
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            loop {
                let mut buf = [0u8; 4096];
                let n = match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                if req.starts_with("GET /healthz ") {
                    let health = r#"{"status":"ok","service":"fullmag-api"}"#;
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{health}",
                        health.len()
                    );
                    stream.write_all(reply.as_bytes()).expect("write healthz");
                    continue;
                }
                *captured_srv.lock().unwrap() = req;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).expect("write response");
                break;
            }
        });

        std::env::set_var(super::API_AUTH_TOKEN_ENV, "terminal-owner-secret");
        super::pin_verified_api_auth_target_for_test("http", "127.0.0.1", port, instance_id);
        let bound_scope = super::live_publisher_scope::LivePublisherScope::from_expected_scope_for_test(Some(
            super::live_publisher_scope::ExpectedSessionScope {
                session_id: "session-b".to_string(),
                session_epoch: "session-b@epoch-9".to_string(),
                request_scope_epoch: format!("{instance_id}:9"),
            },
        ));
        let owner = super::capture_terminal_snapshot_owner_at_base(
            &format!("http://127.0.0.1:{port}"),
            "session-b",
            "run-b",
            Some(&bound_scope),
        )
        .expect("capture_terminal_snapshot_owner_at_base must succeed")
        .expect("terminal owner must be present");

        server.join().unwrap();
        assert_eq!(owner.session_id, "session-b");
        assert_eq!(owner.run_id, "run-b");
        assert_eq!(owner.session_epoch, Some(9));
        assert_eq!(
            owner.request_scope_epoch.as_deref(),
            Some(format!("{instance_id}:9").as_str())
        );

        let req = captured.lock().unwrap().clone();
        let lower = req.to_ascii_lowercase();
        assert!(
            req.starts_with("GET /v2/sessions/session-b/status "),
            "terminal owner probe must target /v2/sessions/session-b/status, got: {req}"
        );
        assert!(
            lower.contains("authorization: bearer terminal-owner-secret"),
            "terminal owner probe must attach Bearer auth: {req}"
        );
        assert!(
            lower.contains(&format!("x-fullmag-api-instance: {instance_id}")),
            "terminal owner probe must attach pinned instance header: {req}"
        );
        assert!(
            lower.contains("x-fullmag-session-scope: session=session-b&"),
            "terminal owner probe must attach x-fullmag-session-scope: {req}"
        );
    }
}

fn sync_current_live_session_frame(
    session_id: &str,
    payload: &CurrentLiveSnapshotPayload,
    scope: &LivePublisherScope,
) -> Result<()> {
    let url = internal_live_api_url("session");
    scope.send(session_id, &url, current_live_api_client()
        .post(&url)
        .json(&CurrentLiveSessionFrameRequest {
            session_id,
            session: payload.session.as_ref(),
            session_status: payload.session_status.as_deref(),
            metadata: payload.metadata.as_ref(),
            mesh_workspace: payload.mesh_workspace.as_ref(),
            stage_execution: payload.stage_execution.as_ref(),
            simulation_preparation: payload.simulation_preparation.as_ref(),
            run: payload.run.as_ref(),
        })
    )
}

fn sync_current_live_runtime_frame(
    session_id: &str,
    payload: &CurrentLiveSnapshotPayload,
    scope: &LivePublisherScope,
) -> Result<()> {
    let url = internal_live_api_url("runtime");
    scope.send(session_id, &url, current_live_api_client()
        .post(&url)
        .json(&CurrentLiveRuntimeFrameRequest {
            session_id,
            live_state: payload.live_state.as_ref(),
            frozen_spins_runtime_status: payload.frozen_spins_runtime_status.as_ref(),
            engine_log: payload.engine_log.as_deref(),
            solver_profile: payload.solver_profile.as_ref(),
            fem_mesh: payload.fem_mesh.as_ref(),
        })
    )
}

fn sync_current_live_scalar_frame(
    session_id: &str,
    payload: &CurrentLiveSnapshotPayload,
    scope: &LivePublisherScope,
) -> Result<()> {
    let url = internal_live_api_url("scalars");
    scope.send(session_id, &url, current_live_api_client()
        .post(&url)
        .json(&CurrentLiveScalarFrameRequest {
            session_id,
            latest_scalar_row: payload.latest_scalar_row.as_ref(),
        })
    )
}

fn sync_current_live_field_frame(
    session_id: &str,
    payload: &CurrentLiveSnapshotPayload,
    scope: &LivePublisherScope,
) -> Result<()> {
    let url = internal_live_api_url("fields");
    scope.send(session_id, &url, current_live_api_client()
        .post(&url)
        .json(&CurrentLiveFieldFrameRequest {
            session_id,
            latest_fields: payload.latest_fields.as_ref(),
            replace_latest_fields: payload.replace_latest_fields,
            field_generation: payload.field_generation.as_ref(),
            preview_fields: payload.preview_fields.as_deref(),
            clear_preview_cache: payload.clear_preview_cache,
        })
    )
}

fn sync_current_live_heartbeat(session_id: &str, scope: &LivePublisherScope) -> Result<()> {
    let url = internal_live_api_url("heartbeat");
    scope.send(session_id, &url, current_live_api_client()
        .post(&url)
        .json(&serde_json::json!({ "session_id": session_id }))
    )
}

fn payload_has_current_live_delta(payload: &CurrentLiveSnapshotPayload) -> bool {
    payload.replace_latest_fields
        || payload.latest_scalar_row.is_some()
        || payload_routes_to_current_live_session_frame(payload)
        || payload.live_state.is_some()
        || payload.frozen_spins_runtime_status.is_some()
        || payload.engine_log.is_some()
        || payload.solver_profile.is_some()
        || payload.fem_mesh.is_some()
        || payload.latest_fields.is_some()
        || payload.preview_fields.is_some()
        || payload.clear_preview_cache
}

fn payload_routes_to_current_live_session_frame(payload: &CurrentLiveSnapshotPayload) -> bool {
    payload.session.is_some()
        || payload.session_status.is_some()
        || payload.metadata.is_some()
        || payload.mesh_workspace.is_some()
        || payload.stage_execution.is_some()
        || payload.simulation_preparation.is_some()
        || payload.run.is_some()
}

fn sync_current_live_delta_with<SnapshotSync, ScalarSync, SessionSync, RuntimeSync, FieldSync>(
    session_id: &str,
    payload: &CurrentLiveSnapshotPayload,
    mut snapshot_sync: SnapshotSync,
    mut scalar_sync: ScalarSync,
    mut session_sync: SessionSync,
    mut runtime_sync: RuntimeSync,
    mut field_sync: FieldSync,
) -> Result<()>
where
    SnapshotSync: FnMut(&str, &CurrentLiveSnapshotPayload) -> Result<()>,
    ScalarSync: FnMut(&str, &CurrentLiveSnapshotPayload) -> Result<()>,
    SessionSync: FnMut(&str, &CurrentLiveSnapshotPayload) -> Result<()>,
    RuntimeSync: FnMut(&str, &CurrentLiveSnapshotPayload) -> Result<()>,
    FieldSync: FnMut(&str, &CurrentLiveSnapshotPayload) -> Result<()>,
{
    if payload.replace_latest_fields || payload.mesh_reinitialization().is_some() {
        return snapshot_sync(session_id, payload);
    }

    if payload.latest_scalar_row.is_some() {
        scalar_sync(session_id, payload)?;
    }

    if payload_routes_to_current_live_session_frame(payload) {
        session_sync(session_id, payload)?;
    }

    if payload.live_state.is_some()
        || payload.frozen_spins_runtime_status.is_some()
        || payload.engine_log.is_some()
        || payload.solver_profile.is_some()
        || payload.fem_mesh.is_some()
    {
        runtime_sync(session_id, payload)?;
    }

    if payload.latest_fields.is_some()
        || payload.replace_latest_fields
        || payload.preview_fields.is_some()
        || payload.clear_preview_cache
    {
        field_sync(session_id, payload)?;
    }

    Ok(())
}

pub(crate) fn sync_current_live_delta(
    session_id: &str,
    payload: &CurrentLiveSnapshotPayload,
    scope: &LivePublisherScope,
) -> Result<()> {
    if !scope.is_bound()? {
        if payload.session.is_none() {
            bail!("publisher bootstrap requires a full canonical session snapshot");
        }
        return sync_current_live_snapshot(session_id, payload, scope);
    }
    if !payload_has_current_live_delta(payload) {
        return sync_current_live_heartbeat(session_id, scope);
    }
    sync_current_live_delta_with(
        session_id, payload,
        |id, value| sync_current_live_snapshot(id, value, scope),
        |id, value| sync_current_live_scalar_frame(id, value, scope),
        |id, value| sync_current_live_session_frame(id, value, scope),
        |id, value| sync_current_live_runtime_frame(id, value, scope),
        |id, value| sync_current_live_field_frame(id, value, scope),
    )
}

#[cfg(test)]
mod live_delta_routing_tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::{payload_routes_to_current_live_session_frame, sync_current_live_delta_with};
    use crate::simulation_preparation::SimulationPreparationState;
    use crate::types::{CurrentLiveScalarRow, CurrentLiveSnapshotPayload};

    fn payload_with_scalar_session_and_runtime() -> CurrentLiveSnapshotPayload {
        CurrentLiveSnapshotPayload {
            session_status: Some("running".to_string()),
            latest_scalar_row: Some(CurrentLiveScalarRow {
                kind: fullmag_quantities::StepDataKind::PhysicalObservation,
                solver_progress: None,
                step: 1,
                time: 0.0,
                solver_dt: 0.0,
                error_estimate: None,
                max_error: None,
                dt_suggested: None,
                rejected_attempts: 0,
                pseudo_time_s: None,
                active_runtime_s: None,
                mx: 1.0,
                my: 0.0,
                mz: 0.0,
                e_ex: 0.0,
                e_demag: 1.0,
                e_ext: 0.0,
                e_ani: 0.0,
                e_dmi: 0.0,
                e_rotated_dmi: 0.0,
                e_total: 1.0,
                max_dm_dt: 0.0,
                max_h_eff: 0.0,
                max_h_demag: 0.0,
                max_torque_Apm: 0.0,
                max_torque_T: 0.0,
                per_object_scalars: HashMap::new(),
                table_expressions: Vec::new(),
            }),
            engine_log: Some(Vec::new()),
            ..CurrentLiveSnapshotPayload::default()
        }
    }

    #[test]
    fn preparation_only_delta_routes_to_session_frame() {
        let payload = CurrentLiveSnapshotPayload {
            simulation_preparation: Some(SimulationPreparationState::new(
                "prep-routing",
                1_700_000_000_000,
            )),
            ..CurrentLiveSnapshotPayload::default()
        };

        assert!(payload_routes_to_current_live_session_frame(&payload));
    }

    #[test]
    fn scalar_frame_precedes_heavy_frames() {
        let payload = payload_with_scalar_session_and_runtime();
        let calls = RefCell::new(Vec::new());
        sync_current_live_delta_with(
            "session-1",
            &payload,
            |_, _| {
                calls.borrow_mut().push("snapshot");
                Ok(())
            },
            |_, _| {
                calls.borrow_mut().push("scalar");
                Ok(())
            },
            |_, _| {
                calls.borrow_mut().push("session");
                Ok(())
            },
            |_, _| {
                calls.borrow_mut().push("runtime");
                Ok(())
            },
            |_, _| {
                calls.borrow_mut().push("field");
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(calls.borrow()[..3], ["scalar", "session", "runtime"]);
    }

    #[test]
    fn scalar_failure_stops_before_heavy_frames() {
        let payload = payload_with_scalar_session_and_runtime();
        let calls = RefCell::new(Vec::new());
        let error = sync_current_live_delta_with(
            "session-1",
            &payload,
            |_, _| {
                calls.borrow_mut().push("snapshot");
                Ok(())
            },
            |_, _| {
                calls.borrow_mut().push("scalar");
                Err(anyhow::anyhow!("scalar failed"))
            },
            |_, _| {
                calls.borrow_mut().push("session");
                Ok(())
            },
            |_, _| {
                calls.borrow_mut().push("runtime");
                Ok(())
            },
            |_, _| {
                calls.borrow_mut().push("field");
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(*calls.borrow(), ["scalar"]);
        assert!(error.to_string().contains("scalar failed"));
    }

    #[test]
    fn terminal_replacement_routes_as_one_atomic_snapshot() {
        let mut payload = payload_with_scalar_session_and_runtime();
        payload.replace_latest_fields = true;
        payload.latest_fields = Some(Default::default());
        let calls = RefCell::new(Vec::new());

        sync_current_live_delta_with(
            "session-1",
            &payload,
            |_, _| {
                calls.borrow_mut().push("snapshot");
                Ok(())
            },
            |_, _| {
                calls.borrow_mut().push("scalar");
                Ok(())
            },
            |_, _| {
                calls.borrow_mut().push("session");
                Ok(())
            },
            |_, _| {
                calls.borrow_mut().push("runtime");
                Ok(())
            },
            |_, _| {
                calls.borrow_mut().push("field");
                Ok(())
            },
        )
        .unwrap();

        assert_eq!(*calls.borrow(), ["snapshot"]);
    }
}

/// Send a full `VisualizationStatePatch` JSON body to the visualization state endpoint before
/// the first control-room frame is painted.  Accepts the complete patch object (may include
/// `overrides`, `quantity`, `clip`, `vector_style`, `layers`, etc.).
/// Errors are non-fatal — the control room opens with defaults if the PATCH fails.
pub(crate) fn sync_initial_visualization_state(patch: serde_json::Value) -> Result<()> {
    let url = format!("{}/v2/sessions/current/visualization/state", api_base_url());
    let body = serde_json::to_vec(&patch).context("failed to serialize visualization state patch")?;
    let headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    send_verified_api_request(
        "PATCH",
        &url,
        &headers,
        Some(&body),
        None,
        Duration::from_secs(20),
        DEFAULT_MAX_API_RESPONSE_BYTES,
    )
    .context("failed to apply initial visualization state")?
    .error_for_status()
    .context("visualization state patch endpoint returned error")?;
    Ok(())
}

pub(crate) fn spawn_fullmag_api(
    root: &Path,
    self_exe: &Path,
    stdout: fs::File,
    stderr: fs::File,
    disable_static_control_room: bool,
    stream_logs_to_terminal: bool,
    restore_from_stdin: bool,
    development_owner_token: Option<&str>,
    development_restart_origin: Option<&str>,
    expected_instance_id: Option<&str>,
) -> Result<std::process::Child> {
    let packaged_root = packaged_install_root(self_exe);
    let runtime_root = packaged_root.clone().unwrap_or_else(|| root.to_path_buf());
    let state_root = runtime_state_root(&runtime_root);
    let sibling_api = self_exe.with_file_name(format!("fullmag-api{EXE_SUFFIX}"));
    let web_static_dir = {
        let candidates = [
            runtime_root.join(".fullmag").join("local").join("web"),
            runtime_root.join("web"),
            runtime_root.join("share").join("control-room"),
            root.join(".fullmag").join("local").join("web"),
            root.join("apps").join("control-room").join("out"),
        ];
        candidates
            .into_iter()
            .find(|candidate| candidate.join("index.html").is_file())
            .unwrap_or_else(|| runtime_root.join(".fullmag").join("local").join("web"))
    };
    let candidates = [
        sibling_api,
        runtime_root
            .join("bin")
            .join(format!("fullmag-api{EXE_SUFFIX}")),
        runtime_root
            .join(".fullmag")
            .join("local")
            .join("bin")
            .join(format!("fullmag-api{EXE_SUFFIX}")),
        root.join(".fullmag")
            .join("local")
            .join("bin")
            .join(format!("fullmag-api{EXE_SUFFIX}")),
    ];

    if let Some(path) = candidates.iter().find(|candidate| candidate.is_file()) {
        let mut command = ProcessCommand::new(path);
        let terminal_log_file = if stream_logs_to_terminal {
            Some(
                stdout
                    .try_clone()
                    .context("failed to clone api log file for terminal streaming")?,
            )
        } else {
            None
        };
        command
            .current_dir(&runtime_root)
            .env("FULLMAG_API_PORT", api_port().to_string())
            .env("FULLMAG_REPO_ROOT", &runtime_root)
            .env("FULLMAG_STATE_ROOT", &state_root)
            .env("FULLMAG_WEB_STATIC_DIR", &web_static_dir)
            .env_remove("FULLMAG_DEVELOPMENT_OWNER_TOKEN")
            .env_remove("FULLMAG_DEVELOPMENT_RESTART_COORDINATOR")
            .env_remove("FULLMAG_DEVELOPMENT_RESTART_UI_ORIGIN")
            .env_remove("FULLMAG_API_INSTANCE_ID")
            // The manager supplies bounded, verified input and closes its pipe.
            // API validation and its deadline remain authoritative; the CLI
            // must not consume or transform the canonical scene on the way.
            .stdin(if restore_from_stdin {
                Stdio::inherit()
            } else {
                Stdio::null()
            });
        if let Some(instance_id) = expected_instance_id {
            command.env("FULLMAG_API_INSTANCE_ID", instance_id);
        }
        if let Some(token) = development_owner_token {
            command.env("FULLMAG_DEVELOPMENT_OWNER_TOKEN", token);
            if let Some(origin) = development_restart_origin {
                command
                    .env("FULLMAG_DEVELOPMENT_RESTART_COORDINATOR", "1")
                    .env("FULLMAG_DEVELOPMENT_RESTART_UI_ORIGIN", origin);
            }
        }
        if stream_logs_to_terminal {
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
        } else {
            command.stdout(stdout).stderr(stderr);
        }
        configure_child_process(&mut command);
        configure_repo_local_library_env(&mut command, &runtime_root, Some(path));
        if disable_static_control_room {
            command.env("FULLMAG_DISABLE_STATIC_CONTROL_ROOM", "1");
        }
        let mut child = command
            .spawn()
            .with_context(|| format!("failed to spawn fullmag-api binary {}", path.display()))?;
        if let Some(log_file) = terminal_log_file {
            terminal_logger().attach_child(&mut child, TerminalLogSource::Api, log_file)?;
        }
        return Ok(child);
    }

    let install_hint = if packaged_root.is_some() {
        format!("packaged install rooted at {}", runtime_root.display())
    } else {
        "the configured Fullmag build output".to_string()
    };
    bail!(
        "fullmag-api binary is missing from {install_hint}; build fullmag-api beside the CLI before starting the runtime"
    )
}

#[cfg(unix)]
fn configure_child_process(command: &mut ProcessCommand) {
    #[cfg(target_os = "linux")]
    let launcher_is_init = std::process::id() == 1;

    unsafe {
        command.pre_exec(move || {
            if libc::setpgid(0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if should_reject_reparented_child(launcher_is_init, libc::getppid()) {
                    return Err(io::Error::from_raw_os_error(libc::ECHILD));
                }
            }
            Ok(())
        });
    }
}

#[cfg(target_os = "linux")]
fn should_reject_reparented_child(
    launcher_is_init: bool,
    observed_parent_pid: libc::pid_t,
) -> bool {
    !launcher_is_init && observed_parent_pid == 1
}

#[cfg(all(test, target_os = "linux"))]
mod child_process_tests {
    use super::should_reject_reparented_child;

    #[test]
    fn allows_pid_one_when_fullmag_is_the_container_init() {
        assert!(!should_reject_reparented_child(true, 1));
    }

    #[test]
    fn rejects_reparented_child_when_fullmag_is_not_init() {
        assert!(should_reject_reparented_child(false, 1));
    }

    #[test]
    fn allows_child_with_live_non_init_parent() {
        assert!(!should_reject_reparented_child(false, 4242));
    }
}

#[cfg(not(unix))]
fn configure_child_process(_command: &mut ProcessCommand) {}

fn terminate_child_process(child: &mut std::process::Child) {
    if child.try_wait().ok().flatten().is_some() {
        return;
    }
    #[cfg(unix)]
    {
        let pgid = child.id() as i32;
        unsafe {
            let _ = libc::kill(-pgid, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        unsafe {
            let _ = libc::kill(-pgid, libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    {
        let _ = ProcessCommand::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn configure_repo_local_library_env(
    command: &mut ProcessCommand,
    root: &Path,
    executable_path: Option<&Path>,
) {
    let mut library_dirs = Vec::new();
    if let Some(parent) = executable_path.and_then(|path| path.parent()) {
        library_dirs.push(parent.join("../lib"));
    }
    library_dirs.push(root.join(".fullmag").join("local").join("lib"));

    let Some(lib_dir) = library_dirs.into_iter().find(|path| path.is_dir()) else {
        return;
    };

    #[cfg(windows)]
    {
        let mut merged = OsString::from(lib_dir.as_os_str());
        if let Some(current) = std::env::var_os("PATH") {
            if !current.is_empty() {
                merged.push(";");
                merged.push(current);
            }
        }
        command.env("PATH", merged);
    }
    #[cfg(not(windows))]
    {
        let mut merged = OsString::from(lib_dir.as_os_str());
        if let Some(current) = std::env::var_os("LD_LIBRARY_PATH") {
            if !current.is_empty() {
                merged.push(":");
                merged.push(current);
            }
        }
        command.env("LD_LIBRARY_PATH", merged);
    }
}

fn wait_for_api_ready(port: u16, child: &mut std::process::Child, timeout: Duration) -> Result<()> {
    wait_for_api_ready_with_expected_instance(port, child, timeout, None)
}

fn wait_for_api_ready_with_expected_instance(
    port: u16,
    child: &mut std::process::Child,
    timeout: Duration,
    expected_instance_id: Option<&str>,
) -> Result<()> {
    let deadline = Instant::now() + timeout;
    let mut health_seen = false;
    let mut next_contract_probe = Instant::now();
    loop {
        // A newly spawned API must pass both liveness and the complete API
        // contract (and match the launcher-owned FULLMAG_API_INSTANCE_ID when
        // supplied).  Health alone can be served by an unrelated stale process
        // on the requested port.  Source snapshots are strict when present;
        // direct ad-hoc `cargo run` builds may legitimately report `unknown`.
        if !health_seen {
            health_seen = probe_fullmag_api_health(port).is_some_and(|health| {
                expected_instance_id.map_or(true, |expected| {
                    health.instance_id.as_deref() == Some(expected)
                })
            });
        }
        if health_seen && Instant::now() >= next_contract_probe {
            if api_bridge_is_ready_for_startup(port, expected_instance_id) {
                return Ok(());
            }
            next_contract_probe = Instant::now() + Duration::from_millis(500);
        }
        if let Some(status) = child
            .try_wait()
            .context("failed to poll fullmag-api process")?
        {
            bail!(
                "fullmag-api exited before becoming ready (status: {})",
                status
            );
        }
        if Instant::now() >= deadline {
            bail!("fullmag-api did not become ready on :{}", port);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Explicit initialization of a new scoped store; existing data are refused.
pub(crate) fn initialize_scoped_accepted_store() -> Result<()> {
    if !cfg!(windows)
        || std::env::var("FULLMAG_NATIVE_RUNTIME_ACTIVE").as_deref() != Ok("1")
        || std::env::var("FULLMAG_STORAGE_PROFILE").as_deref() != Ok("windows-native-fdm-cpu-dev")
    {
        bail!("scoped accepted-store initialization requires managed native development");
    }
    let scope = std::env::var("FULLMAG_ACCEPTED_STORE_SCOPE")
        .context("scoped accepted-store initialization requires an explicit scope")?;
    let uuid = uuid::Uuid::parse_str(&scope).context("invalid accepted-store scope")?;
    if uuid.is_nil() || uuid.to_string() != scope {
        bail!("invalid accepted-store scope");
    }
    let _launch = crate::development_api_owner::OwnerLaunch::from_environment(true, false)?
        .context("scoped accepted-store initialization requires managed source identity")?;
    let repo = repo_root();
    let root = fullmag_runtime_control::accepted_store::configured_submit_store_root(
        &repo,
        &runtime_state_root(&repo),
    )
    .context("scoped accepted-store configuration is invalid")?;
    let runs =
        fullmag_runtime_control::accepted_store::writable_product_state_path(&PathBuf::from(
            std::env::var_os("FULLMAG_RUNS_ROOT").context("managed runs root is missing")?,
        ))
        .context("managed runs root is invalid")?;
    let relative = format!("workspaces/{scope}/session-store");
    if root != runs.join(&relative) {
        bail!("scoped accepted-store root differs from managed runs");
    }
    if root.try_exists()? {
        bail!("scoped accepted-store already exists; initialization refused");
    }
    let checked = fullmag_session::repository_path::create_new_directory(&runs, &relative)
        .context("scoped accepted-store exclusive creation failed")?;
    // Initialization is explicit and only follows exclusive creation of a new
    // leaf. A partial failure is retained; no automatic retry or data cleanup.
    let store = fullmag_session::SessionStore::open(checked.clone())?;
    drop(store);
    let binding = fullmag_runtime_control::accepted_store::store_binding(&checked)
        .context("initialized accepted-store binding is invalid")?;
    println!(
        "{}",
        serde_json::json!({
            "schema":"fullmag.scoped-accepted-store-initialization.v1", "scope":scope,"binding":binding,
        })
    );
    Ok(())
}

/// Managed diagnostic only: own an empty API, exercise the production CLI
/// owner client, and wait for that child. Never opens a frontend or desktop.
/// Managed parent owns the replacement API and has already waited its old API.
/// This probe exercises the production private client, not process supervision.
pub(crate) fn verify_development_completion_owner() -> Result<()> {
    if std::env::var("FULLMAG_DEVELOPMENT_OWNER_PROBE").as_deref() != Ok("1") {
        bail!("development completion verification requires the managed owner probe");
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        schema: String,
        api_pid: u32,
        api_port: u16,
        api_instance_id: String,
        old_api_instance_id: String,
        commit_sha256: String,
        candidate_bundle_id: String,
        candidate_manifest_sha256: String,
        expected_scene_sha256: String,
        #[serde(deserialize_with = "present_session_id")]
        expected_session_id: Option<String>,
        expected_session_epoch: u64,
    }
    fn present_session_id<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> std::result::Result<Option<String>, D::Error> {
        serde::Deserialize::deserialize(d)
    }
    let mut input = Vec::new();
    std::io::stdin().take(4097).read_to_end(&mut input)?;
    if input.len() > 4096 {
        bail!("development completion probe input exceeds its limit");
    }
    let input: Input = serde_json::from_slice(&input)?;
    if input.schema != "fullmag.development-cli-completion-request.v1" {
        bail!("unknown development completion probe schema");
    }
    let (launch, helper_pid) =
        crate::development_api_owner::OwnerLaunch::from_probe_environment_for_candidate(
            &repo_root(),
            &input.candidate_bundle_id,
            &input.candidate_manifest_sha256,
        )?;
    println!(
        "{}",
        serde_json::json!({
            "schema":"fullmag.development-cli-candidate-owner-progress.v1",
            "helper_pid":helper_pid, "helper_waited":true, "helper_exit_code":0
        })
    );
    let launcher_build_matches_api = launch.expects_launcher_build();
    let owner = launch.confirm(input.api_pid, input.api_port, &input.api_instance_id)?;
    let mut acquired = owner.acquire(&uuid::Uuid::new_v4().to_string())?;
    let workspace = acquired.workspace().clone();
    let (session_id, epoch, digest) = if workspace["state"] == "no_session" {
        (
            None,
            workspace["session_epoch"].as_u64(),
            fullmag_session::canonical_json_sha256(&serde_json::Value::Null),
        )
    } else {
        (
            workspace["identity"]["session_id"]
                .as_str()
                .map(str::to_owned),
            workspace["identity"]["session_epoch"].as_u64(),
            workspace["scene_sha256"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
    };
    if session_id != input.expected_session_id
        || epoch != Some(input.expected_session_epoch)
        || digest != input.expected_scene_sha256
    {
        bail!("replacement acquisition differs from the parent's pinned restore");
    }
    let root = repo_root();
    let store_root = fullmag_runtime_control::accepted_store::configured_submit_store_root(
        &root,
        &runtime_state_root(&root),
    )
    .context("completion probe requires its configured accepted store")?;
    let raw_commit = fullmag_session::repository_path::read_bounded_regular_file(
        &store_root,
        "development/HANDOFF-COMMIT.json",
        16 * 1024,
    )?;
    if fullmag_session::hex_sha256(&raw_commit) != input.commit_sha256 {
        bail!("completion probe commit differs from its parent's accepted record");
    }
    let commit: fullmag_session::store::DevelopmentHandoffCommit =
        serde_json::from_slice(&raw_commit)?;
    if commit.api_instance_id != input.old_api_instance_id {
        bail!("completion probe identifies another old API");
    }
    let acknowledgement = acquired.complete_cold_handoff(
        &commit,
        &input.commit_sha256,
        &input.candidate_bundle_id,
        &input.candidate_manifest_sha256,
    )?;
    let mut next = owner.acquire(&uuid::Uuid::new_v4().to_string())?;
    if next.workspace() != &workspace {
        bail!("next acquisition did not preserve the completed authoring scene");
    }
    let candidate = PathBuf::from(
        std::env::var_os("FULLMAG_PROJECT_STORAGE_ROOT")
            .context("next idle probe requires managed storage")?,
    )
    .join("runtimes")
    .join(std::env::var("FULLMAG_WORKTREE_ID")?)
    .join("native-bundles")
    .join(&input.candidate_bundle_id);
    let staged = next.stage_handoff(
        &root,
        &candidate,
        &serde_json::json!({
            "api_instance_id":input.api_instance_id, "session_id":input.expected_session_id,
            "session_epoch":input.expected_session_epoch, "editor":{"probe":"next-cold-idle"},
            "workspace":{}, "project_document":{}
        }),
    )?;
    println!(
        "{}",
        serde_json::json!({
            "schema":"fullmag.development-cli-next-idle-progress.v1",
            "helper_pid":staged.helper_pid, "helper_waited":true, "helper_exit_code":0
        })
    );
    let nonce = staged.acknowledgement["acquisition_nonce"]
        .as_str()
        .context("next acquisition staging has no nonce")?;
    let wrong =
        fullmag_runtime_control::development_cold_idle::PinnedApiBuildIdentity::from_pinned_build(
            &"0".repeat(40),
            &"0".repeat(64),
        )?;
    if fullmag_runtime_control::development_cold_idle::cold_idle_for_api_with_build(
        input.api_port,
        &input.api_instance_id,
        &store_root,
        launch.token(),
        nonce,
        &wrong,
    )
    .is_ok()
    {
        bail!("next cold idle accepted a mismatched build identity");
    }
    if !launcher_build_matches_api
        && fullmag_runtime_control::development_cold_idle::cold_idle_for_api(
            input.api_port,
            &input.api_instance_id,
            &store_root,
            launch.token(),
            nonce,
        )
        .is_ok()
    {
        bail!("default cold idle accepted an API from another launcher build");
    }
    let store = fullmag_session::SessionStore::open_existing(store_root.clone())?;
    if store.read_development_idle_fence()?.is_some() {
        bail!("mismatched build reservation published an admission fence");
    }
    let idle = next.acquire_cold_idle(&staged, &store_root)?;
    if idle.verify_for_api(input.api_port, &input.api_instance_id)?
        != acknowledgement["accepted_store_binding"]
            .as_str()
            .unwrap_or_default()
    {
        bail!("next cold idle proof changed accepted-store binding");
    }
    idle.release_fence()?; // Explicit abort of this next reservation; no new commit.
    next.abort()?;
    if store.read_development_idle_fence()?.is_some() {
        bail!("explicit next idle abort retained admission fence");
    }
    println!(
        "{}",
        serde_json::json!({
            "schema":"fullmag.development-cli-completion-check.v1", "api_pid":input.api_pid,
            "api_instance_id":input.api_instance_id, "acknowledgement":acknowledgement,
            "launcher_build_matches_api":launcher_build_matches_api,
            "checks":["native-completion-owner-confirmed", "native-completion-held-restore-pinned", "native-completion-acknowledgement-validated",
                "native-next-acquisition-scene-preserved", "native-next-wrong-build-refused-before-fencing",
                "native-next-staged-cold-idle-reservation", "native-next-idle-proof-rechecked-api-binding",
                "native-next-idle-explicit-abort"]
        })
    );
    Ok(())
}

pub(crate) fn verify_development_restart_consumer() -> Result<()> {
    match std::env::var("FULLMAG_DEVELOPMENT_RESTART_PROBE_CASE").as_deref() {
        Ok("empty" | "scene") => verify_development_api_owner(),
        Ok("readiness") => development_consumer_probe::verify(),
        Ok("active-run" | "active-run-paused") => development_active_run_probe::verify(),
        Ok("browser-workspace") => development_workspace_probe::verify(),
        Ok("preparation-faults") => {
            crate::development_api_owner::verify_candidate_preparation_faults(&repo_root())
        }
        _ => bail!("native restart consumer requires an explicit managed case"),
    }
}

fn verify_owned_restart_consumer(
    root: &Path,
    guard: &mut ControlRoomGuard,
    old_pid: u32,
    old_instance: &str,
) -> Result<()> {
    use fullmag_session::development_restart_transport as transport;
    let scene_case =
        std::env::var("FULLMAG_DEVELOPMENT_RESTART_PROBE_CASE").as_deref() == Ok("scene");
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()?;
    let url = format!("http://127.0.0.1:{}", api_port());
    let before_scene = if scene_case {
        let create_url = format!("{url}/v2/sessions");
        let create_body = serde_json::to_vec(&serde_json::json!({
            "name": "Native consumer model",
            "backend": "fdm",
            "device": "cpu",
            "precision": "double"
        }))?;
        let create_headers = vec![("Content-Type".to_string(), "application/json".to_string())];
        send_verified_api_request(
            "POST",
            &create_url,
            &create_headers,
            Some(&create_body),
            Some(old_instance),
            Duration::from_secs(5),
            DEFAULT_MAX_API_RESPONSE_BYTES,
        )?
        .error_for_status()?;
        let scene_url = format!("{url}/v2/sessions/current/model/scene");
        let scene_resp = send_verified_api_request(
            "GET",
            &scene_url,
            &[],
            None,
            Some(old_instance),
            Duration::from_secs(5),
            DEFAULT_MAX_API_RESPONSE_BYTES,
        )?;
        scene_resp.error_for_status()?;
        Some(scene_resp.json::<serde_json::Value>()?)
    } else {
        None
    };
    let mut acquisition = guard
        .development_supervisor_mut()?
        .owner()
        .acquire(&uuid::Uuid::new_v4().to_string())?;
    let identity = acquisition.workspace()["identity"].clone();
    let session_id = identity["session_id"].as_str().map(str::to_owned);
    let session_epoch = if scene_case {
        identity["session_epoch"]
            .as_u64()
            .context("probe scene has no epoch")?
    } else {
        0
    };
    acquisition.confirm_held()?;
    acquisition.abort()?;
    let (storage, worktree, _, _) = guard
        .development_restart_scope()
        .context("consumer fixture lost owner scope")?;
    let request_id = uuid::Uuid::new_v4().to_string();
    let token = uuid::Uuid::new_v4().simple().to_string();
    let editor = serde_json::json!({"source":"unsaved native consumer draft", "cursor":17});
    let workspace = serde_json::json!({"inspector":false, "selection":["draft-object"]});
    let project_document = serde_json::json!({"unsaved":true, "name":"Distinct project draft"});
    let submitted = serde_json::json!({"schema":transport::RESTART_REQUEST_SCHEMA,
        "request_id":request_id, "session_id":session_id, "session_epoch":session_epoch,
        "editor":editor, "workspace":workspace, "project_document":project_document});
    let accepted = client
        .post(format!("{url}/v2/platform/development-restart-requests"))
        .header("x-fullmag-api-instance", old_instance)
        .header("Origin", "http://localhost:3197")
        .bearer_auth(&token)
        .json(&submitted)
        .send()?;
    if accepted.status().as_u16() != 202 {
        bail!(
            "native consumer request was not accepted: {}",
            accepted.status()
        );
    }
    let mut scratch = Some(crate::scratch_runtime::spawn(
        api_port(),
        std::env::current_exe()?,
        None,
        old_instance.to_owned(),
    ));
    let mut attach = None;
    let mut pump = crate::development_restart::NativeRestartPump::default();
    pump.step_observed(
        root,
        guard,
        &mut attach,
        &mut scratch,
        emit_development_restart_probe_progress,
    )?;
    let token_sha = fullmag_session::hex_sha256(token.as_bytes());
    let result_deadline = Instant::now() + Duration::from_secs(145);
    let result = loop {
        if let Some(result) = transport::read_result(&storage, &worktree, &request_id, &token_sha)?
        {
            break result;
        }
        if Instant::now() >= result_deadline {
            bail!("native consumer did not publish its terminal result before the diagnostic deadline");
        }
        std::thread::sleep(Duration::from_millis(100));
        pump.step_observed(
            root,
            guard,
            &mut attach,
            &mut scratch,
            emit_development_restart_probe_progress,
        )?;
    };
    if result.state != transport::RestartResultState::Ready
        || result.editor.as_ref() != Some(&editor)
        || result.workspace.as_ref() != Some(&workspace)
        || result.project_document.as_ref() != Some(&project_document)
    {
        bail!(
            "native consumer did not restore the exact UI payload: {:?}",
            result.state
        );
    }
    let new_instance = result
        .new_api_instance_id
        .as_deref()
        .context("consumer result has no replacement pin")?;
    if new_instance == old_instance {
        bail!("native consumer reused its old API identity");
    }
    if scene_case
        && (result.session_id.is_none()
            || result.session_id == session_id
            || result.session_epoch != Some(1))
    {
        bail!("native consumer did not create a fresh authoring session");
    }
    if !scene_case && (result.session_id.is_some() || result.session_epoch != Some(0)) {
        bail!("native consumer did not preserve the empty workspace");
    }
    let evidence = pump
        .last_execution
        .clone()
        .context("native consumer lost execution evidence")?;
    pump.step_observed(
        root,
        guard,
        &mut attach,
        &mut scratch,
        emit_development_restart_probe_progress,
    )?;
    if transport::read_result(&storage, &worktree, &request_id, &token_sha)?.as_ref()
        != Some(&result)
        || pump.last_execution.as_ref() != Some(&evidence)
    {
        bail!("native consumer repeated an immutable request");
    }
    if client
        .get(format!("{url}/v2/platform/development-backend"))
        .header("x-fullmag-api-instance", old_instance)
        .send()?
        .status()
        .as_u16()
        != 409
    {
        bail!("replacement API accepted its stale predecessor pin");
    }
    let public_result: serde_json::Value = client
        .get(format!(
            "{url}/v2/platform/development-restart-requests/{request_id}"
        ))
        .bearer_auth(&token)
        .send()?
        .error_for_status()?
        .json()?;
    if public_result["state"] != "ready" || public_result["editor"] != editor {
        bail!("replacement HTTP did not expose the exact terminal payload");
    }
    if let Some(before) = before_scene {
        let restored: serde_json::Value = client
            .get(format!("{url}/v2/sessions/current/model/scene"))
            .header("x-fullmag-api-instance", new_instance)
            .send()?
            .error_for_status()?
            .json()?;
        if restored != before {
            bail!("native consumer changed the canonical authoring scene");
        }
        client
            .put(format!("{url}/v2/sessions/current/model/scene"))
            .header("x-fullmag-api-instance", new_instance)
            .json(&restored)
            .send()?
            .error_for_status()?;
    } else {
        client.post(format!("{url}/v2/sessions"))
            .header("x-fullmag-api-instance", new_instance)
            .json(&serde_json::json!({"name":"New after empty restart", "backend":"fdm", "device":"cpu", "precision":"double"}))
            .send()?.error_for_status()?;
    }
    // Explicit cleanup of this fixture only; no compute was submitted.
    drop(attach.take());
    if let Some(observer) = scratch.as_mut() {
        let pause = observer.pause_if_idle(Duration::from_secs(2))?;
        observer.shutdown_paused(pause)?;
    }
    drop(scratch.take());
    let supervisor = guard.development_supervisor_mut()?;
    supervisor.shutdown()?;
    let terminal = supervisor
        .terminal_status()
        .context("replacement fixture was not waited")?;
    println!(
        "{}",
        serde_json::json!({
            "schema":"fullmag.development-cli-restart-consumer-check.v1", "status":"passed",
            "api_pid":evidence["api_pid"], "old_api_pid":old_pid,
            "replacement_exit_code":terminal.code(), "helper_processes":evidence["helper_processes"],
            "session_id":result.session_id,"session_epoch":result.session_epoch,
            "checks":{"durable_request_consumed":true, "exact_ui_payload_restored":true,
                "fresh_api_identity":true,"duplicate_request_not_reexecuted":true,
                "old_api_pin_rejected":true,"restored_authoring_editable":true,"replacement_waited":true},
        })
    );
    Ok(())
}

pub(crate) fn verify_development_api_owner() -> Result<()> {
    if std::env::var("FULLMAG_DEVELOPMENT_OWNER_PROBE").as_deref() != Ok("1") {
        bail!("development API owner verification requires an explicit managed fixture");
    }
    let lose_commit_ack = match std::env::var_os("FULLMAG_DEVELOPMENT_OWNER_PROBE_LOST_ACK") {
        None => false,
        Some(value) if value == "1" => true,
        Some(_) => bail!("invalid lost-ack owner probe configuration"),
    };
    let launch_replacement = match std::env::var_os("FULLMAG_DEVELOPMENT_OWNER_PROBE_REPLACEMENT") {
        None => false,
        Some(value) if value == "1" => true,
        Some(_) => bail!("invalid native replacement probe configuration"),
    };
    let consumer_probe = std::env::var_os("FULLMAG_DEVELOPMENT_RESTART_PROBE_CASE").is_some();
    init_api_port()?;
    let launch = crate::development_api_owner::OwnerLaunch::from_environment(true, false)?
        .context("development API owner verification requires managed dev configuration")?;
    if crate::development_api_owner::OwnerLaunch::from_environment(false, false)?.is_some()
        || crate::development_api_owner::OwnerLaunch::from_environment(true, true)?.is_some()
    {
        bail!("development owner must be disabled for static and scripted workspaces");
    }
    let root = repo_root();
    let state_root = runtime_state_root(&root);
    let base_store = PathBuf::from(
        std::env::var_os("FULLMAG_RUNS_ROOT").context("owner fixture runs root is missing")?,
    )
    .join("session-store");
    use fullmag_runtime_control::accepted_store::scoped_submit_store_root;
    let expected_base =
        fullmag_runtime_control::accepted_store::writable_product_state_path(&base_store)
            .context("owner fixture base store is invalid")?;
    if scoped_submit_store_root(&base_store, None).as_ref() != Some(&expected_base) {
        bail!("unscoped accepted-store location changed");
    }
    for invalid in [
        "../outside",
        "00000000-0000-0000-0000-000000000000",
        "AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA",
        "",
    ] {
        if scoped_submit_store_root(&base_store, Some(invalid.into())).is_some() {
            bail!("invalid accepted-store scope resolved to a writable root");
        }
    }
    let log_path = fullmag_session::repository_path::checked_path(
        &state_root,
        &format!("owner-probe-{}.log", uuid::Uuid::new_v4().simple()),
    )?;
    let log = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(log_path)?;
    let error_log = log.try_clone()?;
    let expected_instance_id = uuid::Uuid::new_v4().to_string();
    let mut child = BootstrapProcessGuard::new(ChildProcess(spawn_fullmag_api(
        &root,
        &std::env::current_exe()?,
        log,
        error_log,
        true,
        false,
        false,
        Some(launch.token()),
        consumer_probe.then_some("http://localhost:3197"),
        Some(&expected_instance_id),
    )?));
    let pid = child.process_mut().0.id();
    emit_owner_probe_process_started(pid, api_port())?;
    wait_for_api_ready_with_expected_instance(
        api_port(),
        &mut child.process_mut().0,
        Duration::from_secs(30),
        Some(&expected_instance_id),
    )?;
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()?;
    let url = format!("http://127.0.0.1:{}", api_port());
    let dev_url = format!("{url}/v2/platform/development-backend");
    let response = send_verified_api_request(
        "GET",
        &dev_url,
        &[],
        None,
        Some(&expected_instance_id),
        Duration::from_secs(5),
        DEFAULT_MAX_API_RESPONSE_BYTES,
    )?;
    response.error_for_status()?;
    let instance = response
        .header("x-fullmag-api-instance")
        .context("owned API v2 resource lacks an instance pin")?
        .to_owned();
    if launch
        .confirm(pid.wrapping_add(1), api_port(), &instance)
        .is_ok()
    {
        bail!("development owner accepted a different child PID");
    }
    let foreign = crate::development_api_owner::OwnerLaunch::from_environment(true, false)?
        .context("managed fixture lost its owner configuration")?;
    if foreign.confirm(pid, api_port(), &instance).is_ok() {
        bail!("development owner accepted a different token");
    }
    let owner = launch.confirm(pid, api_port(), &instance)?;
    if consumer_probe {
        let mut guard = ControlRoomGuard::active(api_port(), Some(child.release().0), None);
        guard.adopt_development_owner(owner)?;
        guard.enable_development_restart_transport(3197)?;
        return verify_owned_restart_consumer(&root, &mut guard, pid, &instance);
    }
    if owner.acquire("invalid").is_ok() {
        bail!("development owner accepted an invalid acquisition nonce");
    }
    let mut acquisition = owner.acquire(&uuid::Uuid::new_v4().to_string())?;
    if acquisition.workspace() != &serde_json::json!({"state":"no_session", "session_epoch":0}) {
        bail!("development owner fixture is not an empty API");
    }
    acquisition.confirm_held()?;
    acquisition.confirm_held()?;
    let candidate = std::path::PathBuf::from(
        std::env::var_os("FULLMAG_DEVELOPMENT_OWNER_PROBE_CANDIDATE")
            .context("owned CLI probe requires a verified candidate bundle")?,
    );
    let empty_staged = acquisition.stage_handoff(
        &root,
        &candidate,
        &serde_json::json!({
            "api_instance_id":instance, "session_id":null, "session_epoch":0,
            "editor":{"probe":"empty"}, "workspace":{}, "project_document":{}
        }),
    )?;
    if empty_staged.acknowledgement["workspace_state"] != "no_session" {
        bail!("empty CLI capsule staging returned a session");
    }
    let empty_checked = acquisition.revalidate_staged_handoff(&root, &empty_staged)?;
    if empty_checked.acknowledgement != empty_staged.acknowledgement {
        bail!("empty capsule commit preparation changed its acknowledgement");
    }
    let accepted_store =
        fullmag_runtime_control::accepted_store::configured_submit_store_root(&root, &state_root)
            .context("owned CLI probe requires its isolated accepted store")?;
    let empty_idle = acquisition.acquire_cold_idle(&empty_checked, &accepted_store)?;
    empty_idle.verify_current()?;
    empty_idle.release_fence()?; // Explicit fixture abort while API admission remains frozen.
    acquisition.confirm_held()?;
    let create = serde_json::json!({"name":"CLI owner fixture", "backend":"fdm",
                                  "device":"cpu", "precision":"double"});
    let frozen = client
        .post(format!("{url}/v2/sessions"))
        .json(&create)
        .send()?;
    if frozen.status().as_u16() != 409 {
        bail!("development owner acquisition did not freeze mutation admission");
    }
    acquisition.abort()?;
    if client
        .post(format!("{url}/v2/sessions"))
        .json(&create)
        .send()?
        .status()
        .as_u16()
        != 201
    {
        bail!("development owner abort did not reopen mutation admission");
    }
    let mut scene: serde_json::Value = client
        .get(format!("{url}/v2/sessions/current/model/scene"))
        .send()?
        .error_for_status()?
        .json()?;
    // Exercise canonical asset rebasing through the real old/new API handoff.
    let asset_path = state_root.join("owner-fixture-initial.ovf");
    std::fs::write(&asset_path, b"# OOMMF OVF 2.0\n# Segment count: 1\n# Begin: Segment\n# Begin: Header\n# meshtype: rectangular\n# meshunit: m\n# valuedim: 3\n# valuelabels: m_x m_y m_z\n# valueunits: 1 1 1\n# xmin: 0\n# ymin: 0\n# zmin: 0\n# xmax: 1e-9\n# ymax: 1e-9\n# zmax: 1e-9\n# xbase: 5e-10\n# ybase: 5e-10\n# zbase: 5e-10\n# xstepsize: 1e-9\n# ystepsize: 1e-9\n# zstepsize: 1e-9\n# xnodes: 1\n# ynodes: 1\n# znodes: 1\n# End: Header\n# Begin: Data Text\n1 0 0\n# End: Data Text\n# End: Segment\n")?;
    scene["magnetization_assets"] = serde_json::json!([{
        "id": "owner-fixture-initial", "name": "Owner fixture initial M", "kind": "sampled",
        "source_path": asset_path, "source_format": "ovf"
    }]);
    client
        .put(format!("{url}/v2/sessions/current/model/scene"))
        .json(&scene)
        .send()?
        .error_for_status()?;
    let scene: serde_json::Value = client
        .get(format!("{url}/v2/sessions/current/model/scene"))
        .send()?
        .error_for_status()?
        .json()?;
    let mut acquisition = owner.acquire(&uuid::Uuid::new_v4().to_string())?;
    if acquisition.workspace().get("scene_document") != Some(&scene) {
        bail!("development owner did not preserve the canonical authoring scene");
    }
    let identity = acquisition.workspace()["identity"].clone();
    let scene_staged = acquisition.stage_handoff(
        &root,
        &candidate,
        &serde_json::json!({
            "api_instance_id":instance, "session_id":identity["session_id"],
            "session_epoch":identity["session_epoch"], "editor":{"probe":"scene"},
            "workspace":{}, "project_document":{}
        }),
    )?;
    if scene_staged.acknowledgement["workspace_state"] != "session" {
        bail!("canonical scene CLI capsule staging lost its session");
    }
    let scene_checked = acquisition.revalidate_staged_handoff(&root, &scene_staged)?;
    if scene_checked.acknowledgement != scene_staged.acknowledgement {
        bail!("scene capsule commit preparation changed its acknowledgement");
    }
    let scene_idle = acquisition.acquire_cold_idle(&scene_checked, &accepted_store)?;
    scene_idle.verify_current()?;
    scene_idle.release_fence()?; // Explicit fixture abort, never failure-path cleanup.
    acquisition.confirm_held()?;
    let service_config_path = std::env::var_os("FULLMAG_DEVELOPMENT_OWNER_PROBE_SERVICE_CONFIG")
        .context("owned CLI probe requires its isolated service configuration")?;
    let service_config = fullmag_session::runtime_service::RuntimeServiceConfig::read(
        &std::path::PathBuf::from(service_config_path),
    )?;
    let service_owner = fullmag_runtime_control::runtime_service_client::probe(
        &service_config.store_root,
        &service_config.target_id,
        5,
    )?;
    let unbound_error = acquisition
        .drain_global_idle(&scene_staged, &service_owner, &service_config, 5)
        .err()
        .context("global idle drain accepted a store not bound to this API")?;
    if !unbound_error
        .to_string()
        .contains("API accepted-store binding mismatch")
    {
        bail!("global idle refusal did not reach the API store binding check: {unbound_error}");
    }
    if acquisition.confirm_held().is_ok() {
        bail!("failed global idle handoff retained a usable acquisition");
    }
    drop(acquisition);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let response = client
            .put(format!("{url}/v2/sessions/current/model/scene"))
            .json(&scene)
            .send()?;
        if response.status().is_success() {
            break;
        }
        if response.status().as_u16() != 409 || Instant::now() >= deadline {
            bail!("development owner disconnect did not reopen mutation admission");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Confirmations must not extend the API's absolute acquisition lifetime.
    // Observe the real deadline in this owned production fixture, without
    // altering a running user's workspace or overriding server timeouts.
    let mut expiring = owner.acquire(&uuid::Uuid::new_v4().to_string())?;
    let expiry_started = Instant::now();
    while expiry_started.elapsed() < Duration::from_secs(31) {
        if expiring.confirm_held().is_err() {
            if expiry_started.elapsed() < Duration::from_secs(28) {
                bail!("development owner acquisition expired before its hold deadline");
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if expiring.confirm_held().is_ok() {
        bail!("development owner confirmation renewed an expired acquisition");
    }
    // The earlier successful PUT advanced the canonical scene revision.
    // Read it back so an optimistic-revision conflict cannot masquerade as
    // admission remaining frozen after expiry.
    let current_scene: serde_json::Value = client
        .get(format!("{url}/v2/sessions/current/model/scene"))
        .send()?
        .error_for_status()?
        .json()?;
    let reopened = client
        .put(format!("{url}/v2/sessions/current/model/scene"))
        .json(&current_scene)
        .send()?;
    if !reopened.status().is_success() {
        bail!(
            "expired development owner acquisition did not reopen admission: {}",
            reopened.status()
        );
    }
    let mut foreign_staging = owner.acquire(&uuid::Uuid::new_v4().to_string())?;
    let foreign_error = foreign_staging
        .drain_global_idle(&scene_staged, &service_owner, &service_config, 5)
        .err()
        .context("global idle handoff accepted staging from another acquisition")?;
    if !foreign_error
        .to_string()
        .contains("staged handoff does not belong to this API acquisition")
        || foreign_staging.confirm_held().is_ok()
    {
        bail!("global idle handoff accepted staging from another acquisition");
    }
    let mut foreign_commit = owner.acquire(&uuid::Uuid::new_v4().to_string())?;
    let commit_error = foreign_commit
        .revalidate_staged_handoff(&root, &scene_staged)
        .err()
        .context("commit preparation accepted staging from another acquisition")?;
    if !commit_error
        .to_string()
        .contains("staged handoff does not belong to this API acquisition")
        || foreign_commit.confirm_held().is_ok()
    {
        bail!("commit preparation retained a foreign acquisition");
    }
    let mut rejection_helpers = Vec::new();
    for case in [
        "missing_fence",
        "snapshot",
        "target",
        "candidate",
        "candidate_manifest",
        "handoff",
    ] {
        let mut probe_acquisition = owner.acquire(&uuid::Uuid::new_v4().to_string())?;
        let probe_identity = probe_acquisition.workspace()["identity"].clone();
        let probe_staged = probe_acquisition.stage_handoff(
            &root,
            &candidate,
            &serde_json::json!({
                "api_instance_id":instance,"session_id":probe_identity["session_id"],
                "session_epoch":probe_identity["session_epoch"],"editor":{"probe":"scene"},
                "workspace":{},"project_document":{},
            }),
        )?;
        rejection_helpers
            .push(serde_json::json!({"pid":probe_staged.helper_pid,"waited":true,"exit_code":0}));
        let idle = if case == "missing_fence" {
            None
        } else {
            Some(probe_acquisition.acquire_cold_idle(&probe_staged, &accepted_store)?)
        };
        probe_acquisition.probe_rejected_cold_commit(&probe_staged, case)?;
        let store = fullmag_session::SessionStore::open_existing(accepted_store.clone())?;
        if store.read_development_handoff_commit()?.is_some() {
            bail!("rejected API commit published acceptance");
        }
        if let Some(idle) = idle {
            idle.release_fence()?;
        } // Explicit fixture abort after confirmed rejection.
        if client
            .get(format!("{url}/v2/sessions/current/model/scene"))
            .send()?
            .status()
            .as_u16()
            != 200
        {
            bail!("rejected cold commit did not reopen authoring admission");
        }
    }
    let mut guarded_api = ControlRoomGuard::active(api_port(), Some(child.release().0), None);
    guarded_api.adopt_development_owner(owner)?;
    let mut native_replacement = serde_json::Value::Null;
    let (
        accepted,
        committed_handoff,
        commit_acknowledgement,
        readback_helper_pid,
        final_stage_helper_pid,
        terminal,
    ) = if launch_replacement {
        let request = fullmag_session::development_restart_transport::RestartRequest {
            schema: fullmag_session::development_restart_transport::RESTART_REQUEST_SCHEMA
                .to_owned(),
            request_id: uuid::Uuid::new_v4().to_string(),
            status_token_sha256: "d".repeat(64),
            old_api_instance_id: instance.clone(),
            generation_id: scene_staged.acknowledgement["binding"]["generation_id"]
                .as_str()
                .context("scene staging has no generation pin")?
                .to_owned(),
            session_id: scene_staged.acknowledgement["binding"]["session_id"]
                .as_str()
                .map(str::to_owned),
            session_epoch: scene_staged.acknowledgement["binding"]["session_epoch"]
                .as_u64()
                .context("scene staging has no session epoch")?,
            editor: serde_json::json!({"probe":"scene"}),
            workspace: serde_json::json!({}),
            project_document: serde_json::json!({}),
        };
        let input = DevelopmentRestartInput {
            request: &request,
            candidate_bundle_root: &candidate,
        };
        let restarted = if lose_commit_ack {
            guarded_api.restart_development_api_lost_ack_probe(
                &root,
                input,
                Duration::from_secs(20),
                emit_development_restart_probe_progress,
            )?
        } else {
            guarded_api.restart_development_api(
                &root,
                input,
                Duration::from_secs(20),
                emit_development_restart_probe_progress,
            )?
        };
        let readback_helper_pid = restarted
            .readback_helper_pid
            .context("managed commit probe must observe the waited readback helper")?;
        let exposed_scene: serde_json::Value = client
            .get(format!("{url}/v2/sessions/current/model/scene"))
            .header("x-fullmag-api-instance", &restarted.new_api_instance_id)
            .send()?
            .error_for_status()?
            .json()?;
        if fullmag_session::canonical_json_sha256(&exposed_scene) != restarted.scene_document_sha256
        {
            bail!("native replacement HTTP exposed a different authoring scene");
        }
        if client
            .put(format!("{url}/v2/sessions/current/model/scene"))
            .header("x-fullmag-api-instance", &restarted.new_api_instance_id)
            .json(&exposed_scene)
            .send()?
            .status()
            .as_u16()
            != 200
        {
            bail!("native replacement completion did not reopen authoring mutation");
        }
        let replacement_supervisor = guarded_api.development_supervisor_mut()?;
        replacement_supervisor.shutdown()?; // Only this fixture, no compute was submitted.
        let replacement_terminal = replacement_supervisor
            .terminal_status()
            .context("native replacement fixture shutdown has no waited terminal outcome")?;
        native_replacement = serde_json::json!({
            "schema":"fullmag.development-cli-native-replacement-check.v1",
            "restored_scene_document":exposed_scene,
            "receipt":restarted.replacement, "waited":true,"exit_code":replacement_terminal.code(),
            "termination_reason":"owned verifier replacement cleanup; no compute submitted",
            "checks":["native-supervisor-prepares-accepted-capsule", "native-supervisor-spawns-sealed-candidate",
                "native-supervisor-confirms-fresh-owner", "native-supervisor-restores-exact-authoring",
                "native-supervisor-completes-admission", "native-supervisor-http-mutation-reopened",
                "native-supervisor-waits-replacement-fixture"]
        });
        (
            restarted.accepted,
            restarted.staged_acknowledgement,
            restarted.commit_acknowledgement,
            readback_helper_pid,
            restarted.stage_helper_pid,
            restarted.old_api_terminal,
        )
    } else {
        let mut final_acquisition = guarded_api
            .development_supervisor_mut()?
            .owner()
            .acquire(&uuid::Uuid::new_v4().to_string())?;
        let final_identity = final_acquisition.workspace()["identity"].clone();
        let final_staged = final_acquisition.stage_handoff(
            &root,
            &candidate,
            &serde_json::json!({
                "api_instance_id":instance,"session_id":final_identity["session_id"],
                "session_epoch":final_identity["session_epoch"],"editor":{"probe":"scene"},
                "workspace":{},"project_document":{},
            }),
        )?;
        let final_idle = final_acquisition.acquire_cold_idle(&final_staged, &accepted_store)?;
        let outcome = {
            let supervisor = guarded_api.development_supervisor_mut()?;
            if lose_commit_ack {
                supervisor.commit_and_wait_lost_ack_probe(
                    &root,
                    &mut final_acquisition,
                    &final_staged,
                    &final_idle,
                    &accepted_store,
                    Duration::from_secs(20),
                )?
            } else {
                supervisor.commit_and_wait(
                    &root,
                    &mut final_acquisition,
                    &final_staged,
                    &final_idle,
                    &accepted_store,
                    Duration::from_secs(20),
                )?
            }
        };
        println!(
            "{}",
            serde_json::json!({
                "schema":"fullmag.development-cli-owned-api-exit.v1", "api_pid":pid,
                "waited":true,"exit_code":outcome.terminal.code(),"durable_commit_reconciled":true,
            })
        );
        let helper_pid = outcome
            .readback_helper_pid
            .context("managed commit probe must observe the waited readback helper")?;
        drop(final_idle); // Kernel reservations release; durable fence remains closed.
        (
            outcome.accepted,
            final_staged.acknowledgement,
            outcome.acknowledgement,
            helper_pid,
            final_staged.helper_pid,
            outcome.terminal,
        )
    };
    println!(
        "{}",
        serde_json::json!({
            "schema":"fullmag.development-cli-owner-check.v1", "api_pid":pid,
            "native_replacement":native_replacement,
            "api_instance_id":instance, "api_waited":true,
            "accepted_store_binding":fullmag_runtime_control::accepted_store::store_binding(&accepted_store),
            "commit_acknowledgement_observed":commit_acknowledgement.is_some(),
            "commit_reconciliation":"durable_record_confirmed_after_owned_api_exit",
            "durable_commit_reconciled":true,
            "graceful_commit":commit_acknowledgement,
            "durable_commit":{
                "schema":accepted.schema,
                "api_instance_id":accepted.api_instance_id,
                "acquisition_nonce":accepted.acquisition_nonce,
                "handoff_id":accepted.handoff_id,
                "snapshot_sha256":accepted.snapshot_sha256,
                "target_build_id":accepted.target_build_id,
                "accepted_store_binding":accepted.accepted_store_binding,
            },
            "committed_handoff":committed_handoff,
            "graceful_exit":true,"durable_fence_retained":!launch_replacement,
            "capsule_receipt_state":"staged",
            "commit_rejection_helpers":rejection_helpers,
            "handoffs":[empty_staged.acknowledgement,scene_staged.acknowledgement],
            "stage_helpers":[
                {"pid":empty_staged.helper_pid,"waited":true,"exit_code":0},
                {"pid":scene_staged.helper_pid,"waited":true,"exit_code":0},
                {"pid":empty_checked.helper_pid,"waited":true,"exit_code":0},
                {"pid":scene_checked.helper_pid,"waited":true,"exit_code":0},
                {"pid":final_stage_helper_pid,"waited":true,"exit_code":0},
                {"pid":readback_helper_pid,"waited":true,"exit_code":0}
            ],
            "api_exit_code":terminal.code(), "checks":["production-supervisor-owned-api-custody",
            "production-supervisor-commit-exit-reconciled", "owned-api-discovery",
            "static-script-owner-disabled", "unscoped-store-location-preserved",
            "invalid-scoped-store-no-fallback", "foreign-child-refused", "foreign-token-refused",
            "invalid-acquisition-nonce-refused", "empty-authoring-acquired", "http-admission-frozen",
            "abort-reopened-admission", "canonical-scene-acquired", "disconnect-reopened-admission",
            "held-confirmation-preserves-freeze", "confirmation-does-not-renew-expiry",
            "expired-confirmation-refused", "expired-acquisition-reopens-admission",
            "empty-capsule-production-stdin-consumer", "scene-capsule-production-stdin-consumer",
            "empty-capsule-precommit-readback", "scene-capsule-precommit-readback",
            "empty-staged-bound-api-cold-idle", "scene-staged-bound-api-cold-idle",
            "global-idle-unbound-api-store-refused", "failed-global-idle-invalidates-acquisition",
            "global-idle-foreign-staging-refused", "precommit-foreign-staging-invalidates-acquisition",
            "cold-commit-private-api-consumer", "cold-commit-owned-api-graceful-exit",
            "cold-commit-exit-matches-durable-acceptance", "cold-commit-drop-retains-fence",
            "cold-commit-missing-fence-refused", "cold-commit-wrong-snapshot-refused",
            "cold-commit-wrong-target-refused", "cold-commit-foreign-candidate-refused",
            "cold-commit-changed-candidate-manifest-refused",
            "cold-commit-foreign-capsule-refused"]
        })
    );
    Ok(())
}

/// Managed verifier only: accept an opaque handoff reference in its own store.
/// This proves the durable latch, not capsule validation or process shutdown.
pub(crate) fn verify_development_handoff_commit(
    store_root: &Path,
    corrupt_root: &Path,
) -> Result<()> {
    if std::env::var("FULLMAG_DEVELOPMENT_HANDOFF_COMMIT_PROBE").as_deref() != Ok("1") {
        bail!("development handoff commit verification requires an explicit managed fixture");
    }
    let store = fullmag_session::SessionStore::open_existing(store_root.to_path_buf())?;
    let owner = uuid::Uuid::new_v4().simple().to_string();
    let nonce = uuid::Uuid::new_v4().to_string();
    let fence = store.acquire_development_idle_fence(&owner, &nonce)?;
    let api = uuid::Uuid::new_v4().to_string();
    let handoff = uuid::Uuid::new_v4().to_string();
    let snapshot = "a".repeat(64);
    let target = "b".repeat(64);
    let binding = fullmag_runtime_control::accepted_store::store_binding(store_root)
        .context("handoff commit fixture binding is invalid")?;
    let wrong_binding = "0".repeat(64);
    for (selected_api, selected_handoff, selected_snapshot, selected_target, selected_binding) in [
        (
            "invalid",
            handoff.as_str(),
            snapshot.as_str(),
            target.as_str(),
            binding.as_str(),
        ),
        (
            api.as_str(),
            "00000000-0000-0000-0000-000000000000",
            snapshot.as_str(),
            target.as_str(),
            binding.as_str(),
        ),
        (
            api.as_str(),
            handoff.as_str(),
            "bad",
            target.as_str(),
            binding.as_str(),
        ),
        (
            api.as_str(),
            handoff.as_str(),
            snapshot.as_str(),
            "bad",
            binding.as_str(),
        ),
        (
            api.as_str(),
            handoff.as_str(),
            snapshot.as_str(),
            target.as_str(),
            "bad",
        ),
        (
            api.as_str(),
            handoff.as_str(),
            snapshot.as_str(),
            target.as_str(),
            wrong_binding.as_str(),
        ),
    ] {
        if store
            .accept_development_handoff(
                &fence,
                selected_api,
                selected_handoff,
                selected_snapshot,
                selected_target,
                selected_binding,
            )
            .is_ok()
            || store.read_development_handoff_commit()?.is_some()
        {
            bail!("invalid handoff commit identity was published");
        }
    }
    let mut foreign_fence = fence.clone();
    foreign_fence.nonce = uuid::Uuid::new_v4().to_string();
    if store
        .accept_development_handoff(&foreign_fence, &api, &handoff, &snapshot, &target, &binding)
        .is_ok()
    {
        bail!("handoff commit accepted another admission fence");
    }
    let record =
        store.accept_development_handoff(&fence, &api, &handoff, &snapshot, &target, &binding)?;
    if store.read_development_handoff_commit()?.as_ref() != Some(&record)
        || store
            .accept_development_handoff(&fence, &api, &handoff, &snapshot, &target, &binding)
            .is_ok()
        || store.release_development_idle_fence(&fence).is_ok()
        || store.read_development_idle_fence()?.as_ref() != Some(&fence)
    {
        bail!("accepted handoff did not retain its one-shot durable fence");
    }
    drop(store);
    let reopened = fullmag_session::SessionStore::open_existing(store_root.to_path_buf())?;
    if reopened.read_development_handoff_commit()?.as_ref() != Some(&record)
        || reopened.release_development_idle_fence(&fence).is_ok()
    {
        bail!("handoff acceptance did not survive store reopen");
    }
    if std::fs::canonicalize(store_root)? == std::fs::canonicalize(corrupt_root)? {
        bail!("corrupt commit fixture must use its own distinct store");
    }
    let corrupt = fullmag_session::SessionStore::open_existing(corrupt_root.to_path_buf())?;
    let corrupt_fence =
        corrupt.acquire_development_idle_fence(&owner, &uuid::Uuid::new_v4().to_string())?;
    let corrupt_path = fullmag_session::repository_path::checked_path(
        corrupt_root,
        "development/HANDOFF-COMMIT.json",
    )?;
    let mut corrupt_file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(corrupt_path)?;
    use std::io::Write;
    corrupt_file.write_all(b"{incomplete fixture publication")?;
    corrupt_file.sync_all()?;
    drop(corrupt_file);
    let corrupt_binding = fullmag_runtime_control::accepted_store::store_binding(corrupt_root)
        .context("corrupt fixture binding is invalid")?;
    if corrupt.read_development_handoff_commit().is_ok()
        || corrupt
            .release_development_idle_fence(&corrupt_fence)
            .is_ok()
        || corrupt
            .accept_development_handoff(
                &corrupt_fence,
                &api,
                &handoff,
                &snapshot,
                &target,
                &corrupt_binding,
            )
            .is_ok()
        || corrupt.read_development_idle_fence()?.as_ref() != Some(&corrupt_fence)
    {
        bail!("corrupt commit publication did not retain its durable fence");
    }
    let completion_checks = verify_development_completion_storage(&reopened, &record)?;
    println!(
        "{}",
        serde_json::json!({
            "schema":"fullmag.development-handoff-commit-check.v1", "accepted":true,
            "invalid_identities_refused":true,"foreign_fence_refused":true,
            "repeat_refused":true,"abort_release_refused":true,"reopen_preserved":true,
            "corrupt_publication_refused":true,"corrupt_abort_release_refused":true,
            "record_sha256":fullmag_session::canonical_json_sha256(&serde_json::to_value(&record)?),
            "completion_storage_checks":completion_checks,
        })
    );
    Ok(())
}

/// Exercise the production journal only in the explicitly managed disposable
/// commit fixture. These synthetic pins do not prove live replacement readiness.
fn verify_development_completion_storage(
    store: &fullmag_session::SessionStore,
    commit: &fullmag_session::store::DevelopmentHandoffCommit,
) -> Result<Vec<&'static str>> {
    use fullmag_session::store::DevelopmentReplacementIdentity;
    let replacement = DevelopmentReplacementIdentity {
        api_instance_id: uuid::Uuid::new_v4().to_string(),
        session_id: Some("completion-fixture-session".into()),
        session_epoch: 1,
        scene_document_sha256: "c".repeat(64),
        target_build_id: commit.target_build_id.clone(),
        accepted_store_binding: commit.accepted_store_binding.clone(),
    };
    for change in 0..5 {
        let mut invalid = replacement.clone();
        match change {
            0 => invalid.api_instance_id = commit.api_instance_id.clone(),
            1 => invalid.session_epoch = 0,
            2 => invalid.scene_document_sha256 = "invalid".into(),
            3 => invalid.target_build_id = "d".repeat(64),
            _ => invalid.accepted_store_binding = "e".repeat(64),
        }
        if store
            .prepare_development_handoff_completion(commit, &invalid)
            .is_ok()
            || store.read_development_handoff_completion()?.is_some()
        {
            bail!("invalid development completion identity was published");
        }
    }
    let launch =
        fullmag_session::runtime_service::RuntimeServiceLaunchGuard::try_acquire(store.root())?
            .context("completion fixture launch guard is already held")?;
    if store
        .prepare_development_handoff_completion(commit, &replacement)
        .is_ok()
        || store.read_development_handoff_completion()?.is_some()
    {
        bail!("completion ignored an active launch reservation");
    }
    drop(launch);
    let startup =
        fullmag_session::runtime_service_startup::RuntimeServiceStartupGuard::try_acquire(
            store.root(),
        )?
        .context("completion fixture startup guard is already held")?;
    if store
        .prepare_development_handoff_completion(commit, &replacement)
        .is_ok()
        || store.read_development_handoff_completion()?.is_some()
    {
        bail!("completion ignored an active direct startup reservation");
    }
    drop(startup);
    let authorization = store.prepare_development_handoff_completion(commit, &replacement)?;
    if store.prepare_development_handoff_completion(commit, &replacement)? != authorization
        || store.assert_development_admission_open().is_ok()
        || store.release_development_idle_fence(&commit.fence).is_ok()
        || store
            .acquire_development_idle_fence("other-owner", "other-nonce")
            .is_ok()
    {
        bail!("pending completion did not retain its admission gates");
    }
    let mut foreign = authorization.clone();
    foreign.replacement.api_instance_id = uuid::Uuid::new_v4().to_string();
    if store
        .finish_development_handoff_completion(&foreign)
        .is_ok()
        || store.read_development_handoff_completion()?.as_ref() != Some(&authorization)
    {
        bail!("foreign completion changed the pending authorization");
    }
    let history_relative = format!(
        "development/completion-authorizations/{}.json",
        commit.handoff_id
    );
    let history = fullmag_session::repository_path::checked_path(store.root(), &history_relative)?;
    let original_history = std::fs::read(&history)?;
    std::fs::write(&history, b"{corrupt fixture history")?;
    if store
        .prepare_development_handoff_completion(commit, &replacement)
        .is_ok()
        || store
            .finish_development_handoff_completion(&authorization)
            .is_ok()
        || std::fs::read(&history)? != b"{corrupt fixture history"
        || store.assert_development_admission_open().is_ok()
    {
        bail!("corrupt completion history was overwritten or opened admission");
    }
    std::fs::write(&history, original_history)?; // Restore only the fixture's own bytes.
                                                 // Simulate interruption between pending and history publication. Only the
                                                 // fixture's own history is removed; prepare must recover from exact pending.
    std::fs::remove_file(&history)?;
    if store
        .finish_development_handoff_completion(&authorization)
        .is_ok()
        || store.assert_development_admission_open().is_ok()
        || store.prepare_development_handoff_completion(commit, &replacement)? != authorization
    {
        bail!("missing completion history was not recovered explicitly");
    }
    // Simulate both retirement boundaries. Pending alone must still fence all
    // work and service startup after a process/store reopen.
    let commit_path = fullmag_session::repository_path::checked_path(
        store.root(),
        "development/HANDOFF-COMMIT.json",
    )?;
    std::fs::remove_file(&commit_path)?;
    if store.assert_development_admission_open().is_ok() {
        bail!("commit retirement reopened admission early");
    }
    let fence_path = fullmag_session::repository_path::checked_path(
        store.root(),
        "development/ADMISSION-FENCE.json",
    )?;
    std::fs::remove_file(&fence_path)?;
    let reopened = fullmag_session::SessionStore::open_existing(store.root().to_path_buf())?;
    if reopened.assert_development_admission_open().is_ok()
        || fullmag_session::runtime_service::RuntimeServiceOwner::acquire(
            &reopened,
            "completion-probe",
        )
        .is_ok()
    {
        bail!("pending journal alone did not fence admission and service startup");
    }
    reopened.finish_development_handoff_completion(&authorization)?;
    reopened.assert_development_admission_open()?;
    let history_bytes = std::fs::read(&history)?;
    if reopened.read_development_handoff_commit()?.is_some()
        || reopened.read_development_idle_fence()?.is_some()
        || reopened.read_development_handoff_completion()?.is_some()
        || reopened.finish_development_handoff_completion(&authorization)? != authorization
        || std::fs::read(&history)? != history_bytes
    {
        bail!("completion did not preserve immutable history and reopen admission");
    }
    let pending_path = fullmag_session::repository_path::checked_path(
        store.root(),
        "development/HANDOFF-COMPLETION.json",
    )?;
    let mut malformed = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&pending_path)?;
    malformed.write_all(b"{interrupted completion fixture")?;
    malformed.sync_all()?;
    drop(malformed);
    if reopened.assert_development_admission_open().is_ok()
        || reopened
            .acquire_development_idle_fence("other-owner", "other-nonce")
            .is_ok()
        || reopened
            .finish_development_handoff_completion(&authorization)
            .is_ok()
    {
        bail!("malformed pending completion was treated as open admission");
    }
    std::fs::remove_file(&pending_path)?; // Only this deliberately malformed fixture.
    let next_fence = reopened.acquire_development_idle_fence(
        &uuid::Uuid::new_v4().simple().to_string(),
        &uuid::Uuid::new_v4().to_string(),
    )?;
    if reopened
        .finish_development_handoff_completion(&authorization)
        .is_ok()
        || reopened.read_development_idle_fence()?.as_ref() != Some(&next_fence)
    {
        bail!("old completion affected a newer restart fence");
    }
    let next = reopened.accept_development_handoff(
        &next_fence,
        &replacement.api_instance_id,
        &uuid::Uuid::new_v4().to_string(),
        &"f".repeat(64),
        &commit.target_build_id,
        &commit.accepted_store_binding,
    )?;
    let mut next_replacement = replacement;
    next_replacement.api_instance_id = uuid::Uuid::new_v4().to_string();
    next_replacement.session_id = Some("completion-fixture-second-session".into());
    let next_authorization =
        reopened.prepare_development_handoff_completion(&next, &next_replacement)?;
    reopened.finish_development_handoff_completion(&next_authorization)?;
    reopened.assert_development_admission_open()?;
    if reopened
        .read_development_handoff_completion_authorization(&commit.handoff_id)?
        .as_ref()
        != Some(&authorization)
        || reopened
            .read_development_handoff_completion_authorization(&next.handoff_id)?
            .as_ref()
            != Some(&next_authorization)
    {
        bail!("repeated restart did not preserve both authorization records");
    }
    Ok(vec![
        "invalid-replacement-refused",
        "startup-reservation-refused",
        "pending-admission-and-abort-fenced",
        "foreign-finish-refused",
        "corrupt-history-preserved",
        "missing-history-explicit-recovery",
        "commit-retirement-still-fenced",
        "pending-only-reopen-and-startup-fenced",
        "partial-retirement-explicit-finish",
        "idempotent-readonly-finish",
        "malformed-pending-refused",
        "newer-restart-preserved",
        "two-complete-store-cycles",
    ])
}

/// Managed verifier only: drain the explicitly selected isolated service.
/// The production client's exact owner/config/fence validation is exercised;
/// this receipt makes no claim about API shutdown or a workspace replacement.
pub(crate) fn verify_development_service_drain(config_path: &std::path::Path) -> Result<()> {
    if std::env::var("FULLMAG_DEVELOPMENT_SERVICE_DRAIN_PROBE").as_deref() != Ok("1") {
        bail!("development service drain verification requires an explicit managed fixture");
    }
    let config = fullmag_session::runtime_service::RuntimeServiceConfig::read(config_path)?;
    let owner = fullmag_runtime_control::runtime_service_client::probe(
        &config.store_root,
        &config.target_id,
        5,
    )?;
    let proof =
        fullmag_runtime_control::runtime_service_client::drain_idle_confirmed(&owner, &config, 10)?;
    println!(
        "{}",
        serde_json::json!({
            "schema":"fullmag.development-service-idle-check.v1",
            "service_pid":proof.owner.pid, "state":proof.owner.state,
            "owner_sha256":fullmag_session::canonical_json_sha256(&serde_json::to_value(&proof.owner)?),
            "children":proof.owner.children, "fence_nonce":proof.admission_fence.nonce,
            "fence_sha256":fullmag_session::canonical_json_sha256(
                &serde_json::to_value(&proof.admission_fence)?),
        })
    );
    Ok(())
}

/// Exercise the production reservation and direct service startup in a managed
/// fixture. No live API is shut down or replaced by this diagnostic.
pub(crate) fn verify_development_cold_idle(config_path: &Path) -> Result<()> {
    if std::env::var("FULLMAG_DEVELOPMENT_COLD_IDLE_PROBE").as_deref() != Ok("1") {
        bail!("development cold idle verification requires an explicit managed fixture");
    }
    let config = fullmag_session::runtime_service::RuntimeServiceConfig::read(config_path)?;
    let owner = uuid::Uuid::new_v4().simple().to_string();
    let nonce = uuid::Uuid::new_v4().to_string();
    // Concurrent first acquisition must leave one complete stable descriptor,
    // never an empty inode that poisons subsequent service startup.
    if config
        .store_root
        .join("runtime-services/STARTUP-GATE.lock")
        .exists()
    {
        bail!("cold idle concurrency fixture requires an uninitialized startup gate");
    }
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    let mut contenders = Vec::new();
    for _ in 0..8 {
        let barrier = barrier.clone();
        let root = config.store_root.clone();
        contenders.push(std::thread::spawn(move || -> Result<bool> {
            barrier.wait();
            match fullmag_session::runtime_service_startup::RuntimeServiceStartupGuard::try_acquire(
                &root,
            ) {
                Ok(Some(guard)) => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                    drop(guard);
                    Ok(true)
                }
                Ok(None) => Ok(false),
                Err(error)
                    if error
                        .downcast_ref::<fullmag_session::StoreWriterBusy>()
                        .is_some() =>
                {
                    Ok(false)
                }
                Err(error) => Err(error),
            }
        }));
    }
    let mut acquired = 0;
    let mut contention_error = None;
    for contender in contenders {
        match contender.join() {
            Ok(Ok(true)) => acquired += 1,
            Ok(Ok(false)) => {}
            Ok(Err(error)) => contention_error = Some(error),
            Err(_) => contention_error = Some(anyhow::anyhow!("cold startup contender panicked")),
        }
    }
    if let Some(error) = contention_error {
        return Err(error);
    }
    if acquired == 0 {
        bail!("cold startup fixture did not acquire the initial gate");
    }
    let proof = fullmag_runtime_control::development_cold_idle::acquire_cold_idle_fence(
        &config.store_root,
        &owner,
        &nonce,
    )?;
    proof.verify_current()?;
    let fence = proof.admission_fence.clone();
    let service = std::env::current_exe()?.with_file_name(if cfg!(windows) {
        "fullmag-runtime-service.exe"
    } else {
        "fullmag-runtime-service"
    });
    let blocked_start = |expected: &str| -> Result<serde_json::Value> {
        let log_path =
            config_path.with_file_name(format!("cold-start-{}.log", uuid::Uuid::new_v4()));
        let stderr = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&log_path)?;
        let mut command = ProcessCommand::new(&service);
        command
            .arg("--config")
            .arg(config_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(stderr);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let mut child = BootstrapProcessGuard::new(ChildProcess(command.spawn()?));
        let pid = child.process_mut().0.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.process_mut().0.try_wait()? {
                break status;
            }
            if std::time::Instant::now() >= deadline {
                bail!("cold idle fixture service did not terminate before the deadline");
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        };
        child.release();
        if std::fs::metadata(&log_path)?.len() > 65536 {
            bail!("cold idle fixture stderr exceeded its bound");
        }
        let stderr = std::fs::read_to_string(&log_path)?;
        if status.success() || !stderr.contains(expected) {
            bail!("cold idle fixture did not refuse the specific protected startup");
        }
        Ok(serde_json::json!({"pid":pid,"waited":true,"exit_code":status.code()}))
    };
    let reserved = blocked_start("runtime service startup is reserved by another operation")?;
    proof.verify_current()?;
    drop(proof);
    let fenced =
        blocked_start("runtime service startup refused while development admission is closed")?;
    let store = fullmag_session::SessionStore::open_existing(config.store_root.clone())?;
    if store.read_development_idle_fence()?.as_ref() != Some(&fence) {
        bail!("cold idle fixture lost the durable fence after reservation drop");
    }
    // Explicit fixture abort, never an implicit failure-path cleanup.
    store.release_development_idle_fence(&fence)?;
    let repeated = fullmag_runtime_control::development_cold_idle::acquire_cold_idle_fence(
        &config.store_root,
        &owner,
        &uuid::Uuid::new_v4().to_string(),
    )?;
    repeated.release_fence()?;
    println!(
        "{}",
        serde_json::json!({
            "schema":"fullmag.development-cold-idle-check.v1",
            "children":[reserved,fenced], "fence_nonce":nonce,
            "fence_sha256":fullmag_session::canonical_json_sha256(&serde_json::to_value(&fence)?),
            "explicit_abort":true,"reacquired":true,
        "initialization_contenders":8,"initialization_acquired":acquired,
        })
    );
    Ok(())
}

pub(crate) fn which_opener() -> Result<String> {
    let candidates: &[&str] = if cfg!(windows) {
        &["cmd.exe"]
    } else if is_wsl_environment() {
        &[
            "wslview",
            "cmd.exe",
            "/mnt/c/Windows/System32/cmd.exe",
            "xdg-open",
            "open",
        ]
    } else {
        &["xdg-open", "open", "wslview"]
    };
    for candidate in candidates {
        if command_available(candidate) {
            return Ok((*candidate).to_string());
        }
    }
    bail!("no browser opener found")
}

fn is_wsl_environment() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some() || std::env::var_os("WSL_INTEROP").is_some()
}

fn command_available(command: &str) -> bool {
    if command.contains('/') {
        return Path::new(command).is_file();
    }
    command_exists(command)
}

fn browser_open_args(opener: &str, url: &str) -> Vec<String> {
    if opener
        .rsplit(['/', '\\'])
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
    {
        return vec![
            "/C".to_string(),
            "start".to_string(),
            String::new(),
            url.to_string(),
        ];
    }
    vec![url.to_string()]
}

#[cfg(windows)]
pub(crate) fn command_exists(cmd: &str) -> bool {
    ProcessCommand::new("where.exe")
        .arg(cmd)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(not(windows))]
pub(crate) fn command_exists(cmd: &str) -> bool {
    ProcessCommand::new("which")
        .arg(cmd)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

pub(crate) fn repo_root() -> PathBuf {
    if let Some(root) = std::env::current_exe().ok().and_then(|executable| {
        fullmag_runtime_control::python_runtime::packaged_windows_root(&executable)
    }) {
        return root;
    }
    if let Some(root) = std::env::var_os("FULLMAG_REPO_ROOT") {
        return PathBuf::from(root);
    }
    if let Ok(self_exe) = std::env::current_exe() {
        if let Some(install_root) = packaged_install_root(&self_exe) {
            return install_root;
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crate dir should have parent")
        .parent()
        .expect("workspace root should exist")
        .to_path_buf()
}

#[cfg(test)]
mod verified_loopback_and_window_bridge_tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;

    struct EnvGuard {
        vars: Vec<(String, Option<OsString>)>,
    }

    impl EnvGuard {
        fn new(names: &[&str]) -> Self {
            let vars = names
                .iter()
                .map(|name| ((*name).to_string(), std::env::var_os(name)))
                .collect();
            Self { vars }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            clear_pinned_api_auth_target();
            for (name, previous) in &self.vars {
                match previous {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }

    fn read_http_req_on_socket(reader: &mut BufReader<&mut TcpStream>) -> Option<String> {
        let mut raw = Vec::new();
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = reader.read_until(b'\n', &mut line).ok()?;
            if n == 0 {
                return None;
            }
            raw.extend_from_slice(&line);
            if raw.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let head = String::from_utf8_lossy(&raw).into_owned();
        let content_len = head
            .lines()
            .skip(1)
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        if content_len > 0 {
            let mut body = vec![0u8; content_len];
            reader.read_exact(&mut body).ok()?;
        }
        Some(head)
    }

    #[test]
    fn live_publisher_scope_reverify_healthz_on_server_swap_never_leaks_bearer() {
        let _lock = TEST_AUTH_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _env = EnvGuard::new(&[API_AUTH_TOKEN_ENV]);

        let uuid_1 = "11111111-1111-4111-8111-111111111111";
        let uuid_2 = "22222222-2222-4222-8222-222222222222";
        let secret = "publisher-swap-secret-never-leak";

        // Server 1 (legitimate U1): serves /healthz keep-alive + Publication 1 (keep-alive)
        // + Publication 2 (reusing the verified keep-alive socket!), then closes and shuts down.
        let listener1 = TcpListener::bind("127.0.0.1:0").expect("bind legitimate server");
        let port = listener1.local_addr().unwrap().port();
        let s1_captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let s1_cap_srv = Arc::clone(&s1_captured);
        let server1 = thread::spawn(move || {
            let (mut stream, _) = listener1.accept().expect("accept conn 1");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut reader = BufReader::new(&mut stream);
            for step in 0..3 {
                let req = read_http_req_on_socket(&mut reader).expect("expected request on conn 1");
                s1_cap_srv.lock().unwrap().push(req.clone());
                let (body, conn) = if step == 0 {
                    assert!(req.starts_with("GET /healthz "));
                    (r#"{"status":"ok","service":"fullmag-api"}"#.to_string(), "keep-alive")
                } else {
                    assert!(req.starts_with("POST /v1/internal/live/current/snapshot "));
                    let rev = step;
                    (
                        format!(
                            r#"{{"status":"ok","revision":{rev},"session_scope":{{"session_id":"sess-swap","session_epoch":"sess-swap@1","request_scope_epoch":"{uuid_1}:1"}}}}"#
                        ),
                        if step == 1 { "keep-alive" } else { "close" },
                    )
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {uuid_1}\r\nContent-Length: {}\r\nConnection: {conn}\r\n\r\n{body}",
                    body.len()
                );
                reader.get_mut().write_all(resp.as_bytes()).unwrap();
            }
        });

        std::env::set_var(API_AUTH_TOKEN_ENV, secret);
        pin_verified_api_auth_target("http", "127.0.0.1", port, uuid_1);
        let url = format!("http://127.0.0.1:{port}/v1/internal/live/current/snapshot");
        let scope = LivePublisherScope::new("sess-swap");

        // Publication 1: verifies /healthz == U1 and publishes on the same keep-alive socket.
        scope
            .send(
                "sess-swap",
                &url,
                current_live_api_client()
                    .post(&url)
                    .json(&serde_json::json!({"session_id": "sess-swap", "seq": 1})),
            )
            .expect("publication 1 must succeed on verified socket");

        // Publication 2: reuses the SAME verified keep-alive socket (no extra /healthz needed),
        // then server closes socket.
        scope
            .send(
                "sess-swap",
                &url,
                current_live_api_client()
                    .post(&url)
                    .json(&serde_json::json!({"session_id": "sess-swap", "seq": 2})),
            )
            .expect("publication 2 must succeed on same verified socket");
        server1.join().unwrap();

        let s1_reqs = s1_captured.lock().unwrap();
        assert_eq!(s1_reqs.len(), 3);
        assert!(s1_reqs[0].starts_with("GET /healthz "));
        assert!(!s1_reqs[0].to_ascii_lowercase().contains("authorization:"));
        assert!(s1_reqs[1]
            .to_ascii_lowercase()
            .contains(&format!("authorization: bearer {secret}")));
        assert!(s1_reqs[2]
            .to_ascii_lowercase()
            .contains(&format!("authorization: bearer {secret}")));

        // Now a rogue listener with UUID U2 takes over the EXACT SAME port!
        let rogue_listener =
            TcpListener::bind(("127.0.0.1", port)).expect("rebind rogue listener on same port");
        let rogue_captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let rogue_cap_srv = Arc::clone(&rogue_captured);
        let rogue_server = thread::spawn(move || {
            let (mut stream, _) = rogue_listener.accept().expect("accept reconnect");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut reader = BufReader::new(&mut stream);
            while let Some(req) = read_http_req_on_socket(&mut reader) {
                rogue_cap_srv.lock().unwrap().push(req);
                let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {uuid_2}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                    body.len()
                );
                if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                    break;
                }
            }
        });

        // Publication 3 MUST reconnect, probe /healthz, observe U2 != U1, fail closed,
        // and NEVER transmit Authorization: Bearer to the rogue listener!
        let err = scope
            .send(
                "sess-swap",
                &url,
                current_live_api_client()
                    .post(&url)
                    .json(&serde_json::json!({"session_id": "sess-swap", "seq": 3})),
            )
            .expect_err("swapped rogue listener MUST be rejected");
        assert!(
            format!("{err:#}").contains("differs from expected"),
            "expected instance mismatch error, got: {err:#}"
        );
        rogue_server.join().unwrap();

        let rogue_reqs = rogue_captured.lock().unwrap();
        assert_eq!(
            rogue_reqs.len(),
            1,
            "rogue listener must receive ONLY unauthenticated /healthz, got: {:?}",
            *rogue_reqs
        );
        assert!(rogue_reqs[0].starts_with("GET /healthz "));
        assert!(
            !rogue_reqs[0].to_ascii_lowercase().contains("authorization:"),
            "rogue listener MUST NEVER receive Bearer token: {}",
            rogue_reqs[0]
        );
    }

    #[test]
    fn loopback_cli_requests_never_use_http_proxy_or_all_proxy() {
        let _lock = TEST_AUTH_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _env = EnvGuard::new(&[
            API_AUTH_TOKEN_ENV,
            "HTTP_PROXY",
            "http_proxy",
            "ALL_PROXY",
            "all_proxy",
            "NO_PROXY",
            "no_proxy",
        ]);

        // Trap proxy listener: MUST receive ZERO connections!
        let trap_listener = TcpListener::bind("127.0.0.1:0").expect("bind proxy trap");
        let trap_port = trap_listener.local_addr().unwrap().port();
        trap_listener.set_nonblocking(true).unwrap();
        let trap_stop = Arc::new(AtomicBool::new(false));
        let trap_stop_srv = Arc::clone(&trap_stop);
        let trap_hits = Arc::new(AtomicUsize::new(0));
        let trap_hits_srv = Arc::clone(&trap_hits);
        let trap_thread = thread::spawn(move || {
            while !trap_stop_srv.load(Ordering::Acquire) {
                match trap_listener.accept() {
                    Ok((mut stream, _)) => {
                        trap_hits_srv.fetch_add(1, Ordering::AcqRel);
                        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let instance_id = "33333333-3333-4333-8333-333333333333";
        let secret = "proxy-trap-secret";
        let api_listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback API");
        let api_port = api_listener.local_addr().unwrap().port();
        api_listener.set_nonblocking(true).unwrap();
        let api_stop = Arc::new(AtomicBool::new(false));
        let api_stop_srv = Arc::clone(&api_stop);
        let api_thread = thread::spawn(move || {
            while !api_stop_srv.load(Ordering::Acquire) {
                match api_listener.accept() {
                    Ok((mut stream, _)) => {
                        thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                            let mut reader = BufReader::new(&mut stream);
                            while let Some(req) = read_http_req_on_socket(&mut reader) {
                                let first = req.lines().next().unwrap_or_default();
                                let client_close =
                                    req.to_ascii_lowercase().contains("connection: close");
                                let (body, conn) = if first.starts_with("GET /healthz ") {
                                    (
                                        r#"{"status":"ok","service":"fullmag-api"}"#.to_string(),
                                        if client_close { "close" } else { "keep-alive" },
                                    )
                                } else if first.starts_with("POST /v1/internal/live/current/snapshot ")
                                {
                                    (
                                        format!(
                                            r#"{{"status":"ok","revision":1,"session_scope":{{"session_id":"sess-proxy","session_epoch":"sess-proxy@1","request_scope_epoch":"{instance_id}:1"}}}}"#
                                        ),
                                        if client_close { "close" } else { "keep-alive" },
                                    )
                                } else {
                                    (r#"{"status":"ok"}"#.to_string(), "close")
                                };
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: {conn}\r\n\r\n{body}",
                                    body.len()
                                );
                                if reader.get_mut().write_all(resp.as_bytes()).is_err()
                                    || conn == "close"
                                {
                                    break;
                                }
                            }
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let proxy_url = format!("http://127.0.0.1:{trap_port}");
        std::env::set_var("HTTP_PROXY", &proxy_url);
        std::env::set_var("http_proxy", &proxy_url);
        std::env::set_var("ALL_PROXY", &proxy_url);
        std::env::set_var("all_proxy", &proxy_url);
        std::env::remove_var("NO_PROXY");
        std::env::remove_var("no_proxy");
        std::env::set_var(API_AUTH_TOKEN_ENV, secret);
        pin_verified_api_auth_target("http", "127.0.0.1", api_port, instance_id);

        // 1. Authenticated publication via LivePublisherScope (VerifiedLoopbackHttpClient).
        let snap_url = format!("http://127.0.0.1:{api_port}/v1/internal/live/current/snapshot");
        let scope = LivePublisherScope::new("sess-proxy");
        scope
            .send(
                "sess-proxy",
                &snap_url,
                current_live_api_client()
                    .post(&snap_url)
                    .json(&serde_json::json!({"session_id": "sess-proxy"})),
            )
            .expect("authenticated loopback publication must bypass HTTP_PROXY");

        // 2. Unauthenticated static readiness + frontend readiness (.no_proxy() clients).
        let endpoint = ApiEndpoint {
            scheme: "http".to_string(),
            host: "127.0.0.1".to_string(),
            port: api_port,
        };
        assert!(static_control_room_is_ready_for_endpoint(
            &endpoint,
            Duration::from_secs(2)
        ));
        assert!(frontend_is_ready_with_timeout(
            api_port,
            Duration::from_secs(2)
        ));

        // 3. Unauthenticated send_verified_api_request on loopback.
        std::env::remove_var(API_AUTH_TOKEN_ENV);
        let unauth = send_verified_api_request(
            "GET",
            &format!("http://127.0.0.1:{api_port}/v2/sessions"),
            &[],
            None,
            None,
            Duration::from_secs(2),
            DEFAULT_MAX_API_RESPONSE_BYTES,
        )
        .expect("unauthenticated loopback request must bypass HTTP_PROXY");
        assert!(unauth.is_success());

        api_stop.store(true, Ordering::Release);
        trap_stop.store(true, Ordering::Release);
        api_thread.join().unwrap();
        trap_thread.join().unwrap();

        assert_eq!(
            trap_hits.load(Ordering::Acquire),
            0,
            "HTTP_PROXY/ALL_PROXY trap listener MUST NEVER receive any loopback CLI request"
        );
    }

    #[test]
    fn local_authorized_window_bridge_serves_protected_static_api_and_ws_without_token_in_url() {
        let _lock = TEST_AUTH_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _env = EnvGuard::new(&[API_AUTH_TOKEN_ENV]);

        let valid_uuid = "44444444-4444-4444-8444-444444444444";
        let rogue_uuid = "55555555-5555-4555-8555-555555555555";
        let secret = "packaged-ui-bearer-secret-xyz";

        // 1. Mock Bearer-protected static + REST + WebSocket server returning 401
        //    whenever Authorization: Bearer <secret> or x-fullmag-api-instance is missing.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind protected API server");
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
                            let lower = req.to_ascii_lowercase();
                            let authorized = lower
                                .contains(&format!("authorization: bearer {secret}"))
                                && lower.contains(&format!("x-fullmag-api-instance: {valid_uuid}"));

                            if first.starts_with("GET /healthz ") {
                                let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {valid_uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                    body.len()
                                );
                                if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                    break;
                                }
                                continue;
                            }

                            if !authorized {
                                let body = r#"{"code":"unauthorized"}"#;
                                let resp = format!(
                                    "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {valid_uuid}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                                let _ = reader.get_mut().write_all(resp.as_bytes());
                                break;
                            }

                            if first.starts_with("GET /v2/sessions/s1/events/ws ")
                                && lower.contains("upgrade: websocket")
                            {
                                let resp = format!(
                                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: dummy-accept\r\nx-fullmag-api-instance: {valid_uuid}\r\n\r\n"
                                );
                                if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                    break;
                                }
                                let mut ws_buf = [0u8; 64];
                                if let Ok(n) = reader.read(&mut ws_buf) {
                                    if &ws_buf[..n] == b"ws-client-ping" {
                                        let _ = reader.get_mut().write_all(b"ws-event-ok");
                                        let _ = reader.get_mut().flush();
                                    }
                                }
                                break;
                            }

                            let (content_type, body) = if first.starts_with("GET / ") {
                                ("text/html", "<!doctype html><html><body>Control Room</body></html>")
                            } else if first.starts_with("GET /v2/sessions ") {
                                (
                                    "application/json",
                                    r#"{"schema_version":"2.0.0","sessions":[{"session_id":"s1","current":true}]}"#,
                                )
                            } else {
                                ("application/json", r#"{"code":"not_found"}"#)
                            };
                            let status = if body.contains("not_found") {
                                "404 Not Found"
                            } else {
                                "200 OK"
                            };
                            let resp = format!(
                                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nx-fullmag-api-instance: {valid_uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                body.len()
                            );
                            if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                break;
                            }
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let endpoint = ApiEndpoint {
            scheme: "http".to_string(),
            host: "127.0.0.1".to_string(),
            port,
        };

        // Direct unauthenticated static readiness against protected API returns false (401!).
        assert!(
            !static_control_room_is_ready_for_endpoint(&endpoint, Duration::from_secs(2)),
            "protected static root must reject direct unauthenticated GET / with 401"
        );

        let bridge = LocalAuthorizedWindowBridge::start(
            endpoint.clone(),
            valid_uuid.to_string(),
            secret.to_string(),
        )
        .expect("window bridge must start");

        // Bridge URL is strictly 127.0.0.1:<port>/ and contains ZERO Bearer token!
        assert!(bridge.web_url().starts_with("http://127.0.0.1:"));
        assert!(bridge.web_url().ends_with('/'));
        assert!(!bridge.web_url().contains(secret));

        // Readiness through the bridge returns true (200 OK on /)!
        assert!(
            bridge.verify_static_root_ready(Duration::from_secs(5)),
            "static readiness through LocalAuthorizedWindowBridge must succeed with 200 OK"
        );

        // Fetch GET / through bridge -> 200 OK + HttpOnly; SameSite=Strict session cookie!
        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let root_resp = http.get(bridge.web_url()).send().expect("GET / via bridge");
        assert_eq!(root_resp.status().as_u16(), 200);
        let set_cookie = root_resp
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .expect("GET / must issue window bridge session cookie")
            .to_str()
            .unwrap()
            .to_string();
        let expected_cookie_prefix = format!("fullmag_window_bridge_session_{}=", bridge.port());
        assert!(
            set_cookie.contains(&expected_cookie_prefix)
                && set_cookie.contains("HttpOnly")
                && set_cookie.contains("SameSite=Strict"),
            "unexpected Set-Cookie attributes: {set_cookie}"
        );
        let cookie_pair = set_cookie.split(';').next().unwrap().trim().to_string();
        let html = root_resp.text().unwrap();
        assert!(html.contains("Control Room"));

        // Direct GET /v2/sessions WITHOUT window cookie -> 403 Forbidden!
        let no_cookie_resp = http
            .get(format!("{}/v2/sessions", bridge.base_url()))
            .send()
            .expect("GET /v2/sessions without cookie");
        assert_eq!(no_cookie_resp.status().as_u16(), 403);

        // GET /v2/sessions WITH window cookie -> 200 OK with protected payload!
        let sessions_resp = http
            .get(format!("{}/v2/sessions", bridge.base_url()))
            .header(reqwest::header::COOKIE, &cookie_pair)
            .send()
            .expect("GET /v2/sessions with window cookie");
        assert_eq!(sessions_resp.status().as_u16(), 200);
        let sessions_json: serde_json::Value = sessions_resp.json().unwrap();
        assert_eq!(sessions_json["sessions"][0]["session_id"], "s1");

        // Cross-origin request (even WITH valid window cookie!) -> 403 Forbidden!
        let evil_origin_resp = http
            .get(format!("{}/v2/sessions", bridge.base_url()))
            .header(reqwest::header::COOKIE, &cookie_pair)
            .header(reqwest::header::ORIGIN, "https://evil.example")
            .send()
            .expect("cross-origin request to bridge");
        assert_eq!(evil_origin_resp.status().as_u16(), 403);

        // WebSocket upgrade WITH window cookie -> 101 Switching Protocols + bidirectional relay!
        let mut ws_stream =
            TcpStream::connect(("127.0.0.1", bridge.port())).expect("connect bridge WS");
        ws_stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let ws_upgrade = format!(
            "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://127.0.0.1:{}\r\nCookie: {cookie_pair}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
            bridge.port(),
            bridge.port()
        );
        ws_stream.write_all(ws_upgrade.as_bytes()).unwrap();
        let mut ws_reader = BufReader::new(ws_stream);
        let mut ws_resp_head = String::new();
        loop {
            let mut line = String::new();
            let n = ws_reader.read_line(&mut line).unwrap();
            assert!(n > 0, "bridge closed before 101 response");
            ws_resp_head.push_str(&line);
            if ws_resp_head.ends_with("\r\n\r\n") {
                break;
            }
        }
        assert!(
            ws_resp_head.starts_with("HTTP/1.1 101 "),
            "expected 101 Switching Protocols, got: {ws_resp_head}"
        );
        ws_reader.get_mut().write_all(b"ws-client-ping").unwrap();
        ws_reader.get_mut().flush().unwrap();
        let mut ws_payload = [0u8; 11];
        ws_reader.read_exact(&mut ws_payload).unwrap();
        assert_eq!(&ws_payload, b"ws-event-ok");

        // Verify Tauri env points to the bridge with ZERO Bearer token anywhere in env!
        let bridge_port = bridge.port();
        let ready = ControlPlaneReady {
            api_port: port,
            api_endpoint: endpoint,
            web_url: bridge.web_url(),
            web_port: bridge_port,
            api_child: None,
            frontend_child: None,
            development_owner: None,
            window_bridge: Some(bridge),
        };
        let tauri_env = build_open_in_tauri_env(&ready, "hub", valid_uuid)
            .expect("build_open_in_tauri_env must succeed with window bridge");
        for (k, v) in &tauri_env {
            assert!(
                !v.contains(secret),
                "Tauri env {k} must NEVER contain Bearer secret: {v}"
            );
        }
        assert!(tauri_env.iter().any(|(k, v)| {
            k == "FULLMAG_UI_URL"
                && v == &format!("http://127.0.0.1:{bridge_port}/workspace/?fullmag_api_instance={valid_uuid}")
        }));
        assert!(tauri_env.iter().any(|(k, v)| {
            k == "FULLMAG_API_BASE" && v == &format!("http://127.0.0.1:{bridge_port}/")
        }));

        drop(ready);
        stop.store(true, Ordering::Release);
        server.join().unwrap();

        // 2. Rogue upstream with wrong /healthz instance ID MUST NEVER receive Bearer token!
        let rogue_listener = TcpListener::bind("127.0.0.1:0").expect("bind rogue upstream");
        let rogue_port = rogue_listener.local_addr().unwrap().port();
        rogue_listener.set_nonblocking(true).unwrap();
        let rogue_stop = Arc::new(AtomicBool::new(false));
        let rogue_stop_srv = Arc::clone(&rogue_stop);
        let rogue_reqs = Arc::new(Mutex::new(Vec::<String>::new()));
        let rogue_reqs_srv = Arc::clone(&rogue_reqs);
        let rogue_thread = thread::spawn(move || {
            while !rogue_stop_srv.load(Ordering::Acquire) {
                match rogue_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        let mut reader = BufReader::new(&mut stream);
                        while let Some(req) = read_http_req_on_socket(&mut reader) {
                            rogue_reqs_srv.lock().unwrap().push(req);
                            let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {rogue_uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                body.len()
                            );
                            if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                break;
                            }
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let rogue_bridge = LocalAuthorizedWindowBridge::start(
            ApiEndpoint {
                scheme: "http".to_string(),
                host: "127.0.0.1".to_string(),
                port: rogue_port,
            },
            valid_uuid.to_string(),
            secret.to_string(),
        )
        .expect("rogue test bridge should bind");
        assert!(
            !rogue_bridge.verify_static_root_ready(Duration::from_secs(3)),
            "bridge targeting rogue instance must fail closed (502)"
        );
        drop(rogue_bridge);
        rogue_stop.store(true, Ordering::Release);
        rogue_thread.join().unwrap();

        let captured_rogue = rogue_reqs.lock().unwrap();
        assert!(
            !captured_rogue.is_empty(),
            "rogue upstream should have seen unauthenticated /healthz"
        );
        for req in captured_rogue.iter() {
            assert!(req.starts_with("GET /healthz "), "unexpected rogue request: {req}");
            assert!(
                !req.to_ascii_lowercase().contains("authorization:"),
                "bridge MUST NEVER transmit Bearer to rogue upstream: {req}"
            );
        }
    }

    #[test]
    fn verified_loopback_client_does_not_replay_timed_out_post_but_retries_closed_idle_socket() {
        let instance_id = "66666666-6666-4666-8666-666666666666";
        let secret = "retry-policy-secret";

        // Subcase A: Reused keep-alive socket times out after receiving POST -> MUST NOT replay POST!
        let slow_listener = TcpListener::bind("127.0.0.1:0").expect("bind slow server");
        let slow_port = slow_listener.local_addr().unwrap().port();
        let slow_stop = Arc::new(AtomicBool::new(false));
        let slow_stop_srv = Arc::clone(&slow_stop);
        let post_count = Arc::new(AtomicUsize::new(0));
        let post_count_srv = Arc::clone(&post_count);
        let slow_thread = thread::spawn(move || {
            slow_listener.set_nonblocking(true).unwrap();
            while !slow_stop_srv.load(Ordering::Acquire) {
                match slow_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut reader = BufReader::new(&mut stream);
                        while let Some(req) = read_http_req_on_socket(&mut reader) {
                            let first = req.lines().next().unwrap_or_default();
                            if first.starts_with("GET /healthz ") {
                                let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                    body.len()
                                );
                                if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                    break;
                                }
                            } else if first.starts_with("GET /v2/sessions ") {
                                let body = r#"{"sessions":[]}"#;
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                    body.len()
                                );
                                if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                    break;
                                }
                            } else if first.starts_with("POST /v2/sessions/s1/model/syncs ") {
                                post_count_srv.fetch_add(1, Ordering::AcqRel);
                                // Delay longer than client timeout so read_http_response_from_reader hits TimedOut.
                                thread::sleep(Duration::from_millis(450));
                                break;
                            } else {
                                break;
                            }
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let client = VerifiedLoopbackHttpClient::new();
        let get_resp = client
            .send(
                "GET",
                &format!("http://127.0.0.1:{slow_port}/v2/sessions"),
                &[],
                None,
                secret,
                instance_id,
                Duration::from_secs(2),
                DEFAULT_MAX_API_RESPONSE_BYTES,
            )
            .expect("initial GET must populate idle keep-alive socket");
        assert_eq!(get_resp.status, 200);

        let post_err = client
            .send(
                "POST",
                &format!("http://127.0.0.1:{slow_port}/v2/sessions/s1/model/syncs"),
                &[("Content-Type".to_string(), "application/json".to_string())],
                Some(b"{}"),
                secret,
                instance_id,
                Duration::from_millis(150),
                DEFAULT_MAX_API_RESPONSE_BYTES,
            )
            .expect_err("timed-out POST must fail rather than retrying");
        let _ = post_err;
        slow_stop.store(true, Ordering::Release);
        slow_thread.join().unwrap();
        assert_eq!(
            post_count.load(Ordering::Acquire),
            1,
            "mutating POST MUST NEVER be replayed after a TimedOut on a reused keep-alive socket"
        );

        // Subcase B: Reused keep-alive socket closes before sending response headers (EOF)
        // -> retries ONCE on a fresh socket with /healthz verification and succeeds!
        let eof_listener = TcpListener::bind("127.0.0.1:0").expect("bind eof server");
        let eof_port = eof_listener.local_addr().unwrap().port();
        let conn_count = Arc::new(AtomicUsize::new(0));
        let conn_count_srv = Arc::clone(&conn_count);
        let eof_thread = thread::spawn(move || {
            // Connection 1: /healthz -> GET #1 (keep-alive) -> receives GET #2 and drops with EOF before headers.
            let (mut s1, _) = eof_listener.accept().expect("accept eof conn 1");
            conn_count_srv.fetch_add(1, Ordering::AcqRel);
            let _ = s1.set_read_timeout(Some(Duration::from_secs(2)));
            let mut r1 = BufReader::new(&mut s1);
            let req = read_http_req_on_socket(&mut r1).expect("healthz 1");
            assert!(req.starts_with("GET /healthz "));
            let health = r#"{"status":"ok","service":"fullmag-api"}"#;
            r1.get_mut()
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{health}",
                        health.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
            let req2 = read_http_req_on_socket(&mut r1).expect("get 1");
            assert!(req2.starts_with("GET /v2/sessions "));
            let body = r#"{"sessions":[]}"#;
            r1.get_mut()
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
            // Read GET #2 on the reused socket, then close immediately with 0 response bytes (pre-header EOF).
            let req3 = read_http_req_on_socket(&mut r1).expect("get 2 on stale socket");
            assert!(req3.starts_with("GET /v2/sessions "));
            drop(r1);
            drop(s1);

            // Connection 2: fresh /healthz -> retried GET #2 succeeds!
            let (mut s2, _) = eof_listener.accept().expect("accept eof conn 2");
            conn_count_srv.fetch_add(1, Ordering::AcqRel);
            let _ = s2.set_read_timeout(Some(Duration::from_secs(2)));
            let mut r2 = BufReader::new(&mut s2);
            let h2 = read_http_req_on_socket(&mut r2).expect("healthz 2");
            assert!(h2.starts_with("GET /healthz "));
            assert!(!h2.to_ascii_lowercase().contains("authorization:"));
            r2.get_mut()
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{health}",
                        health.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
            let g2 = read_http_req_on_socket(&mut r2).expect("retried get 2");
            assert!(g2.starts_with("GET /v2/sessions "));
            r2.get_mut()
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
        });

        let eof_client = VerifiedLoopbackHttpClient::new();
        let url = format!("http://127.0.0.1:{eof_port}/v2/sessions");
        assert_eq!(
            eof_client
                .send(
                    "GET",
                    &url,
                    &[],
                    None,
                    secret,
                    instance_id,
                    Duration::from_secs(2),
                    DEFAULT_MAX_API_RESPONSE_BYTES
                )
                .expect("GET #1 should succeed")
                .status,
            200
        );
        assert_eq!(
            eof_client
                .send(
                    "GET",
                    &url,
                    &[],
                    None,
                    secret,
                    instance_id,
                    Duration::from_secs(2),
                    DEFAULT_MAX_API_RESPONSE_BYTES
                )
                .expect("pre-header EOF on reused socket should retry cleanly with /healthz")
                .status,
            200
        );
        eof_thread.join().unwrap();
        assert_eq!(conn_count.load(Ordering::Acquire), 2);
    }

    #[test]
    fn window_bridge_handles_304_204_safe_relative_redirects_and_rejects_external_redirects() {
        let uuid = "77777777-7777-4777-8777-777777777777";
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
                            } else if first.starts_with("GET /workspace/?x=1 ") {
                                let body = "<html>workspace</html>";
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                    body.len()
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
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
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

        // 1. Relative 307 /workspace?x=1 -> /workspace/?x=1 passes through cleanly AND issues port-scoped cookie!
        let redir_resp = http
            .get(format!("{}/workspace?x=1", bridge.base_url()))
            .send()
            .expect("GET /workspace?x=1");
        assert_eq!(redir_resp.status().as_u16(), 307);
        assert_eq!(
            redir_resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok()),
            Some("/workspace/?x=1")
        );
        let set_cookie = redir_resp
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .expect("307 shell navigation must issue session cookie")
            .to_str()
            .unwrap()
            .to_string();
        let cookie_pair = set_cookie.split(';').next().unwrap().trim().to_string();

        // 2. 304 Not Modified passes through cleanly WITH NO Content-Length header!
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
        assert!(
            !raw_304_resp.to_ascii_lowercase().contains("content-length:"),
            "304 response MUST omit Content-Length: {raw_304_resp}"
        );
        assert!(raw_304_resp.to_ascii_lowercase().contains("etag: \"v1\""));

        // 3. 204 No Content passes through cleanly WITH NO Content-Length header!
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
        assert!(
            !raw_204_resp.to_ascii_lowercase().contains("content-length:"),
            "204 response MUST omit Content-Length: {raw_204_resp}"
        );

        // 4. Cross-origin absolute and protocol-relative redirects MUST be rejected with 502!
        let evil_abs = http
            .get(format!("{}/v2/evil-abs", bridge.base_url()))
            .header(reqwest::header::COOKIE, &cookie_pair)
            .send()
            .expect("GET /v2/evil-abs");
        assert_eq!(evil_abs.status().as_u16(), 502);

        let evil_proto_rel = http
            .get(format!("{}/v2/evil-proto-rel", bridge.base_url()))
            .header(reqwest::header::COOKIE, &cookie_pair)
            .send()
            .expect("GET /v2/evil-proto-rel");
        assert_eq!(evil_proto_rel.status().as_u16(), 502);

        drop(bridge);
        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }

    #[test]
    fn window_bridge_port_scoped_cookies_isolate_concurrent_windows_and_refresh_stale_shell_cookie()
    {
        let uuid = "88888888-8888-4888-8888-888888888888";
        let secret = "bridge-multi-window-secret";

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind upstream");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let upstream_cookies = Arc::new(Mutex::new(Vec::<String>::new()));
        let upstream_cookies_srv = Arc::clone(&upstream_cookies);
        let server = thread::spawn(move || {
            while !stop_srv.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut reader = BufReader::new(&mut stream);
                        while let Some(req) = read_http_req_on_socket(&mut reader) {
                            let first = req.lines().next().unwrap_or_default();
                            if !first.starts_with("GET /healthz ") {
                                for line in req.lines().skip(1) {
                                    if line.to_ascii_lowercase().starts_with("cookie:") {
                                        upstream_cookies_srv.lock().unwrap().push(line.to_string());
                                    }
                                }
                            }
                            let body = if first.starts_with("GET /healthz ") {
                                r#"{"status":"ok","service":"fullmag-api"}"#
                            } else if first.starts_with("GET / ") {
                                "<html>ok</html>"
                            } else {
                                r#"{"sessions":[]}"#
                            };
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {uuid}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                body.len()
                            );
                            if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                                break;
                            }
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let endpoint = ApiEndpoint {
            scheme: "http".to_string(),
            host: "127.0.0.1".to_string(),
            port,
        };
        let bridge_a =
            LocalAuthorizedWindowBridge::start(endpoint.clone(), uuid.to_string(), secret.to_string())
                .expect("start bridge A");
        let bridge_b =
            LocalAuthorizedWindowBridge::start(endpoint, uuid.to_string(), secret.to_string())
                .expect("start bridge B");
        assert_ne!(bridge_a.port(), bridge_b.port());

        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        let resp_a = http.get(bridge_a.web_url()).send().unwrap();
        assert_eq!(resp_a.status().as_u16(), 200);
        let cookie_a = resp_a
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_string();
        assert!(cookie_a.starts_with(&format!("fullmag_window_bridge_session_{}=", bridge_a.port())));

        let resp_b = http.get(bridge_b.web_url()).send().unwrap();
        assert_eq!(resp_b.status().as_u16(), 200);
        let cookie_b = resp_b
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_string();
        assert!(cookie_b.starts_with(&format!("fullmag_window_bridge_session_{}=", bridge_b.port())));
        assert_ne!(cookie_a, cookie_b);

        // RFC 6265 browser sends BOTH host-level cookies to BOTH bridges; both succeed without clobbering!
        let combined_jar = format!("{cookie_a}; {cookie_b}");
        assert_eq!(
            http.get(format!("{}/v2/sessions", bridge_a.base_url()))
                .header(reqwest::header::COOKIE, &combined_jar)
                .send()
                .unwrap()
                .status()
                .as_u16(),
            200
        );
        assert_eq!(
            http.get(format!("{}/v2/sessions", bridge_b.base_url()))
                .header(reqwest::header::COOKIE, &combined_jar)
                .send()
                .unwrap()
                .status()
                .as_u16(),
            200
        );

        // Stale cookie on valid shell_nav refreshes cookie (200 + Set-Cookie),
        // while stale cookie on /v2/... or WS upgrade returns 403!
        let stale_cookie_a = format!("fullmag_window_bridge_session_{}=stale-deadbeef", bridge_a.port());
        let refreshed = http
            .get(bridge_a.web_url())
            .header(reqwest::header::COOKIE, &stale_cookie_a)
            .send()
            .unwrap();
        assert_eq!(refreshed.status().as_u16(), 200);
        let refreshed_set_cookie = refreshed
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .expect("stale cookie on shell_nav must be refreshed")
            .to_str()
            .unwrap();
        assert!(refreshed_set_cookie.starts_with(&cookie_a));

        assert_eq!(
            http.get(format!("{}/v2/sessions", bridge_a.base_url()))
                .header(reqwest::header::COOKIE, &stale_cookie_a)
                .send()
                .unwrap()
                .status()
                .as_u16(),
            403
        );
        let mut stale_ws = TcpStream::connect(("127.0.0.1", bridge_a.port())).unwrap();
        stale_ws
            .write_all(
                format!(
                    "GET /v2/sessions/s1/events/ws HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nCookie: {stale_cookie_a}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
                    bridge_a.port()
                )
                .as_bytes(),
            )
            .unwrap();
        let mut stale_ws_resp = String::new();
        stale_ws.read_to_string(&mut stale_ws_resp).unwrap();
        assert!(stale_ws_resp.starts_with("HTTP/1.1 403 "), "{stale_ws_resp}");

        drop(bridge_a);
        drop(bridge_b);
        stop.store(true, Ordering::Release);
        server.join().unwrap();

        assert!(
            upstream_cookies.lock().unwrap().is_empty(),
            "bridge session cookies must never leak to upstream API"
        );
    }

    #[test]
    fn window_bridge_tunnels_verified_https_websocket_and_polls_static_readiness() {
        let _lock = TEST_AUTH_ENV_LOCK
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
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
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
        assert!(
            flaky_bridge.verify_static_root_ready(Duration::from_secs(5)),
            "verify_static_root_ready must poll until static root returns 200"
        );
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
        assert!(
            ProcessCommand::new("openssl")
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
                .is_ok_and(|s| s.success()),
            "openssl must generate ephemeral test CA certificate"
        );
        assert!(
            ProcessCommand::new("openssl")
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
                .is_ok_and(|s| s.success()),
            "openssl must generate ephemeral test leaf CSR"
        );
        std::fs::write(
            &leaf_ext_path,
            "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\nsubjectAltName=IP:127.0.0.1\n",
        )
        .unwrap();
        assert!(
            ProcessCommand::new("openssl")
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
                .is_ok_and(|s| s.success()),
            "openssl must sign leaf certificate with test CA"
        );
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
                                        if let Some(pos) = raw
                                            .windows(4)
                                            .position(|w| w == b"\r\n\r\n")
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
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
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

        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let root_resp = http.get(tls_bridge.web_url()).send().unwrap();
        assert_eq!(root_resp.status().as_u16(), 200);
        let cookie_pair = root_resp
            .headers()
            .get(reqwest::header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .trim()
            .to_string();

        // Real bidirectional WebSocket relay over verified TLS!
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
            assert!(n > 0, "TLS bridge closed before 101");
            ws_head.push_str(&line);
            if ws_head.ends_with("\r\n\r\n") {
                break;
            }
        }
        assert!(
            ws_head.starts_with("HTTP/1.1 101 "),
            "expected 101 Switching Protocols over verified TLS, got: {ws_head}"
        );
        ws_reader.get_mut().write_all(b"tls-ws-ping").unwrap();
        ws_reader.get_mut().flush().unwrap();
        let mut pong = [0u8; 11];
        ws_reader.read_exact(&mut pong).unwrap();
        assert_eq!(&pong, b"tls-ws-pong");
        assert!(tls_seen_auth.load(Ordering::Acquire));

        // Removing trusted test CA must fail TLS verification with 502 and NEVER transmit Bearer!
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
        assert!(
            untrusted_resp.starts_with("HTTP/1.1 502 "),
            "untrusted TLS cert must be rejected with 502: {untrusted_resp}"
        );
        assert!(
            !tls_seen_auth.load(Ordering::Acquire),
            "untrusted TLS server MUST NEVER receive Bearer token"
        );

        drop(tls_bridge);
        tls_stop.store(true, Ordering::Release);
        tls_server.join().unwrap();
    }
}
