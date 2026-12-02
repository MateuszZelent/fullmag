use axum::http::{header, HeaderName, HeaderValue, Method};
use tower_http::cors::{AllowOrigin, Any, CorsLayer};

/// Canonical CORS policy for the resource-first API surface.
pub fn cors_layer() -> CorsLayer {
    let exposed_headers = [
        HeaderName::from_static("x-api-contract-version"),
        HeaderName::from_static("x-fullmag-api-instance"),
        HeaderName::from_static("etag"),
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
        header::IF_NONE_MATCH,
        header::IF_MATCH,
        HeaderName::from_static("x-fullmag-session-scope"),
        HeaderName::from_static("x-request-id"),
        HeaderName::from_static("x-fullmag-api-instance"),
        HeaderName::from_static("x-fullmag-operator-token"),
        HeaderName::from_static("x-fullmag-compute-operator-token"),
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
    if let Ok(raw_origins) = std::env::var("FULLMAG_CORS_ALLOW_ORIGINS") {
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

    match std::env::var("FULLMAG_API_CORS_ALLOWED_ORIGIN") {
        Ok(origin) => CorsLayer::new()
            .allow_origin(
                origin
                    .parse::<HeaderValue>()
                    .expect("FULLMAG_API_CORS_ALLOWED_ORIGIN must be a valid origin"),
            )
            .allow_methods(explicit_methods)
            .allow_headers(explicit_headers)
            .allow_credentials(true)
            .expose_headers(exposed_headers),
        Err(std::env::VarError::NotPresent) => CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(explicit_methods)
            .allow_headers(explicit_headers)
            .expose_headers(exposed_headers),
        Err(error) => panic!("reading FULLMAG_API_CORS_ALLOWED_ORIGIN failed: {error}"),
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
    async fn default_cors_preflight_explicitly_allows_authorization_and_operator_token_headers() {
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
                        "authorization, x-fullmag-operator-token, content-type",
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
            "x-fullmag-operator-token",
            "x-fullmag-session-scope",
            "x-request-id",
            "x-fullmag-api-instance",
            "content-type",
        ] {
            assert!(
                allowed_set.contains(required),
                "CORS Access-Control-Allow-Headers missing {required}: {allow_headers}"
            );
        }
    }
}
