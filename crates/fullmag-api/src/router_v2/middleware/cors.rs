use axum::http::{header, HeaderName, HeaderValue, Method};
use tower_http::cors::{AllowOrigin, Any, CorsLayer};

use crate::server_mode::ServerDeploymentMode;

/// Canonical CORS policy for the resource-first API surface (defaults to `Local` mode).
pub fn cors_layer() -> CorsLayer {
    cors_layer_for_mode(ServerDeploymentMode::Local)
}

/// Canonical CORS policy respecting `ServerDeploymentMode`: in `remote` and `remote-controlled`
/// modes, omits the `AllowOrigin::Any` fallback when no explicit origins are configured
/// (strict same-origin, fail-closed against CSRF behind OAuth proxies).
pub fn cors_layer_for_mode(server_mode: ServerDeploymentMode) -> CorsLayer {
    let allow_origins = std::env::var("FULLMAG_CORS_ALLOW_ORIGINS").ok();
    let legacy_origin = match std::env::var("FULLMAG_API_CORS_ALLOWED_ORIGIN") {
        Ok(origin) => Some(origin),
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => panic!("reading FULLMAG_API_CORS_ALLOWED_ORIGIN failed: {error}"),
    };
    build_cors_layer(server_mode, allow_origins.as_deref(), legacy_origin.as_deref())
}

pub(crate) fn cors_layer_with_origins(
    allow_origins: Option<&str>,
    legacy_origin: Option<&str>,
) -> CorsLayer {
    build_cors_layer(ServerDeploymentMode::Local, allow_origins, legacy_origin)
}

pub fn build_cors_layer(
    server_mode: ServerDeploymentMode,
    allow_origins: Option<&str>,
    legacy_origin: Option<&str>,
) -> CorsLayer {
    let exposed_headers = [
        HeaderName::from_static("x-api-contract-version"),
        HeaderName::from_static("x-fullmag-api-instance"),
        HeaderName::from_static("etag"),
        HeaderName::from_static("preference-applied"),
        HeaderName::from_static("content-range"),
        HeaderName::from_static("x-request-id"),
        HeaderName::from_static("x-fullmag-artifact-generation-id"),
        HeaderName::from_static("x-fullmag-carrier-digest"),
        HeaderName::from_static("x-fullmag-carrier-id"),
        HeaderName::from_static("x-fullmag-carrier-revision"),
        HeaderName::from_static("x-fullmag-component"),
        HeaderName::from_static("x-fullmag-coordinate-frame"),
        HeaderName::from_static("x-fullmag-coordinate-unit"),
        HeaderName::from_static("x-fullmag-domain-generation-id"),
        HeaderName::from_static("x-fullmag-encoding"),
        HeaderName::from_static("x-fullmag-field-generation"),
        HeaderName::from_static("x-fullmag-field-generation-id"),
        HeaderName::from_static("x-fullmag-field-indexing"),
        HeaderName::from_static("x-fullmag-field-revision"),
        HeaderName::from_static("x-fullmag-grid-fingerprint"),
        HeaderName::from_static("x-fullmag-image-height"),
        HeaderName::from_static("x-fullmag-image-width"),
        HeaderName::from_static("x-fullmag-layout-revision"),
        HeaderName::from_static("x-fullmag-mask-hash"),
        HeaderName::from_static("x-fullmag-mask-sha256"),
        HeaderName::from_static("x-fullmag-matrix-hash"),
        HeaderName::from_static("x-fullmag-mesh-certificate-fingerprint"),
        HeaderName::from_static("x-fullmag-mesh-generation-id"),
        HeaderName::from_static("x-fullmag-mesh-topology-fingerprint"),
        HeaderName::from_static("x-fullmag-mesh-topology-hash"),
        HeaderName::from_static("x-fullmag-n-comp"),
        HeaderName::from_static("x-fullmag-node-index-count"),
        HeaderName::from_static("x-fullmag-observation-frame-id"),
        HeaderName::from_static("x-fullmag-payload-state"),
        HeaderName::from_static("x-fullmag-periodic-pairs-format"),
        HeaderName::from_static("x-fullmag-periodic-pairs-revision"),
        HeaderName::from_static("x-fullmag-planar-identity"),
        HeaderName::from_static("x-fullmag-point-count"),
        HeaderName::from_static("x-fullmag-quantity-id"),
        HeaderName::from_static("x-fullmag-region-membership-fingerprint"),
        HeaderName::from_static("x-fullmag-region-membership-revision"),
        HeaderName::from_static("x-fullmag-renderer"),
        HeaderName::from_static("x-fullmag-resource-key"),
        HeaderName::from_static("x-fullmag-sampling-method"),
        HeaderName::from_static("x-fullmag-saved-support-sha256"),
        HeaderName::from_static("x-fullmag-scope-id"),
        HeaderName::from_static("x-fullmag-scope-kind"),
        HeaderName::from_static("x-fullmag-session-scope"),
        HeaderName::from_static("x-fullmag-snapshot-id"),
        HeaderName::from_static("x-fullmag-source-id"),
        HeaderName::from_static("x-fullmag-source-kind"),
        HeaderName::from_static("x-fullmag-source-revision"),
        HeaderName::from_static("x-fullmag-source-state-revision"),
        HeaderName::from_static("x-fullmag-table-rows-format"),
        HeaderName::from_static("x-fullmag-table-series"),
        HeaderName::from_static("x-fullmag-topology-fingerprint"),
        HeaderName::from_static("x-fullmag-value-count"),
    ];

    let explicit_headers = [
        header::AUTHORIZATION,
        header::CONTENT_TYPE,
        header::ACCEPT,
        HeaderName::from_static("prefer"),
        header::IF_NONE_MATCH,
        header::IF_MATCH,
        HeaderName::from_static("idempotency-key"),
        HeaderName::from_static("x-api-contract-version"),
        HeaderName::from_static("x-fullmag-session-scope"),
        HeaderName::from_static("x-fullmag-empty-texture-scope"),
        HeaderName::from_static("x-request-id"),
        HeaderName::from_static("x-fullmag-api-instance"),
        HeaderName::from_static("x-fullmag-operator-token"),
        HeaderName::from_static("x-fullmag-compute-operator-token"),
        HeaderName::from_static("x-fullmag-microlab-session"),
        HeaderName::from_static("x-fullmag-expected-observation-frame-id"),
        HeaderName::from_static("x-fullmag-expected-field-generation-id"),
        HeaderName::from_static("x-fullmag-expected-domain-generation-id"),
    ];

    let explicit_methods = [
        Method::GET,
        Method::POST,
        Method::PUT,
        Method::PATCH,
        Method::DELETE,
        Method::OPTIONS,
        Method::HEAD,
    ];

    // Prefer comma-separated `FULLMAG_CORS_ALLOW_ORIGINS` (with credentials), then
    // legacy single-origin `FULLMAG_API_CORS_ALLOWED_ORIGIN`.
    if let Some(raw_origins) = allow_origins {
        let origins: Vec<HeaderValue> = raw_origins
            .split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                entry
                    .parse::<HeaderValue>()
                    .expect("FULLMAG_CORS_ALLOW_ORIGINS entries must be valid origins")
            })
            .collect();
        if !origins.is_empty() {
            return CorsLayer::new()
                .allow_origin(AllowOrigin::list(origins))
                .allow_methods(explicit_methods)
                .allow_headers(explicit_headers)
                .allow_credentials(true)
                .expose_headers(exposed_headers);
        }
    }

    match legacy_origin {
        Some(origin) => CorsLayer::new()
            .allow_origin(
                origin
                    .parse::<HeaderValue>()
                    .expect("FULLMAG_API_CORS_ALLOWED_ORIGIN must be a valid origin"),
            )
            .allow_methods(explicit_methods)
            .allow_headers(explicit_headers)
            .allow_credentials(true)
            .expose_headers(exposed_headers),
        None if server_mode.is_remote() => CorsLayer::new()
            .allow_origin(AllowOrigin::list(std::iter::empty::<HeaderValue>()))
            .allow_methods(explicit_methods)
            .allow_headers(explicit_headers)
            .expose_headers(exposed_headers),
        None => CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(explicit_methods)
            .allow_headers(explicit_headers)
            .expose_headers(exposed_headers),
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    #[tokio::test]
    async fn live_view_continuity_browser_clients_can_read_the_table_series_identity_header() {
        let origin = std::env::var("FULLMAG_API_CORS_ALLOWED_ORIGIN")
            .unwrap_or_else(|_| "http://localhost:3197".into());
        let response = Router::new()
            .route("/rows.bin", get(|| async { "ok" }))
            .layer(super::cors_layer())
            .oneshot(
                Request::builder()
                    .uri("/rows.bin")
                    .header(header::ORIGIN, origin)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let exposed = response.headers()[header::ACCESS_CONTROL_EXPOSE_HEADERS]
            .to_str()
            .unwrap()
            .to_ascii_lowercase();
        let exposed_set: std::collections::HashSet<&str> =
            exposed.split(',').map(str::trim).collect();
        for required in [
            "x-api-contract-version",
            "x-fullmag-api-instance",
            "x-request-id",
            "x-fullmag-session-scope",
            "x-fullmag-planar-identity",
            "x-fullmag-coordinate-frame",
            "x-fullmag-table-series",
        ] {
            assert!(
                exposed_set.contains(required),
                "CORS Access-Control-Expose-Headers missing {required}: {exposed}"
            );
        }
    }

    #[tokio::test]
    async fn default_cors_preflight_explicitly_allows_authentication_and_operator_headers() {
        let response = Router::new()
            .route("/v2/sessions", get(|| async { "ok" }))
            .layer(super::cors_layer())
            .oneshot(
                Request::builder()
                    .method("OPTIONS")
                    .uri("/v2/sessions")
                    .header(header::ORIGIN, "http://localhost:3197")
                    .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                    .header(
                        header::ACCESS_CONTROL_REQUEST_HEADERS,
                        "authorization, x-fullmag-operator-token, x-fullmag-microlab-session, content-type",
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let allow_headers = response
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
            .expect("CORS preflight must return Access-Control-Allow-Headers")
            .to_str()
            .unwrap()
            .to_ascii_lowercase();
        assert_ne!(
            allow_headers.trim(),
            "*",
            "Access-Control-Allow-Headers must list explicit headers (not wildcard '*') so Fetch permits Authorization"
        );
        let allowed_set: std::collections::HashSet<&str> =
            allow_headers.split(',').map(str::trim).collect();
        for required in [
            "authorization",
            "idempotency-key",
            "if-none-match",
            "accept",
            "prefer",
            "x-fullmag-operator-token",
            "x-fullmag-microlab-session",
            "x-fullmag-session-scope",
            "x-fullmag-empty-texture-scope",
            "x-request-id",
            "x-fullmag-api-instance",
            "content-type",
        ] {
            assert!(
                allowed_set.contains(required),
                "CORS Access-Control-Allow-Headers missing {required}: {allow_headers}"
            );
        }
        assert!(
            !allowed_set.contains("x-fullmag-authoring-pin"),
            "CORS Access-Control-Allow-Headers must NEVER expose local sidecar x-fullmag-authoring-pin: {allow_headers}"
        );
    }

    #[tokio::test]
    async fn configured_and_default_cors_branches_allow_idempotency_key_and_exclude_authoring_pin() {
        let cases = [
            (
                "FULLMAG_CORS_ALLOW_ORIGINS",
                super::cors_layer_with_origins(Some("https://remote-ui.example,https://alt.example"), None),
            ),
            (
                "FULLMAG_API_CORS_ALLOWED_ORIGIN",
                super::cors_layer_with_origins(None, Some("https://remote-ui.example")),
            ),
            (
                "default_any_origin",
                super::cors_layer_with_origins(None, None),
            ),
        ];

        for (label, layer) in cases {
            let response = Router::new()
                .route("/v2/sessions/s1/simulation/commands", get(|| async { "ok" }))
                .layer(layer)
                .oneshot(
                    Request::builder()
                        .method("OPTIONS")
                        .uri("/v2/sessions/s1/simulation/commands")
                        .header(header::ORIGIN, "https://remote-ui.example")
                        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                        .header(
                            header::ACCESS_CONTROL_REQUEST_HEADERS,
                            "authorization, content-type, idempotency-key, x-fullmag-session-scope, x-fullmag-api-instance",
                        )
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::OK, "preflight failed for {label}");
            let allow_headers = response
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
                .unwrap_or_else(|| panic!("missing Access-Control-Allow-Headers for {label}"))
                .to_str()
                .unwrap()
                .to_ascii_lowercase();
            let allowed_set: std::collections::HashSet<&str> =
                allow_headers.split(',').map(str::trim).collect();
            for required in [
                "idempotency-key",
                "if-none-match",
                "authorization",
                "content-type",
                "accept",
                "x-request-id",
                "x-fullmag-session-scope",
                "x-fullmag-api-instance",
                "x-fullmag-operator-token",
            ] {
                assert!(
                    allowed_set.contains(required),
                    "[{label}] CORS Access-Control-Allow-Headers missing {required}: {allow_headers}"
                );
            }
            assert!(
                !allowed_set.contains("x-fullmag-authoring-pin"),
                "[{label}] CORS must NOT allow x-fullmag-authoring-pin: {allow_headers}"
            );
        }
    }
}
