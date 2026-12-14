//! OpenAPI v2 schemas for server deployment mode discovery (`public-context` and `runtime-context`).

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

pub use crate::server_mode::ServerDeploymentMode;

/// Minimal unauthenticated bootstrap metadata (`GET /v2/platform/public-context`).
/// Intentionally omits hostnames, filesystem paths, and internal topology details.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct PublicRuntimeContextResource {
    pub schema_version: String,
    pub server_mode: ServerDeploymentMode,
    pub auth_required: bool,
    pub static_ui_enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct RuntimeContextCapabilities {
    pub server_file_browser: bool,
    pub server_project_io: bool,
    pub session_files: bool,
    pub multipart_upload: bool,
    pub streaming_download: bool,
}

/// Authenticated full runtime environment discovery (`GET /v2/platform/runtime-context`).
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct RuntimeContextResource {
    pub schema_version: String,
    pub server_mode: ServerDeploymentMode,
    pub hostname: String,
    pub platform_os: String,
    pub path_separator: String,
    pub data_root: String,
    pub extra_data_roots: Vec<String>,
    pub browse_root_locked: bool,
    pub max_upload_bytes: u64,
    pub max_text_read_bytes: u64,
    pub static_ui_enabled: bool,
    pub auth_required: bool,
    pub capabilities: RuntimeContextCapabilities,
}
