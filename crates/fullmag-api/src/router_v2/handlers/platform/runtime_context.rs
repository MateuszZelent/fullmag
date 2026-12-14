//! Platform discovery endpoints:
//! - `GET /v2/platform/public-context` (unauthenticated, zero private paths)
//! - `GET /v2/platform/runtime-context` (Bearer-protected when auth is enabled)

use std::sync::Arc;

use axum::extract::State;
use axum::Json;

use crate::schemas::runtime_context::{
    PublicRuntimeContextResource, RuntimeContextCapabilities, RuntimeContextResource,
};
use crate::server_mode::ServerRuntimeConfig;
use crate::types::AppState;

const RUNTIME_CONTEXT_SCHEMA_VERSION: &str = "1.0.0";

#[utoipa::path(
    get,
    path = "/v2/platform/public-context",
    responses(
        (status = 200, description = "Minimal unauthenticated bootstrap context (server mode and auth requirement only; never exposes host paths)", body = PublicRuntimeContextResource),
    ),
    tag = "platform"
)]
pub async fn get_public_context(
    State(state): State<Arc<AppState>>,
) -> Json<PublicRuntimeContextResource> {
    Json(PublicRuntimeContextResource {
        schema_version: RUNTIME_CONTEXT_SCHEMA_VERSION.to_string(),
        server_mode: state.server_config.server_mode,
        auth_required: state.server_config.auth_required,
        static_ui_enabled: state.server_config.static_ui_enabled,
    })
}

#[utoipa::path(
    get,
    path = "/v2/platform/runtime-context",
    responses(
        (status = 200, description = "Authenticated server runtime environment, data roots, and transfer capabilities", body = RuntimeContextResource),
        (status = 401, description = "Missing or invalid Bearer token"),
    ),
    tag = "platform"
)]
pub async fn get_runtime_context(
    State(state): State<Arc<AppState>>,
) -> Json<RuntimeContextResource> {
    let policy = &state.data_root_policy;
    let config = &state.server_config;
    Json(RuntimeContextResource {
        schema_version: RUNTIME_CONTEXT_SCHEMA_VERSION.to_string(),
        server_mode: config.server_mode,
        hostname: config.hostname.clone(),
        platform_os: ServerRuntimeConfig::platform_os().to_string(),
        path_separator: ServerRuntimeConfig::path_separator().to_string(),
        data_root: policy.primary_data_root().to_string_lossy().into_owned(),
        extra_data_roots: policy
            .extra_data_roots()
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect(),
        browse_root_locked: policy.is_locked(),
        max_upload_bytes: config.max_upload_bytes,
        max_text_read_bytes: config.max_text_read_bytes,
        static_ui_enabled: config.static_ui_enabled,
        auth_required: config.auth_required,
        capabilities: RuntimeContextCapabilities {
            server_file_browser: true,
            server_project_io: true,
            session_files: true,
            multipart_upload: true,
            streaming_download: true,
        },
    })
}
