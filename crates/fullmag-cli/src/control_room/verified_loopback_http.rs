//! CLI wrapper over `fullmag_runtime_control::verified_loopback_http` that
//! integrates the CLI's pinned API auth target and test HTTPS trust anchor.

use anyhow::{bail, Context, Result};
use std::io::Read;
use std::sync::OnceLock;
use std::time::Duration;

pub(crate) use fullmag_runtime_control::verified_loopback_http::{
    optional_single_header, shared_verified_loopback_http_client,
    validate_non_followed_redirect_status, VerifiedApiResponse, VerifiedLoopbackHttpClient,
    DEFAULT_MAX_API_RESPONSE_BYTES,
};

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
