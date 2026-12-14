//! OpenAPI v2 schemas for per-session file management (`/v2/sessions/current/files/*`
//! and `/v2/sessions/{session_id}/files/*`).

use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::schemas::server_fs::ServerFsEntryKind;

#[derive(Clone, Debug, Default, Deserialize, IntoParams)]
pub struct DeleteSessionQuery {
    /// When `true`, also removes this session's dedicated `<session_dir>` under `session_files_root`
    /// (never removes user source script directories). Defaults to `false`.
    #[serde(default)]
    pub purge_files: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, IntoParams)]
pub struct SessionFilesListQuery {
    /// Relative subdirectory inside `<session_dir>` (omit or `.` for session root).
    pub path: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SessionFileEntryResource {
    pub name: String,
    pub relative_path: String,
    pub absolute_path: String,
    pub kind: ServerFsEntryKind,
    pub size_bytes: Option<u64>,
    pub modified_unix_ms: Option<u64>,
    pub readable: bool,
    pub writable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SessionFileListResource {
    pub session_id: String,
    pub session_dir: String,
    pub current_rel_path: String,
    pub parent_rel_path: Option<String>,
    pub entries: Vec<SessionFileEntryResource>,
    pub total_bytes: u64,
    pub max_upload_bytes: u64,
    pub session_files_revision: u64,
}

#[derive(Clone, Debug, Deserialize, ToSchema)]
pub struct SessionFileMkdirRequest {
    /// Relative path inside `<session_dir>` (supports nested segments such as `inputs/meshes`).
    pub path: String,
}

#[derive(Clone, Debug, Deserialize, ToSchema)]
pub struct SessionFileRenameRequest {
    pub from_path: String,
    pub to_path: String,
}

#[derive(Clone, Debug, Deserialize, IntoParams)]
pub struct SessionFileDeleteQuery {
    pub path: String,
    #[serde(default)]
    pub recursive: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SessionFileDeleteResponse {
    pub deleted_rel_path: String,
    pub was_dir: bool,
    pub session_files_revision: u64,
}

#[derive(Clone, Debug, Deserialize, IntoParams)]
pub struct SessionFilePathQuery {
    pub path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SessionFileReadResponse {
    pub relative_path: String,
    pub absolute_path: String,
    pub name: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub content: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SessionUploadedFileResource {
    pub relative_path: String,
    pub absolute_path: String,
    pub name: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub kind: ServerFsEntryKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
    pub invalidated_bound_script: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SessionFileUploadResponse {
    pub session_id: String,
    pub session_dir: String,
    pub uploaded: Vec<SessionUploadedFileResource>,
    pub session_files_revision: u64,
}

#[derive(Clone, Debug, Deserialize, ToSchema)]
pub struct SessionAssetImportFromSessionRequest {
    pub relative_path: String,
    #[serde(default)]
    pub target_realization: Option<String>,
    #[serde(default)]
    pub limit_consent: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SessionAssetImportFromSessionResponse {
    pub relative_path: String,
    pub absolute_path: String,
    pub name: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub format: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub triangle_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds_min: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds_max: Option<[f64; 3]>,
}
