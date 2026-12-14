//! Schemas for server-side `.fms` project I/O (`/v2/persistence/projects/*`)
//! and streaming session archive upload (`/v2/persistence/imports/upload`).

use std::collections::BTreeMap;

use fullmag_session::SessionInspection;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::schemas::projects::ProjectMigrationResource;

/// Request body for `POST /v2/persistence/projects/open-path`.
///
/// Exactly one of `path` or `workspace_item_id` must be supplied.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub(crate) struct ServerProjectOpenPathRequest {
    /// Server-side path to a `.fms` project file within `DataRootPolicy`.
    #[serde(default)]
    pub path: Option<String>,
    /// Workspace database item id (decimal string) referring to a registered project.
    #[serde(default)]
    pub workspace_item_id: Option<String>,
    /// When `true`, include base64-encoded archive bytes (capped at `PROJECT_ARCHIVE_MAX_BYTES`).
    /// Defaults to `false` so thin remote clients never pull large archives into browser RAM.
    #[serde(default)]
    pub include_archive_base64: bool,
}

/// Access mode reported on an opened server-side project document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ServerProjectDocumentMode {
    ReadWrite,
    ReadOnly,
}

/// Response resource for `POST /v2/persistence/projects/open-path` and
/// `POST /v2/persistence/projects/upload` (when `open = true`).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ServerProjectDocumentResource {
    pub project_id: String,
    pub name: String,
    pub schema_version: String,
    pub revision: u64,
    #[schema(required = true, nullable = true)]
    pub persisted_revision: Option<u64>,
    pub dirty: bool,
    pub mode: ServerProjectDocumentMode,
    #[schema(required = true, nullable = true)]
    pub read_only_reason: Option<String>,
    #[schema(required = true, nullable = true)]
    pub source_hash: Option<String>,
    pub size_bytes: u64,
    /// Canonical server path inside `DataRootPolicy`, or `null` when detached
    /// (for example, a temporary upload opened without `target_dir`).
    #[schema(required = true, nullable = true)]
    pub server_path: Option<String>,
    #[schema(required = true, nullable = true)]
    pub workspace_item_id: Option<String>,
    pub migration: ProjectMigrationResource,
    #[schema(required = true, nullable = true)]
    pub authoring_scene_document: Option<BTreeMap<String, serde_json::Value>>,
    #[schema(required = true, nullable = true)]
    pub embedded_script_source: Option<String>,
    #[schema(required = true, nullable = true)]
    pub archive_base64: Option<String>,
}

/// Request body for `POST /v2/persistence/projects/save` (in-place Save and Save As).
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub(crate) struct ProjectServerSaveRequest {
    /// Destination `.fms` path inside `DataRootPolicy`.
    pub target_path: String,
    /// Optional existing `.fms` source path inside `DataRootPolicy` whose embedded
    /// assets, opaque documents, provenance, thumbnail, and immutable `script.py`
    /// are merged into the saved archive when `archive_base64` is omitted.
    #[serde(default)]
    pub source_path: Option<String>,
    /// Optional full base64-encoded `.fms` archive payload for legacy/detached clients.
    #[serde(default)]
    pub archive_base64: Option<String>,
    /// Optional updated project display name.
    #[serde(default)]
    pub name: Option<String>,
    /// Expected project identity for optimistic concurrency checks.
    #[serde(default)]
    pub expected_project_id: Option<String>,
    /// Expected persisted definition revision for optimistic concurrency checks.
    #[serde(default)]
    pub expected_revision: Option<u64>,
    /// Optional updated `scene.v2` document to apply before committing.
    #[serde(default)]
    pub scene_document: Option<BTreeMap<String, serde_json::Value>>,
    /// Optional applied working Python script (`project/source.py`) while leaving
    /// archival `project/source/script.py` immutable (ADR 0091 R3).
    #[serde(default)]
    pub applied_source: Option<String>,
    /// `false` for in-place Save, `true` for Save As.
    #[serde(default)]
    pub save_as: bool,
    /// Explicit consent to overwrite an existing target file on Save As.
    #[serde(default)]
    pub overwrite: bool,
    /// Explicit confirmation to replace an existing writable project with a different
    /// `project_id` on Save As. Never bypasses symlink, read-only, or non-project guards.
    #[serde(default)]
    pub force_replace_different_project: bool,
    /// Optional client idempotency / intent identifier.
    #[serde(default)]
    pub client_intent_id: Option<String>,
}

/// Filesystem durability receipt for server-side `.fms` commits.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectServerSaveDurabilityResource {
    pub kind: String,
    pub data_file_synced: bool,
    pub parent_directory_synced: bool,
    pub power_loss_qualified: bool,
}

/// Response resource for `POST /v2/persistence/projects/save` and
/// `POST /v2/persistence/projects/record-outcome`.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectServerSaveResource {
    pub project_id: String,
    #[schema(required = true, nullable = true)]
    pub previous_project_id: Option<String>,
    pub revision: u64,
    pub server_path: String,
    #[schema(required = true, nullable = true)]
    pub workspace_item_id: Option<String>,
    #[schema(required = true, nullable = true)]
    pub source_hash: Option<String>,
    pub size_bytes: u64,
    pub save_as: bool,
    pub durability: ProjectServerSaveDurabilityResource,
}

/// Optional PNG preview thumbnail recorded alongside a finished run outcome.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub(crate) struct ProjectOutcomePreviewInput {
    /// Base64-encoded PNG bytes (must carry PNG signature and fit within 256 KiB).
    pub png_base64: String,
    /// Colouring convention declared in `fullmag_workspace_inspect::provenance::PREVIEW_COLOURINGS`.
    pub colouring: String,
}

/// Request body for `POST /v2/persistence/projects/record-outcome`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub(crate) struct ProjectServerRecordOutcomeRequest {
    /// Server-side path to the `.fms` project file inside `DataRootPolicy`.
    pub path: String,
    #[serde(default)]
    pub expected_project_id: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<u64>,
    /// Run record payload (`run_id`, `started_at`, `status`, ...).
    #[serde(alias = "run")]
    pub run_entry: serde_json::Value,
    /// Optional PNG preview thumbnail and colour mapping.
    #[serde(default)]
    pub preview: Option<ProjectOutcomePreviewInput>,
}

/// Structured HTTP `422` payload returned when a pure session archive
/// (`manifest/session.json` without `manifest/project.json` or `manifest/workspace.json`)
/// is submitted to a project-open or project-upload endpoint.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct SessionArchiveRequiresImportErrorResource {
    pub code: String,
    pub error: String,
    pub message: String,
    pub archive_kind: String,
    #[schema(required = true, nullable = true)]
    pub staged_import_token: Option<String>,
    #[schema(required = true, nullable = true)]
    pub server_path: Option<String>,
}

/// Query parameters for `GET /v2/persistence/projects/download`.
///
/// Exactly one of `path` or `workspace_item_id` must be supplied.
#[derive(Debug, Clone, Deserialize, IntoParams, ToSchema)]
pub(crate) struct ServerProjectDownloadQuery {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub workspace_item_id: Option<String>,
}

/// Response resource for `POST /v2/persistence/projects/upload`.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ServerProjectUploadResponse {
    /// Canonical path inside `DataRootPolicy` when `target_dir` was provided, or
    /// `null` for a temporary detached upload.
    #[schema(required = true, nullable = true)]
    pub server_path: Option<String>,
    pub name: String,
    pub size_bytes: u64,
    pub sha256: String,
    #[schema(required = true, nullable = true)]
    pub renamed_from: Option<String>,
    #[schema(required = true, nullable = true)]
    pub workspace_item_id: Option<String>,
    #[schema(required = true, nullable = true)]
    pub project: Option<ServerProjectDocumentResource>,
}

/// Response resource for `POST /v2/persistence/imports/upload`.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct StagedSessionImportUploadResponse {
    /// Opaque one-time token referencing `<state_root>/tmp/staged-imports/<token>.fms`.
    pub staged_import_token: String,
    pub name: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub inspection: SessionInspection,
}
