use crate::schemas::authoring::{SceneMetadataResource, SceneObjectResource};
use crate::schemas::gpu::{GpuReservationResource, GpuSelectionRequestSchema};
use crate::schemas::output_storage::OutputStorageSettingsSchema;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
#[expect(dead_code, reason = "OpenAPI describes the legal values of the existing wire string")]
pub enum ScratchSessionBackend {
    Fdm,
    Fem,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
#[expect(dead_code, reason = "OpenAPI describes the legal values of the existing wire string")]
pub enum ScratchSessionDevice {
    Auto,
    Cpu,
    Gpu,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
#[expect(dead_code, reason = "OpenAPI describes the legal values of the existing wire string")]
pub enum ScratchSessionPrecision {
    Double,
    Single,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[expect(dead_code, reason = "OpenAPI describes the legal values of the existing wire string")]
pub enum ScratchSceneSchemaVersion {
    #[serde(rename = "0.3")]
    V0_3,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateSessionRequest {
    pub name: String,
    #[schema(value_type = ScratchSessionBackend)]
    pub backend: String,
    #[schema(value_type = ScratchSessionDevice)]
    pub device: String,
    #[schema(value_type = ScratchSessionPrecision)]
    pub precision: String,
    #[serde(default)]
    pub replace_current: bool,
    /// Optional explicit session ID to replace when `replace_current` is true.
    /// Defaults to the current session when omitted.
    #[serde(default)]
    pub replace_session_id: Option<String>,
    /// Optional optimistic-concurrency epoch guard for targeted replacement.
    /// Returns `409 request_context_stale` if the target session's epoch no longer matches.
    #[serde(default)]
    pub replace_session_epoch: Option<u64>,
    /// Optional full predecessor session scope guard for targeted replacement.
    /// Accepts either the canonical Control Room scope string
    /// (`session=<enc>&epoch=<enc>&request_scope_epoch=<enc>` or
    /// `session=<enc>&request_scope_epoch=<enc>`) or a direct
    /// `<api_instance_id>:<session_epoch>` token. Returns `409 request_context_stale`
    /// if the target session's ID or current `<api_instance_id>:<session_epoch>`
    /// does not match (including across an API restart where numeric session
    /// epochs restart at 1).
    #[serde(default)]
    pub replace_session_scope: Option<String>,
    /// When true, allocate a new concurrent live session slot without evicting
    /// existing live sessions (ADR 0069 Variant 2).
    #[serde(default)]
    pub create_new_slot: bool,
    #[serde(default)]
    pub output_storage: Option<OutputStorageSettingsSchema>,
    #[serde(default)]
    pub gpu_selection: Option<GpuSelectionRequestSchema>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SessionSummaryResource {
    pub session_id: String,
    pub name: String,
    pub status: String,
    pub current: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_scope: Option<String>,
    /// True when `GET /v2/sessions/{session_id}/thumbnail` can return a 3D PNG preview.
    #[serde(default)]
    pub has_thumbnail: bool,
    /// Opaque revision tag that changes whenever the preview image or geometry changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_revision: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SessionThumbnailUploadRequest {
    /// Base64-encoded PNG image (at most 256 KiB decoded).
    pub png_base64: String,
    /// Colour mapping active in the viewport when captured (`hsl-sphere`, `mz-diverging`, `scalar-viridis`, or `none`).
    #[serde(default)]
    pub colouring: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SessionThumbnailUploadResponse {
    pub sha256: String,
    pub thumbnail_revision: String,
    pub colouring: String,
    pub bytes: u64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SessionListResource {
    pub schema_version: String,
    pub sessions: Vec<SessionSummaryResource>,
    /// Opaque incarnation of the empty workspace for portable texture analysis.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub empty_texture_workspace_scope: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SessionExecutionResource {
    #[schema(value_type = ScratchSessionBackend)]
    pub backend: String,
    #[schema(value_type = ScratchSessionDevice)]
    pub device: String,
    #[schema(value_type = ScratchSessionPrecision)]
    pub precision: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ScratchSessionStatusResource {
    pub requested_execution: SessionExecutionResource,
    pub effective_execution: SessionExecutionResource,
    #[schema(required, nullable)]
    pub fallback: Option<String>,
    /// Present on workers supporting portable FEM Relax handoffs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub portable_fem_relax_handoff_ready: Option<bool>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ScratchSceneDocumentResource {
    #[schema(value_type = ScratchSceneSchemaVersion)]
    pub schema_version: String,
    pub version: Option<String>,
    pub revision: Option<u64>,
    pub scene: Option<SceneMetadataResource>,
    pub objects: Vec<SceneObjectResource>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ScratchSessionRevisionsResource {
    pub state_version: u64,
    pub scene_revision: u64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CreateSessionResponse {
    pub session_id: String,
    pub status: ScratchSessionStatusResource,
    pub scene_document: ScratchSceneDocumentResource,
    pub revisions: ScratchSessionRevisionsResource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_reservation: Option<GpuReservationResource>,
    /// Canonical session scope of the replaced live session when
    /// `replace_current` replaced an existing live session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced_session_scope: Option<String>,
}
