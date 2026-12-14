//! OpenAPI v2 schemas for the unified server filesystem API (`/v2/fs/*`)
//! and workspace text content readback.

use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServerFsEntryKind {
    Dir,
    RunDir,
    Zarr,
    Project,
    Script,
    Mesh,
    FieldState,
    Hdf5,
    Csv,
    File,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServerFsRootKind {
    CurrentSession,
    DataRoot,
    ExtraDataRoot,
    WorkspaceRoot,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ServerFsRootResource {
    pub id: String,
    pub label: String,
    pub path: String,
    pub kind: ServerFsRootKind,
    pub writable: bool,
}

#[derive(Clone, Debug, Default, Deserialize, IntoParams)]
pub struct ServerFsRootsQuery {
    /// Optional explicit session ID to expose its `session_dir` as the `Current Session` shortcut.
    pub session_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ServerFsRootsResponse {
    pub roots: Vec<ServerFsRootResource>,
    pub browse_root_locked: bool,
    pub default_path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ServerFsEntryResource {
    pub name: String,
    pub path: String,
    pub kind: ServerFsEntryKind,
    pub size_bytes: Option<u64>,
    pub modified_unix_ms: Option<u64>,
    pub readable: bool,
    pub writable: bool,
}

#[derive(Clone, Debug, Default, Deserialize, IntoParams)]
pub struct ServerFsBrowseQuery {
    /// Absolute server directory path (defaults to `data_root` when omitted).
    pub path: Option<String>,
    /// Include dot-prefixed hidden files and folders (default: false).
    pub include_hidden: Option<bool>,
    /// Optional comma-separated list of file extensions to retain (e.g. `.fms,.py`). Directories are always retained.
    pub filter_ext: Option<String>,
    /// Optional explicit session ID so its `session_dir` is included in path authorization.
    pub session_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ServerFsBrowseResponse {
    pub current_path: String,
    pub parent_path: Option<String>,
    pub root_id: String,
    pub browse_root_locked: bool,
    pub truncated: bool,
    pub entries: Vec<ServerFsEntryResource>,
}

#[derive(Clone, Debug, Deserialize, ToSchema)]
pub struct ServerFsMkdirRequest {
    pub parent_path: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, ToSchema)]
pub struct ServerFsRenameRequest {
    pub path: String,
    pub new_name: String,
}

#[derive(Clone, Debug, Deserialize, IntoParams)]
pub struct ServerFsDeleteQuery {
    pub path: String,
    #[serde(default)]
    pub recursive: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ServerFsDeleteResponse {
    pub deleted_path: String,
    pub was_dir: bool,
}

#[derive(Clone, Debug, Deserialize, IntoParams)]
pub struct ServerFsReadQuery {
    pub path: String,
    pub max_bytes: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ServerFsReadResponse {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub content: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize, IntoParams)]
pub struct ServerFsDownloadQuery {
    pub path: String,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum UploadConflictPolicy {
    #[default]
    Fail,
    Overwrite,
    AutoRename,
}

impl UploadConflictPolicy {
    pub fn parse_str(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "fail" | "reject" => Ok(Self::Fail),
            "overwrite" => Ok(Self::Overwrite),
            "auto_rename" | "auto-rename" => Ok(Self::AutoRename),
            other => Err(format!(
                "invalid conflict_policy '{other}'; expected fail, reject, overwrite, or auto_rename"
            )),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ServerFsUploadedFileResource {
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub kind: ServerFsEntryKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ServerFsUploadResponse {
    pub target_dir: String,
    pub uploaded: Vec<ServerFsUploadedFileResource>,
}

/// Bounded UTF-8 text content of a registered workspace script item (`GET /v2/workspace/items/{id}/content`).
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct WorkspaceItemContentResource {
    pub item_id: String,
    pub path: String,
    pub name: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub content: String,
    pub truncated: bool,
}
