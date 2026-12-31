//! Bidirectional Python script authoring endpoints and DSL schema catalog (ADR 0091).

pub(crate) mod diff;
pub(crate) mod disk;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use fullmag_authoring::SceneDocument;
use fullmag_script_cst::{
    analyze_script_with_path, compute_surgical_patch_with_schema, join_provenance_for_file,
    ByteRange, ConstEditStrategy, DslSchema, NoopFragmentProvider, PatchMode, ScenePatchOp,
    ScriptAnalysis, ScriptEntityBinding, SurgicalPatchResult,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

use crate::error::ApiError;
use crate::router_v2::handlers::shared::{
    conditional_preencoded_json_response, stable_strong_etag,
};
use crate::router_v2::middleware::compute_operator_auth;
use crate::router_v2::middleware::session_scope;
use crate::schemas::status::ScriptAuthoringCapabilityMap;
use crate::types::{
    AppState, AppliedScriptSnapshot, DiskWritePolicy, PairedScriptRestoreSnapshot,
    SessionStateResponse, SCENE_HISTORY_CAPACITY,
};

/// Maximum UTF-8 byte length accepted for script authoring buffers (1 MiB).
pub(crate) const MAX_SCRIPT_SOURCE_BYTES: usize = 1024 * 1024;
/// Maximum HTTP request body limit for script analyze/patch/apply/save routes (2 MiB).
pub(crate) const MAX_SCRIPT_REQUEST_BYTES: usize = 2 * 1024 * 1024;
/// Maximum HTTP request body limit for atomic paired script restore (8 MiB, carries SceneDocument).
pub(crate) const MAX_SCRIPT_RESTORE_REQUEST_BYTES: usize = 8 * 1024 * 1024;

/// Optional authoring capability header accepted alongside `Authorization: Bearer`
/// when `AppState::script_authoring_pin` (`FULLMAG_SCRIPT_AUTHORING_PIN`) or
/// `AppState::local_compute_operator_token` (Tauri session pin) is configured.
pub(crate) const AUTHORING_PIN_HEADER: &str = "x-fullmag-authoring-pin";

/// Embedded single-source DSL schema artifact generated from `packages/fullmag-py`
/// and `public_docs/site/python-api/**/*.source-map.json`, enriched at runtime with
/// the canonical `fullmag_quantities::quantity_catalog()`.
pub(crate) const EMBEDDED_DSL_SCHEMA_V1_JSON: &str = include_str!(
    "../../../../../../packages/fullmag-py/src/fullmag/runtime/dsl_schema.v1.json"
);

/// Process-lifetime cache of the quantity-enriched `dsl_schema.v1` catalog,
/// its finalized JSON payload bytes, and the strong HTTP `ETag` derived from
/// those final enriched bytes.
pub(crate) struct CachedDslSchema {
    pub schema: DslSchema,
    pub json_bytes: Vec<u8>,
    pub etag: String,
}

static CACHED_DSL_SCHEMA: OnceLock<Result<CachedDslSchema, String>> = OnceLock::new();

pub(crate) fn cached_enriched_dsl_schema() -> Result<&'static CachedDslSchema, ApiError> {
    let cached =
        CACHED_DSL_SCHEMA.get_or_init(|| build_cached_dsl_schema(EMBEDDED_DSL_SCHEMA_V1_JSON));
    cached
        .as_ref()
        .map_err(|message| ApiError::internal(message.clone()))
}

fn build_cached_dsl_schema(raw_json: &str) -> Result<CachedDslSchema, String> {
    let mut schema = DslSchema::from_json_str_enriched(raw_json)
        .map_err(|error| format!("failed to parse embedded dsl_schema.v1.json: {error}"))?;

    // Compute `schema_sha256` from the POST-enrichment payload (with canonical
    // `fullmag_quantities::quantity_catalog()` merged), never reusing Python's
    // pre-enrichment hash where `quantities` is empty.
    schema.schema_sha256.clear();
    let content_bytes = serde_json::to_vec(&schema).map_err(|error| {
        format!("failed to serialize enriched dsl_schema.v1 for hashing: {error}")
    })?;
    schema.schema_sha256 = crate::script::sha256_hex(&content_bytes);

    // Serialize the final HTTP JSON payload bytes and derive the HTTP `ETag`
    // directly from those exact bytes so any change to either Python DSL metadata
    // or Rust `quantity_catalog()` invalidates browser caches immediately.
    let json_bytes = serde_json::to_vec(&schema)
        .map_err(|error| format!("failed to serialize final enriched dsl_schema.v1: {error}"))?;
    let payload_sha256 = crate::script::sha256_hex(&json_bytes);
    let etag = stable_strong_etag(&payload_sha256);

    Ok(CachedDslSchema {
        schema,
        json_bytes,
        etag,
    })
}

pub(crate) fn script_authoring_capabilities() -> ScriptAuthoringCapabilityMap {
    ScriptAuthoringCapabilityMap {
        dsl_schema_version: "dsl_schema.v1".to_string(),
        surgical_sync: true,
        scene_history_capacity: SCENE_HISTORY_CAPACITY,
    }
}

// ─── Request & Response DTOs ────────────────────────────────────────────────

fn default_base_scope() -> String {
    "base".to_string()
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ScriptAnalyzeRequest {
    pub source: String,
    #[serde(default)]
    pub cursor_byte: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScriptAnalyzeResponse {
    pub analysis: ScriptAnalysis,
    pub script_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_revision: Option<u64>,
    pub source_sha256: String,
    pub matches_applied: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProposedTargetPath {
    #[serde(default = "default_base_scope")]
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<String>,
    pub field_path: String,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DeleteEntityPreviewRequest {
    pub entity_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_var: Option<String>,
    #[serde(default)]
    pub region_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ScriptPatchRequest {
    /// Script text to patch; defaults to server-owned `S2_applied` (or disk script).
    #[serde(default)]
    pub source: Option<String>,
    /// `"preview"` (default) or `"rebase_check"`.
    #[serde(default)]
    pub mode: PatchMode,
    /// Explicit surgical patch operations (highest priority when non-empty).
    #[serde(default)]
    pub ops: Vec<ScenePatchOp>,
    /// Target `SceneDocument` revision looked up in the session's 32-rev ring buffer.
    #[serde(default)]
    pub target_scene_revision: Option<u64>,
    /// Base `SceneDocument` revision for ring-buffer diff (defaults to `applied.scene_revision`).
    #[serde(default)]
    pub base_scene_revision: Option<u64>,
    /// Optional proposed target `SceneDocument` JSON for pre-commit `rebase_check` / preview.
    #[serde(default)]
    pub proposed_target_scene: Option<Value>,
    /// Optional proposed target field paths for lightweight `rebase_check` without full scene JSON.
    #[serde(default)]
    pub proposed_target_paths: Vec<ProposedTargetPath>,
    /// Byte spans modified in the user's buffer since `S2_applied` (for `rebase_check`).
    #[serde(default)]
    pub edited_ranges: Vec<ByteRange>,
    /// Optional entity delete preview request (runs 10-surface `scan_delete_references`).
    #[serde(default)]
    pub delete_entity_preview: Option<DeleteEntityPreviewRequest>,
    /// Optional strategy for `SingleConstRef` ops derived from scene diffing.
    #[serde(default)]
    pub const_strategy: ConstEditStrategy,
    /// Optional explicit opt-in to override Option-A protected values.
    #[serde(default)]
    pub force_override: bool,
    /// When `true`, atomically persists a clean `preview` patch into server-owned
    /// `S2_applied` at `target_scene_revision` (R1: zero Python execution, without
    /// bumping `scene_revision`), or records `unpatched_scene_drift = true` if any
    /// scene difference is unpatchable. Defaults to `false` (strictly read-only).
    #[serde(default)]
    pub commit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScriptPatchResponse {
    pub result: SurgicalPatchResult,
    pub derived_ops: Vec<ScenePatchOp>,
    pub source_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patched_source_sha256: Option<String>,
    pub script_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_scene_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_scene_revision: Option<u64>,
    /// True when `commit: true` persisted the patched source into server-owned `S2_applied`.
    #[serde(default)]
    pub committed: bool,
    /// Resulting `unpatched_scene_drift` flag on server-owned `S2_applied` when `commit: true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpatched_scene_drift: Option<bool>,
}

/// Explicit R3 execution consent pinned to exact source bytes, server-owned
/// active file binding identity (`script_binding_id`), and `binding_revision`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScriptExecutionConsent {
    pub executed_by_user: bool,
    pub script_sha256: String,
    pub script_binding_id: String,
    pub binding_revision: u64,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ScriptApplyRequest {
    pub source: String,
    #[serde(default)]
    pub base_scene_revision: Option<u64>,
    #[serde(default)]
    pub expected_script_revision: Option<u64>,
    pub consent: ScriptExecutionConsent,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScriptApplyResponse {
    pub scene_revision: u64,
    pub script_revision: u64,
    pub script_binding_id: String,
    pub binding_revision: u64,
    pub source_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_sha256: Option<String>,
    pub unsaved_to_disk: bool,
    pub disk_drift: bool,
    pub unpatched_scene_drift: bool,
    pub bindings: Vec<ScriptEntityBinding>,
    pub dependency_fingerprints: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScriptSaveTarget {
    #[default]
    SessionScript,
    ManagedCopy,
}

/// R2-safe save request: never accepts any filesystem path from the renderer.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ScriptSaveRequest {
    pub source: String,
    #[serde(default)]
    pub target: ScriptSaveTarget,
    #[serde(default)]
    pub expected_disk_sha256: Option<String>,
    #[serde(default)]
    pub force_overwrite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScriptSaveResponse {
    pub saved_path: String,
    pub target: ScriptSaveTarget,
    pub bytes_written: usize,
    pub disk_sha256: String,
    pub script_revision: u64,
    pub unsaved_to_disk: bool,
    pub disk_drift: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_path: Option<String>,
    pub preserved_line_ending: String,
}

/// Structured 409 conflict body emitted by `POST /v2/sessions/current/model/script/save`
/// when an external editor modified the script on disk.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScriptDiskConflictError {
    pub code: String,
    pub error: String,
    pub message: String,
    pub actual_disk_sha256: String,
    pub disk_source: String,
}

/// Atomic non-executing server-side paired Undo/Redo restore request (ADR 0091 / R1).
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ScriptRestoreRequest {
    pub expected_scene_revision: u64,
    pub expected_script_revision: u64,
    #[serde(default)]
    pub target_scene_revision: Option<u64>,
    #[serde(default)]
    pub scene_document: Option<Value>,
    pub applied_source: String,
    pub applied_source_sha256: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub bindings: Option<Vec<ScriptEntityBinding>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScriptRestoreResponse {
    pub scene_revision: u64,
    pub script_revision: u64,
    pub script_binding_id: String,
    pub binding_revision: u64,
    pub source_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_sha256: Option<String>,
    pub unsaved_to_disk: bool,
    pub disk_drift: bool,
    pub bindings: Vec<ScriptEntityBinding>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScriptBindRequest {
    /// Opaque workspace script item identifier registered in `workspace.db` (R2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_item_id: Option<String>,
    /// Optional server-side `.py` script path validated against `DataRootPolicy`
    /// (alternative to `workspace_item_id` for Web/Remote file browser flows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScriptBindResponse {
    pub script_binding_id: String,
    pub binding_revision: u64,
    pub script_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_sha256: Option<String>,
    pub disk_write_policy: DiskWritePolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScriptSaveAsRequest {
    /// Target `.py` file path inside `DataRootPolicy` (or active session directory).
    pub target_path: String,
    /// Full Python script buffer to write atomically (UTF-8 without BOM).
    pub source: String,
    /// Allow overwriting an existing regular `.py` file at `target_path` (defaults to `false`).
    #[serde(default)]
    pub overwrite: bool,
    /// Rebind the active session to the newly saved script path (defaults to `true`).
    #[serde(default = "default_true")]
    pub bind_session: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScriptSaveAsResponse {
    pub saved_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_item_id: Option<String>,
    pub bytes_written: usize,
    pub disk_sha256: String,
    pub bound: bool,
    pub script_binding_id: String,
    pub binding_revision: u64,
    pub script_revision: u64,
    pub disk_write_policy: DiskWritePolicy,
}

// ─── Route Handlers ─────────────────────────────────────────────────────────

#[utoipa::path(
    get,
    path = "/v2/platform/dsl-schema",
    responses(
        (status = 200, description = "Single-source dsl_schema.v1 catalog enriched with canonical QuantitySpec entries", body = DslSchema),
        (status = 304, description = "DSL schema catalog not modified for the supplied ETag"),
    ),
    tag = "platform"
)]
pub async fn get_dsl_schema(headers: HeaderMap) -> Result<Response, ApiError> {
    let cached = cached_enriched_dsl_schema()?;
    Ok(conditional_preencoded_json_response(
        &headers,
        &cached.etag,
        cached.json_bytes.as_slice(),
    ))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/model/script/analyze",
    request_body = ScriptAnalyzeRequest,
    responses(
        (status = 200, description = "Non-executing Rust CST analysis of Python buffer", body = ScriptAnalyzeResponse),
        (status = 400, description = "Invalid or oversized script buffer"),
        (status = 404, description = "No active workspace"),
    ),
    tag = "model"
)]
pub async fn analyze_authoring_script(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ScriptAnalyzeRequest>,
) -> Result<Json<ScriptAnalyzeResponse>, ApiError> {
    if req.source.len() > MAX_SCRIPT_SOURCE_BYTES {
        return Err(ApiError::bad_request(format!(
            "script_source_too_large: script exceeds {} byte limit",
            MAX_SCRIPT_SOURCE_BYTES
        )));
    }
    let _request_context = crate::capture_current_live_request_context(&state).await?;
    let cached = cached_enriched_dsl_schema()?;
    let source_sha256 = crate::script::sha256_hex(req.source.as_bytes());

    let (script_path, script_revision, scene_revision, matches_applied, runtime_trace) = {
        let guard = state.current_live_state.read().await;
        let snapshot = guard
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        let path_str = snapshot.session.script_path.trim();
        let path_opt = (!path_str.is_empty()).then(|| path_str.to_string());
        let matches = snapshot
            .applied_script
            .as_ref()
            .is_some_and(|applied| applied.source_sha256 == source_sha256);
        let trace = if matches {
            snapshot
                .applied_script
                .as_ref()
                .map(|applied| applied.runtime_trace.clone())
                .filter(|trace| !trace.is_empty())
        } else {
            None
        };
        let scene_rev = snapshot
            .applied_script
            .as_ref()
            .map(|a| a.scene_revision)
            .or_else(|| snapshot.scene_document.as_ref().map(|s| s.revision));
        (
            path_opt,
            snapshot.script_revision,
            scene_rev,
            matches,
            trace,
        )
    };

    // Pure non-executing Rust CST walk (R1); allowed while RUN_LOCKED.
    let analysis = analyze_script_with_path(
        &req.source,
        script_path.as_deref(),
        req.cursor_byte,
        &cached.schema,
        runtime_trace.as_deref(),
    );

    Ok(Json(ScriptAnalyzeResponse {
        analysis,
        script_revision,
        scene_revision,
        source_sha256,
        matches_applied,
    }))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/model/script/patch",
    request_body = ScriptPatchRequest,
    responses(
        (status = 200, description = "Format-preserving surgical TextEdit patch or rebase_check result", body = ScriptPatchResponse),
        (status = 400, description = "Invalid patch payload, missing session scope for commit, or oversized source"),
        (status = 404, description = "No active workspace or requested scene revision evicted from 32-rev ring buffer"),
        (status = 409, description = "Stale scene revision, stale applied source, or active run lock when commit=true"),
    ),
    tag = "model"
)]
pub async fn patch_authoring_script(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ScriptPatchRequest>,
) -> Result<Json<ScriptPatchResponse>, ApiError> {
    if let Some(src) = req.source.as_ref() {
        if src.len() > MAX_SCRIPT_SOURCE_BYTES {
            return Err(ApiError::bad_request(format!(
                "script_source_too_large: script exceeds {} byte limit",
                MAX_SCRIPT_SOURCE_BYTES
            )));
        }
    }
    if req.commit {
        require_session_scope_header()?;
        if req.mode != PatchMode::Preview {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "script_patch_commit_requires_preview",
                "commit=true is only permitted for preview mode patches",
            ));
        }
        if req.proposed_target_scene.is_some() || req.delete_entity_preview.is_some() {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "script_patch_commit_requires_committed_scene",
                "commit=true cannot be combined with uncommitted proposed_target_scene or delete_entity_preview",
            ));
        }
        if !req.ops.is_empty() || !req.proposed_target_paths.is_empty() {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "script_patch_commit_requires_scene_diff",
                "commit=true requires a full server-computed scene diff (ops and proposed_target_paths must be empty)",
            ));
        }
        if req.target_scene_revision.is_none() {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "script_patch_commit_requires_target_scene_revision",
                "commit=true requires an explicit target_scene_revision matching the live SceneDocument",
            ));
        }
    }
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let cached = cached_enriched_dsl_schema()?;

    // Resolve source text, bindings, and optional base/target scenes from session state.
    let (
        source,
        script_path_opt,
        script_revision,
        applied_bindings,
        applied_sha,
        applied_is_generated_canonical,
        session_problem_name,
        session_backend,
        session_device,
        session_precision,
        base_scene_opt,
        target_scene_opt,
        resolved_base_rev,
        resolved_target_rev,
    ) = {
        let guard = state.current_live_state.read().await;
        let snapshot = guard
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        let current_scene_rev = snapshot.scene_document.as_ref().map(|s| s.revision);
        if req.commit {
            if is_session_run_locked(snapshot) {
                return Err(ApiError::conflict_with_code(
                    "accepted_execution_input_locked",
                    "finish or stop the active run before committing a surgical script patch",
                ));
            }
            let Some(applied) = snapshot.applied_script.as_ref() else {
                return Err(ApiError::conflict_with_code(
                    "script_patch_source_stale",
                    "no server-owned applied script is active to commit a surgical patch against",
                ));
            };
            if let Some(src) = req.source.as_ref() {
                let req_sha = crate::script::sha256_hex(src.as_bytes());
                if req_sha != applied.source_sha256 {
                    return Err(ApiError::conflict_with_code(
                        "script_patch_source_stale",
                        format!(
                            "patch source sha256 ({req_sha}) does not match active S2_applied ({})",
                            applied.source_sha256
                        ),
                    ));
                }
            }
            if req
                .base_scene_revision
                .is_some_and(|base_rev| base_rev != applied.scene_revision)
            {
                return Err(ApiError::conflict_with_code(
                    "scene_stale_revision",
                    format!(
                        "commit base_scene_revision {:?} does not match active S2_applied scene_revision {}",
                        req.base_scene_revision, applied.scene_revision
                    ),
                ));
            }
            let expected_target_rev = req.target_scene_revision;
            if expected_target_rev.is_none() || expected_target_rev != current_scene_rev {
                return Err(ApiError::conflict_with_code(
                    "scene_stale_revision",
                    format!(
                        "commit target_scene_revision {:?} does not match current live scene revision {:?}",
                        expected_target_rev, current_scene_rev
                    ),
                ));
            }
        }
        let path_str = snapshot.session.script_path.trim();
        let path_opt = (!path_str.is_empty()).then(|| path_str.to_string());
        let applied_sha = snapshot
            .applied_script
            .as_ref()
            .map(|a| a.source_sha256.clone());
        let explicit_session_dir = crate::router_v2::handlers::fs::explicit_session_dir(snapshot);
        let applied_is_generated_canonical = snapshot
            .applied_script
            .as_ref()
            .is_some_and(|a| a.generated_canonical)
            && crate::script::script_origin_for_session(
                &state.current_workspace_root,
                explicit_session_dir.as_deref(),
                path_str,
            ) != crate::script::SCRIPT_ORIGIN_USER_FILE;
        let applied_bindings = snapshot
            .applied_script
            .as_ref()
            .map(|a| a.bindings.clone())
            .unwrap_or_default();

        let source_opt = req
            .source
            .clone()
            .or_else(|| snapshot.applied_script.as_ref().map(|a| a.source.clone()));

        let need_scene_diff = req.commit
            || (req.ops.is_empty()
                && req.proposed_target_paths.is_empty()
                && (req.proposed_target_scene.is_some() || req.target_scene_revision.is_some()));

        let (base_scene, target_scene, base_rev, target_rev) = if need_scene_diff {
            let target_scene = if let Some(proposed_val) = req.proposed_target_scene.as_ref() {
                serde_json::from_value::<SceneDocument>(proposed_val.clone()).map_err(|error| {
                    ApiError::bad_request(format!("invalid proposed_target_scene: {error}"))
                })?
            } else if let Some(target_rev) = req.target_scene_revision {
                snapshot
                    .scene_revision_in_history(target_rev)
                    .cloned()
                    .ok_or_else(|| {
                        ApiError::not_found_with_code(
                            "scene_revision_not_in_history",
                            format!(
                                "target_scene_revision {target_rev} is not in the active 32-revision ring buffer"
                            ),
                        )
                    })?
            } else {
                unreachable!("need_scene_diff guarantees target")
            };

            let requested_base_rev = if req.commit {
                snapshot.applied_script.as_ref().map(|a| a.scene_revision)
            } else {
                req.base_scene_revision
                    .or_else(|| snapshot.applied_script.as_ref().map(|a| a.scene_revision))
                    .or_else(|| snapshot.scene_document.as_ref().map(|s| s.revision))
            };

            let base_scene = match requested_base_rev {
                Some(rev) => match snapshot.scene_revision_in_history(rev).cloned() {
                    Some(scene) => Some(scene),
                    None if req.commit && applied_is_generated_canonical => None,
                    None => {
                        return Err(ApiError::not_found_with_code(
                            "scene_revision_not_in_history",
                            format!(
                                "base_scene_revision {rev} is not in the active 32-revision ring buffer"
                            ),
                        ));
                    }
                },
                None if req.commit && applied_is_generated_canonical => None,
                None => {
                    return Err(ApiError::bad_request(
                        "no base SceneDocument available to compute surgical diff",
                    ));
                }
            };
            let b_rev = base_scene
                .as_ref()
                .map(|s| s.revision)
                .or(requested_base_rev);
            let t_rev = Some(target_scene.revision);
            (base_scene, Some(target_scene), b_rev, t_rev)
        } else {
            (
                None,
                None,
                req.base_scene_revision
                    .or_else(|| snapshot.applied_script.as_ref().map(|a| a.scene_revision)),
                req.target_scene_revision
                    .or_else(|| snapshot.scene_document.as_ref().map(|s| s.revision)),
            )
        };

        (
            source_opt,
            path_opt,
            snapshot.script_revision,
            applied_bindings,
            applied_sha,
            applied_is_generated_canonical,
            snapshot.session.problem_name.clone(),
            snapshot.session.requested_backend.clone(),
            snapshot.session.requested_device.clone(),
            snapshot.session.requested_precision.clone(),
            base_scene,
            target_scene,
            base_rev,
            target_rev,
        )
    };

    let source = match source {
        Some(src) => src,
        None => crate::script::get_current_live_script_source(&state)
            .await?
            .source,
    };
    let source_sha256 = crate::script::sha256_hex(source.as_bytes());
    let bindings = if applied_sha.as_deref() == Some(source_sha256.as_str())
        && !applied_bindings.is_empty()
    {
        applied_bindings
    } else {
        analyze_script_with_path(&source, script_path_opt.as_deref(), None, &cached.schema, None)
            .bindings
    };

    let (mut ops, unmapped_scene_diffs) = if !req.ops.is_empty() {
        (req.ops.clone(), Vec::new())
    } else if !req.proposed_target_paths.is_empty() {
        let mapped = req
            .proposed_target_paths
            .iter()
            .map(|p| ScenePatchOp::UpdateValue {
                scope: p.scope.clone(),
                entity_id: p.entity_id.clone(),
                field_path: diff::resolve_bound_field_path(
                    &bindings,
                    &p.scope,
                    p.entity_id.as_deref(),
                    &p.field_path,
                ),
                value: p.value.clone(),
                const_strategy: req.const_strategy,
                force_override: req.force_override,
            })
            .collect();
        (mapped, Vec::new())
    } else if let (Some(base), Some(target)) = (base_scene_opt.as_ref(), target_scene_opt.as_ref())
    {
        let plan = diff::diff_scenes_to_patch_ops(
            base,
            target,
            &bindings,
            req.const_strategy,
            req.force_override,
        );
        (plan.ops, plan.unmapped_diffs)
    } else {
        (Vec::new(), Vec::new())
    };

    if let Some(del) = req.delete_entity_preview.as_ref() {
        ops.push(ScenePatchOp::DeleteEntity {
            entity_id: del.entity_id.clone(),
            handle_var: del.handle_var.clone(),
            region_ids: del.region_ids.clone(),
            confirmed_cascade: false,
        });
    }

    let needs_fragment_subprocess = ops
        .iter()
        .any(|op| matches!(op, ScenePatchOp::InsertEntity { .. }));

    let mut result = if needs_fragment_subprocess {
        let repo_root = state.repo_root.clone();
        let workspace_root = state.current_workspace_root.clone();
        let source_owned = source.clone();
        let ops_owned = ops.clone();
        let bindings_owned = bindings.clone();
        let mode = req.mode;
        let edited_ranges = req.edited_ranges.clone();
        tokio::task::spawn_blocking(move || {
            let provider = diff::SubprocessDomainFragmentProvider::new(repo_root, workspace_root);
            compute_surgical_patch_with_schema(
                &source_owned,
                &ops_owned,
                &bindings_owned,
                mode,
                &edited_ranges,
                &provider,
                &cached.schema,
            )
        })
        .await
        .map_err(|error| ApiError::internal(format!("patch fragment task failed: {error}")))?
    } else {
        // Strictly non-executing pure Rust CST path (<5 ms, zero Python subprocess).
        let noop = NoopFragmentProvider;
        compute_surgical_patch_with_schema(
            &source,
            &ops,
            &bindings,
            req.mode,
            &req.edited_ranges,
            &noop,
            &cached.schema,
        )
    };

    // Fail-closed residual scene diff guard: any physical/authoring SceneDocument
    // difference not covered by emitted ops MUST surface in `unpatchable` and clear
    // `rebase_safe` (and `patched_source` when zero edits applied).
    if !unmapped_scene_diffs.is_empty() {
        let base_idx = ops.len();
        for (offset, mut item) in unmapped_scene_diffs.into_iter().enumerate() {
            item.op_index = base_idx + offset;
            result.unpatchable.push(item);
        }
        result.rebase_safe = false;
        if result.edits.is_empty() {
            result.patched_source = None;
        }
    }

    let mut patched_source_sha256 = result
        .patched_source
        .as_ref()
        .map(|s| crate::script::sha256_hex(s.as_bytes()));
    let mut final_source_sha256 = source_sha256.clone();
    let mut final_script_revision = script_revision;
    let mut committed = false;
    let mut unpatched_scene_drift = None;

    if req.commit {
        let expected_base_rev = resolved_base_rev.ok_or_else(|| {
            ApiError::conflict_with_code(
                "scene_stale_revision",
                "commit requires a resolved base_scene_revision matching active S2_applied",
            )
        })?;
        let target_rev = resolved_target_rev.ok_or_else(|| {
            ApiError::conflict_with_code(
                "scene_stale_revision",
                "commit requires a valid target_scene_revision matching the live SceneDocument",
            )
        })?;
        if target_scene_opt.is_none()
            || (!applied_is_generated_canonical && base_scene_opt.is_none())
        {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "script_patch_commit_requires_scene_diff",
                "commit=true requires a full server-computed scene diff",
            ));
        }
        let can_commit_clean = base_scene_opt.is_some()
            && result.unpatchable.is_empty()
            && (result.patched_source.is_some() || result.edits.is_empty());
        let mut committed_source_opt = can_commit_clean.then(|| {
            result
                .patched_source
                .clone()
                .unwrap_or_else(|| source.clone())
        });
        let mut canonical_rerender_committed = false;
        let mut staged_canonical_path: Option<PathBuf> = None;

        // When the active script is an untouched Fullmag-generated scratch/canonical
        // script (`generated_canonical == true`) and surgical CST patching cannot
        // express a GUI edit (e.g., `physics_stack`, `study.*`, `magnetization_ref`,
        // or a >32-rev evicted base), fall back to canonical SceneDocument rendering
        // instead of stranding the user in `SCENE_AHEAD_UNPATCHED`.
        if committed_source_opt.is_none() && applied_is_generated_canonical {
            if let Some(target_scene) = target_scene_opt.as_ref() {
                let rerendered: Option<(String, Option<PathBuf>)> =
                    if crate::script::scene_is_genuinely_empty(target_scene) {
                        Some((
                            crate::script::render_starter_script_for_scene(
                                &session_problem_name,
                                Some(target_scene),
                                &session_backend,
                                &session_device,
                                &session_precision,
                            ),
                            None,
                        ))
                    } else {
                        let repo_root = state.repo_root.clone();
                        let ws_root = state.current_workspace_root.clone();
                        let staging_path = ws_root.join(format!(
                            "scene-patch-render-{}.py",
                            uuid::Uuid::new_v4().simple()
                        ));
                        let staging_for_task = staging_path.clone();
                        let scene_for_task = target_scene.clone();
                        let render_outcome = tokio::task::spawn_blocking(move || {
                            let res = crate::script::try_render_scene_document_for_persistence(
                                &repo_root,
                                &ws_root,
                                &staging_for_task,
                                &scene_for_task,
                            );
                            match res {
                                Ok(Some(rendered)) => {
                                    let src = rendered
                                        .source
                                        .or_else(|| fs::read_to_string(&staging_for_task).ok())
                                        .filter(|s| !s.trim().is_empty());
                                    if let Some(src) = src {
                                        Ok(Some((src, staging_for_task)))
                                    } else {
                                        let _ = fs::remove_file(&staging_for_task);
                                        Ok(None)
                                    }
                                }
                                Ok(None) => {
                                    let _ = fs::remove_file(&staging_for_task);
                                    Ok(None)
                                }
                                Err(err) => {
                                    let _ = fs::remove_file(&staging_for_task);
                                    Err(err)
                                }
                            }
                        })
                        .await
                        .map_err(|error| {
                            ApiError::internal(format!("canonical rerender task failed: {error}"))
                        })?;
                        match render_outcome {
                            Ok(Some((src, path))) => Some((src, Some(path))),
                            Ok(None) | Err(_) => None,
                        }
                    };

                if let Some((rendered_src, staging_opt)) = rerendered {
                    result.unpatchable.clear();
                    result.rebase_safe = true;
                    result.edits = if rendered_src == source {
                        Vec::new()
                    } else {
                        vec![fullmag_script_cst::TextEdit {
                            byte_start: 0,
                            byte_end: source.len(),
                            replacement: rendered_src.clone(),
                        }]
                    };
                    result.patched_source = Some(rendered_src.clone());
                    committed_source_opt = Some(rendered_src);
                    canonical_rerender_committed = true;
                    staged_canonical_path = staging_opt;
                } else if result.unpatchable.is_empty() {
                    result.unpatchable.push(fullmag_script_cst::UnpatchableItem {
                        op_index: ops.len(),
                        scope: "base".to_string(),
                        entity_id: None,
                        field_path: "scene".to_string(),
                        reason: "Canonical script sync is pending until the scene has at least one interaction or material anisotropy.".to_string(),
                        editability: fullmag_script_cst::EditabilityClass::Unmapped,
                        span: None,
                        line: None,
                    });
                    result.rebase_safe = false;
                }
            }
        }

        struct StagedFileCleanup(Option<PathBuf>);
        impl Drop for StagedFileCleanup {
            fn drop(&mut self) {
                if let Some(path) = self.0.take() {
                    let _ = fs::remove_file(path);
                }
            }
        }
        let mut staged_cleanup = StagedFileCleanup(staged_canonical_path);

        let recomputed_bindings_opt = committed_source_opt.as_ref().map(|committed_src| {
            analyze_script_with_path(
                committed_src,
                script_path_opt.as_deref(),
                None,
                &cached.schema,
                None,
            )
            .bindings
        });

        // Atomic R1 server-side persistence of S2_applied (ZERO Python execution,
        // WITHOUT bumping `scene_document.revision` so AuthoringHistoryController stays aligned).
        let (session_id, run_id, next_script_rev, did_commit, drift_flag, next_sha) = {
            let _transition = state.current_live_session_transition.lock().await;
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard
                .as_mut()
                .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
            crate::ensure_current_live_request_context(
                snapshot,
                &request_context,
                state.current_live_session_epoch.load(Ordering::Acquire),
            )?;
            if is_session_run_locked(snapshot) {
                return Err(ApiError::conflict_with_code(
                    "accepted_execution_input_locked",
                    "finish or stop the active run before committing a surgical script patch",
                ));
            }
            let current_scene_rev = snapshot.scene_document.as_ref().map(|s| s.revision);
            if current_scene_rev != Some(target_rev) {
                return Err(ApiError::conflict_with_code(
                    "scene_stale_revision",
                    format!(
                        "live scene revision changed while committing patch (expected {target_rev}, current {:?})",
                        current_scene_rev
                    ),
                ));
            }
            let Some(applied) = snapshot.applied_script.as_mut() else {
                return Err(ApiError::conflict_with_code(
                    "script_patch_source_stale",
                    "no server-owned applied script is active to commit a surgical patch against",
                ));
            };
            if applied.source_sha256 != source_sha256 {
                return Err(ApiError::conflict_with_code(
                    "script_patch_source_stale",
                    format!(
                        "active S2_applied changed while committing patch (expected {source_sha256}, current {})",
                        applied.source_sha256
                    ),
                ));
            }
            if applied.scene_revision != expected_base_rev {
                return Err(ApiError::conflict_with_code(
                    "scene_stale_revision",
                    format!(
                        "active S2_applied scene_revision changed while committing patch (expected {expected_base_rev}, current {})",
                        applied.scene_revision
                    ),
                ));
            }

            snapshot.script_revision = snapshot.script_revision.saturating_add(1).max(1);
            let next_script_rev = snapshot.script_revision;
            let current_scene_for_hist = snapshot.scene_document.clone();
            let (cur_binding_id, cur_binding_rev) =
                snapshot.ensure_script_binding_identity(&state.current_workspace_root);
            let (did_commit, drift_flag, next_sha, restore_entry_opt) = if let (
                Some(committed_src),
                Some(new_bindings),
            ) = (committed_source_opt, recomputed_bindings_opt)
            {
                let next_sha = crate::script::sha256_hex(committed_src.as_bytes());
                let mut persisted_disk_sha: Option<String> = None;
                if canonical_rerender_committed {
                    let trimmed = snapshot.session.script_path.trim();
                    let managed_target = if trimmed.is_empty() {
                        state.current_workspace_root.join("scene_document.py")
                    } else {
                        PathBuf::from(trimmed)
                    };
                    let explicit_session_dir =
                        crate::router_v2::handlers::fs::explicit_session_dir(snapshot);
                    if crate::script::script_origin_for_session(
                        &state.current_workspace_root,
                        explicit_session_dir.as_deref(),
                        &managed_target.display().to_string(),
                    ) == crate::script::SCRIPT_ORIGIN_GENERATED
                    {
                        let wrote_ok = if let Some(staged_path) = staged_cleanup.0.take() {
                            if fs::rename(&staged_path, &managed_target).is_ok() {
                                true
                            } else {
                                let _ = fs::remove_file(&staged_path);
                                managed_target
                                    .parent()
                                    .map_or(Ok(()), fs::create_dir_all)
                                    .and_then(|()| {
                                        fs::write(&managed_target, committed_src.as_bytes())
                                    })
                                    .is_ok()
                            }
                        } else {
                            managed_target
                                .parent()
                                .map_or(Ok(()), fs::create_dir_all)
                                .and_then(|()| fs::write(&managed_target, committed_src.as_bytes()))
                                .is_ok()
                        };
                        if wrote_ok {
                            persisted_disk_sha = Some(next_sha.clone());
                        }
                    }
                }
                let applied = snapshot
                    .applied_script
                    .as_mut()
                    .expect("applied_script checked above");
                applied.source = committed_src;
                applied.source_sha256 = next_sha.clone();
                if let Some(disk_sha) = persisted_disk_sha {
                    applied.disk_sha256_at_apply = Some(disk_sha);
                }
                applied.scene_revision = target_rev;
                applied.bindings = new_bindings;
                applied.runtime_trace.clear();
                applied.unpatched_scene_drift = false;
                if applied.generated_canonical {
                    applied.generated_scene_sha256 = current_scene_for_hist
                        .as_ref()
                        .and_then(|doc| crate::script::canonical_scene_document_sha256(doc).ok());
                }
                let restore_entry = current_scene_for_hist.map(|scene_doc| {
                    PairedScriptRestoreSnapshot {
                        scene_revision: target_rev,
                        script_revision: next_script_rev,
                        scene_document: scene_doc,
                        applied_script: applied.clone(),
                        script_binding_id: cur_binding_id,
                        binding_revision: cur_binding_rev,
                    }
                });
                (true, false, next_sha, restore_entry)
            } else {
                let applied = snapshot
                    .applied_script
                    .as_mut()
                    .expect("applied_script checked above");
                applied.unpatched_scene_drift = true;
                (false, true, applied.source_sha256.clone(), None)
            };
            if let Some(restore_entry) = restore_entry_opt {
                snapshot.record_script_restore_snapshot(restore_entry);
            }
            snapshot.state_version = snapshot.state_version.wrapping_add(1);
            (
                snapshot.session.session_id.clone(),
                snapshot.run.as_ref().map(|run| run.run_id.clone()),
                next_script_rev,
                did_commit,
                drift_flag,
                next_sha,
            )
        };

        let _ = crate::publish_current_live_script_invalidation(
            &state,
            session_id,
            run_id,
            next_script_rev,
        )
        .await;

        committed = did_commit;
        unpatched_scene_drift = Some(drift_flag);
        final_script_revision = next_script_rev;
        if did_commit {
            final_source_sha256 = next_sha.clone();
            patched_source_sha256 = Some(next_sha);
        }
    }

    Ok(Json(ScriptPatchResponse {
        result,
        derived_ops: ops,
        source_sha256: final_source_sha256,
        patched_source_sha256,
        script_revision: final_script_revision,
        base_scene_revision: resolved_base_rev,
        target_scene_revision: resolved_target_rev,
        committed,
        unpatched_scene_drift,
    }))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/model/script/apply",
    request_body = ScriptApplyRequest,
    responses(
        (status = 200, description = "Script applied to active session SceneDocument (S3) and S2_applied", body = ScriptApplyResponse),
        (status = 400, description = "Missing x-fullmag-session-scope or invalid/mismatched R3 consent"),
        (status = 403, description = "Missing or invalid desktop/Tauri session authoring pin"),
        (status = 404, description = "No active workspace"),
        (status = 409, description = "Stale revision, changed script binding identity, or active run lock"),
        (status = 422, description = "User Python script failed to execute or lower"),
    ),
    tag = "model"
)]
pub async fn apply_authoring_script(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ScriptApplyRequest>,
) -> Result<(HeaderMap, Json<ScriptApplyResponse>), ApiError> {
    // 1. Require 3-part x-fullmag-session-scope header (API v2 §8.1).
    require_session_scope_header()?;
    // 2. Desktop / Tauri session pin verification when configured.
    verify_desktop_authoring_pin(&state, &headers)?;
    // 3. Enforce bounded source budget.
    if req.source.len() > MAX_SCRIPT_SOURCE_BYTES {
        return Err(ApiError::bad_request(format!(
            "script_source_too_large: script exceeds {} byte limit",
            MAX_SCRIPT_SOURCE_BYTES
        )));
    }
    // 4. R3 explicit user consent bound to sha256(source).
    if !req.consent.executed_by_user {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "script_consent_required",
            "explicit user execution consent (executed_by_user=true) is required to apply script bytes",
        ));
    }
    let source_sha256 = crate::script::sha256_hex(req.source.as_bytes());
    if req.consent.script_sha256 != source_sha256 {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "script_consent_sha256_mismatch",
            format!(
                "consent.script_sha256 ({}) does not match sha256(source) ({source_sha256})",
                req.consent.script_sha256
            ),
        ));
    }

    let request_context = crate::capture_current_live_request_context(&state).await?;
    let cached = cached_enriched_dsl_schema()?;
    let workspace_root = state.current_workspace_root.clone();
    let repo_root = state.repo_root.clone();

    // 5. Verify binding identity, RUN_LOCKED, and optimistic revisions BEFORE running Python.
    let (logical_script_path, session_dir, expected_binding_id, expected_binding_rev) = {
        let mut guard = state.current_live_state.write().await;
        let snapshot = guard
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            &request_context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
        let (binding_id, binding_rev) = snapshot.ensure_script_binding_identity(&workspace_root);
        if req.consent.script_binding_id != binding_id || req.consent.binding_revision != binding_rev
        {
            return Err(ApiError::conflict_with_code(
                "script_binding_changed",
                format!(
                    "script execution consent is bound to ({}, rev {}), but active session binding is ({binding_id}, rev {binding_rev}); fresh user consent is required",
                    req.consent.script_binding_id, req.consent.binding_revision
                ),
            ));
        }
        if let Some(base_rev) = req.base_scene_revision {
            let current_rev = snapshot.scene_document.as_ref().map(|s| s.revision);
            if current_rev != Some(base_rev) {
                return Err(ApiError::conflict_with_code(
                    "scene_stale_revision",
                    format!(
                        "expected base_scene_revision {base_rev}, current revision is {:?}",
                        current_rev
                    ),
                ));
            }
        }
        if let Some(exp_script_rev) = req.expected_script_revision {
            if snapshot.script_revision != exp_script_rev {
                return Err(ApiError::conflict_with_code(
                    "script_revision_mismatch",
                    format!(
                        "expected script_revision {exp_script_rev}, current revision is {}",
                        snapshot.script_revision
                    ),
                ));
            }
        }
        if is_session_run_locked(snapshot) {
            return Err(ApiError::conflict_with_code(
                "accepted_execution_input_locked",
                "finish or stop the active run before executing script apply; your buffer remains intact",
            ));
        }
        let trimmed = snapshot.session.script_path.trim();
        let session_dir = crate::router_v2::handlers::fs::snapshot_session_dir(snapshot);
        let logical_path = if trimmed.is_empty() {
            session_dir
                .as_ref()
                .map(|dir| {
                    dir.join(crate::session_files::INTERNAL_SESSION_META_DIR)
                        .join("scene_document.py")
                })
                .unwrap_or_else(|| workspace_root.join("scene_document.py"))
        } else {
            PathBuf::from(trimmed)
        };
        (logical_path, session_dir, binding_id, binding_rev)
    };

    // 6. Execute fast `export-scene-document --source-snapshot --with-provenance` off the state lock.
    let source_for_exec = req.source.clone();
    let logical_for_exec = logical_script_path.clone();
    let session_dir_for_exec = session_dir.clone();
    let ws_for_exec = workspace_root.clone();
    let (lowered_scene, runtime_trace, disk_hashes, dependency_fingerprints) =
        tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
            let exported = crate::script::export_scene_document_from_source_snapshot_with_session_dir(
                &repo_root,
                &ws_for_exec,
                &logical_for_exec,
                source_for_exec.as_bytes(),
                session_dir_for_exec.as_deref(),
            )?;
            let disk_hashes = if logical_for_exec.is_file() {
                crate::script::stream_sha256_and_normalized_lf_regular_file(&logical_for_exec).ok()
            } else {
                None
            };
            let deps = diff::collect_dependency_fingerprints(
                &exported.scene_document,
                &exported.runtime_trace,
                &exported.runtime_dependencies,
                &logical_for_exec,
            );
            Ok((
                exported.scene_document,
                exported.runtime_trace,
                disk_hashes,
                deps,
            ))
        })
        .await
        .map_err(|error| ApiError::internal(format!("script apply task failed: {error}")))??;
    let (disk_sha256, disk_normalized_sha256) = match disk_hashes {
        Some((raw, norm)) => (Some(raw), Some(norm)),
        None => (None, None),
    };

    // 7. Join runtime provenance trace onto CST (or fall back to CST static bindings).
    let logical_display = logical_script_path.display().to_string();
    let bindings = if !runtime_trace.is_empty() {
        join_provenance_for_file(
            &req.source,
            Some(&logical_display),
            &cached.schema,
            &runtime_trace,
        )
    } else {
        analyze_script_with_path(&req.source, Some(&logical_display), None, &cached.schema, None)
            .bindings
    };

    // 8. Commit S3 (`SceneDocument`) + S2_applied (`AppliedScriptSnapshot`) atomically
    //    through the shared scene-mutation transaction (invalidating mesh, damping,
    //    preview, live magnetization, and emitting thin WS batch).
    let ws_for_commit = workspace_root.clone();
    let expected_binding_id_for_commit = expected_binding_id.clone();
    let expected_binding_id_for_restore = expected_binding_id.clone();
    let base_scene_rev_for_commit = req.base_scene_revision;
    let exp_script_rev_for_commit = req.expected_script_revision;
    let source_for_commit = req.source.clone();
    let source_sha_for_commit = source_sha256.clone();
    let disk_sha_for_commit = disk_sha256.clone();
    let bindings_for_commit = bindings.clone();
    let deps_for_commit = dependency_fingerprints.clone();
    let (committed_scene, script_revision, scope_header) =
        crate::commit_current_live_scene_document_with_script_mutation(
            &state,
            &request_context,
            lowered_scene,
            move |snapshot, _next_scene| {
                // Re-check binding identity and optimistic revisions under the write lock (no TOCTOU).
                let (cur_binding_id, cur_binding_rev) =
                    snapshot.ensure_script_binding_identity(&ws_for_commit);
                if cur_binding_id != expected_binding_id_for_commit
                    || cur_binding_rev != expected_binding_rev
                {
                    return Err(ApiError::conflict_with_code(
                        "script_binding_changed",
                        "active script binding changed while applying script; re-confirm consent",
                    ));
                }
                if let Some(base_rev) = base_scene_rev_for_commit {
                    let current_rev = snapshot.scene_document.as_ref().map(|s| s.revision);
                    if current_rev != Some(base_rev) {
                        return Err(ApiError::conflict_with_code(
                            "scene_stale_revision",
                            format!(
                                "scene changed while applying script (expected {base_rev}, current {:?})",
                                current_rev
                            ),
                        ));
                    }
                }
                if let Some(exp_script_rev) = exp_script_rev_for_commit {
                    if snapshot.script_revision != exp_script_rev {
                        return Err(ApiError::conflict_with_code(
                            "script_revision_mismatch",
                            format!(
                                "script revision changed while applying script (expected {exp_script_rev}, current {})",
                                snapshot.script_revision
                            ),
                        ));
                    }
                }
                if is_session_run_locked(snapshot) {
                    return Err(ApiError::conflict_with_code(
                        "accepted_execution_input_locked",
                        "finish or stop the active run before publishing script apply; your buffer remains intact",
                    ));
                }
                Ok(())
            },
            move |snapshot, committed_scene| {
                snapshot.script_revision = snapshot.script_revision.saturating_add(1).max(1);
                let next_script_rev = snapshot.script_revision;
                let applied = AppliedScriptSnapshot {
                    source: source_for_commit,
                    source_sha256: source_sha_for_commit,
                    disk_sha256_at_apply: disk_sha_for_commit,
                    scene_revision: committed_scene.revision,
                    bindings: bindings_for_commit,
                    runtime_trace,
                    unpatched_scene_drift: false,
                    dependency_fingerprints: deps_for_commit,
                    generated_canonical: false,
                    generated_scene_sha256: None,
                };
                snapshot.applied_script = Some(applied.clone());
                snapshot.record_script_restore_snapshot(PairedScriptRestoreSnapshot {
                    scene_revision: committed_scene.revision,
                    script_revision: next_script_rev,
                    scene_document: committed_scene.clone(),
                    applied_script: applied,
                    script_binding_id: expected_binding_id_for_restore,
                    binding_revision: expected_binding_rev,
                });
                next_script_rev
            },
        )
        .await?;
    let scene_revision = committed_scene.revision;

    let source_normalized_sha256 = crate::script::normalized_lf_sha256_hex(req.source.as_bytes());
    let unsaved_to_disk = disk_sha256.as_deref() != Some(source_sha256.as_str())
        && disk_normalized_sha256.as_deref() != Some(source_normalized_sha256.as_str());
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        session_scope::HEADER_NAME,
        axum::http::HeaderValue::from_str(&scope_header)
            .map_err(|error| ApiError::internal(error.to_string()))?,
    );

    Ok((
        resp_headers,
        Json(ScriptApplyResponse {
            scene_revision,
            script_revision,
            script_binding_id: expected_binding_id,
            binding_revision: expected_binding_rev,
            source_sha256,
            disk_sha256,
            unsaved_to_disk,
            disk_drift: false,
            unpatched_scene_drift: false,
            bindings,
            dependency_fingerprints,
        }),
    ))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/model/script/save",
    request_body = ScriptSaveRequest,
    responses(
        (status = 200, description = "Script saved atomically without BOM preserving CRLF/LF", body = ScriptSaveResponse),
        (status = 400, description = "Invalid or oversized script payload"),
        (status = 403, description = "Script path is read-only in container, escapes output root, or requires desktop host dialog"),
        (status = 404, description = "No active workspace"),
        (status = 409, description = "External disk conflict (`script_disk_conflict`)", body = ScriptDiskConflictError),
    ),
    tag = "model"
)]
pub async fn save_authoring_script(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ScriptSaveRequest>,
) -> Result<Response, ApiError> {
    if req.source.len() > MAX_SCRIPT_SOURCE_BYTES {
        return Err(ApiError::bad_request(format!(
            "script_source_too_large: script exceeds {} byte limit",
            MAX_SCRIPT_SOURCE_BYTES
        )));
    }
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let workspace_root = state.current_workspace_root.clone();

    let (
        session_id,
        run_id,
        session_script_path,
        session_dir,
        origin,
        expected_binding_id,
        expected_binding_rev,
    ) = {
        let mut guard = state.current_live_state.write().await;
        let snapshot = guard
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            &request_context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
        let trimmed = snapshot.session.script_path.trim().to_string();
        let session_dir = crate::router_v2::handlers::fs::snapshot_session_dir(snapshot);
        let explicit_session_dir = crate::router_v2::handlers::fs::explicit_session_dir(snapshot);
        let origin = crate::script::script_origin_for_session(
            &workspace_root,
            explicit_session_dir.as_deref(),
            &trimmed,
        );
        let (binding_id, binding_rev) = snapshot.ensure_script_binding_identity(&workspace_root);
        (
            snapshot.session.session_id.clone(),
            snapshot.run.as_ref().map(|r| r.run_id.clone()),
            trimmed,
            session_dir,
            origin,
            binding_id,
            binding_rev,
        )
    };

    // Resolve server-owned save target path + containment anchor (R2: never accepts renderer path).
    let (target_path, anchor_root, create_missing_dirs) = resolve_save_target_with_anchor(
        &workspace_root,
        &session_id,
        &session_script_path,
        origin,
        req.target,
    )?;
    if req.target == ScriptSaveTarget::SessionScript
        && state.data_root_policy.is_locked()
        && !state
            .data_root_policy
            .is_path_within_policy(&target_path, session_dir.as_deref())
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "path_outside_data_root",
            format!(
                "bound script path '{}' lies outside server DataRootPolicy",
                target_path.display()
            ),
        ));
    }

    // Serialize compare-and-save strictly per canonical target path so two concurrent
    // saves sharing `expected_disk_sha256` can never race (second deterministically gets 409).
    let canonical_lock_key = crate::script::comparable_path(&target_path);
    let path_mutex = script_save_mutex_for_path(&state, &canonical_lock_key);
    let _path_save_guard = path_mutex.lock().await;

    // Pre-write session identity check AFTER acquiring the per-path lock and BEFORE
    // touching disk: reject if session switched or script binding changed while queued.
    let (disk_sha_at_apply, applied_sha, applied_normalized_sha) = {
        let mut guard = state.current_live_state.write().await;
        let snapshot = guard
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            &request_context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
        let (cur_binding_id, cur_binding_rev) =
            snapshot.ensure_script_binding_identity(&workspace_root);
        if snapshot.session.session_id != session_id
            || cur_binding_id != expected_binding_id
            || cur_binding_rev != expected_binding_rev
        {
            return Err(ApiError::conflict_with_code(
                "script_binding_changed",
                "active session or bound script identity changed before saving to disk",
            ));
        }
        let disk_at_apply = snapshot
            .applied_script
            .as_ref()
            .and_then(|a| a.disk_sha256_at_apply.clone());
        let applied_sha = snapshot
            .applied_script
            .as_ref()
            .map(|a| a.source_sha256.clone());
        let applied_norm = snapshot
            .applied_script
            .as_ref()
            .map(|a| crate::script::normalized_lf_sha256_hex(a.source.as_bytes()));
        (disk_at_apply, applied_sha, applied_norm)
    };

    let source_for_save = req.source.clone();
    let expected_disk_sha = req.expected_disk_sha256.clone();
    let force_overwrite = req.force_overwrite;
    let save_target = req.target;
    let ws_for_save = workspace_root.clone();
    let target_for_save = target_path.clone();
    let anchor_for_save = anchor_root.clone();
    let session_script_for_drift = if save_target == ScriptSaveTarget::ManagedCopy
        && !session_script_path.trim().is_empty()
    {
        Some(PathBuf::from(session_script_path.trim()))
    } else {
        None
    };

    enum SaveOutcome {
        Saved {
            bytes_written: usize,
            new_disk_sha256: String,
            written_normalized_sha256: String,
            backup_path: Option<String>,
            preserved_line_ending: String,
            disk_drift: bool,
        },
        Conflict {
            actual_disk_sha256: String,
            disk_source: String,
        },
    }

    let outcome = tokio::task::spawn_blocking(move || -> Result<SaveOutcome, ApiError> {
        // Anchor containment, existing-file read, backup, temp write, and atomic rename
        // on a verified directory fd (`O_NOFOLLOW` / `openat` / `renameat` on Unix).
        let (anchored_dir, file_name) = disk::open_anchored_target_parent(
            &anchor_for_save,
            &target_for_save,
            create_missing_dirs,
        )?;
        let (line_ending, backup_path) =
            if let Some(existing_bytes) = disk::read_existing_file_in_dir(&anchored_dir, &file_name)?
            {
                let actual_sha = crate::script::sha256_hex(&existing_bytes);
                let conflict_detected = if force_overwrite {
                    false
                } else if let Some(expected) = expected_disk_sha.as_deref() {
                    expected != actual_sha
                } else if save_target == ScriptSaveTarget::SessionScript {
                    disk_sha_at_apply
                        .as_deref()
                        .is_some_and(|at_apply| at_apply != actual_sha)
                } else {
                    false
                };
                if conflict_detected {
                    return Ok(SaveOutcome::Conflict {
                        actual_disk_sha256: actual_sha,
                        disk_source: String::from_utf8_lossy(&existing_bytes).into_owned(),
                    });
                }
                let detected = disk::detect_line_ending_bytes(&existing_bytes);
                let backup = disk::create_timestamped_script_backup(
                    &ws_for_save,
                    &target_for_save,
                    &existing_bytes,
                )?;
                (detected, Some(backup.display().to_string()))
            } else {
                (disk::detect_line_ending_bytes(source_for_save.as_bytes()), None)
            };

        let encoded =
            disk::encode_utf8_no_bom_preserving_line_ending(&source_for_save, line_ending);
        disk::write_file_atomically_in_dir(&anchored_dir, &file_name, &encoded)?;
        let new_sha = crate::script::sha256_hex(&encoded);
        let written_norm_sha = crate::script::normalized_lf_sha256_hex(&encoded);
        let disk_drift = match save_target {
            ScriptSaveTarget::SessionScript => false,
            ScriptSaveTarget::ManagedCopy => {
                let current_session_disk_sha = session_script_for_drift
                    .as_ref()
                    .filter(|path| path.is_file())
                    .and_then(|path| crate::script::stream_sha256_regular_file(path).ok());
                match (&disk_sha_at_apply, &current_session_disk_sha) {
                    (Some(at_apply), Some(now)) => at_apply != now,
                    (Some(_), None) => true,
                    _ => false,
                }
            }
        };
        Ok(SaveOutcome::Saved {
            bytes_written: encoded.len(),
            new_disk_sha256: new_sha,
            written_normalized_sha256: written_norm_sha,
            backup_path,
            preserved_line_ending: line_ending.as_str().to_string(),
            disk_drift,
        })
    })
    .await
    .map_err(|error| ApiError::internal(format!("script save task failed: {error}")))??;

    match outcome {
        SaveOutcome::Conflict {
            actual_disk_sha256,
            disk_source,
        } => {
            let message = "script file on disk was modified externally; reload or resolve conflict before saving".to_string();
            let body = ScriptDiskConflictError {
                code: "script_disk_conflict".to_string(),
                error: message.clone(),
                message,
                actual_disk_sha256,
                disk_source,
            };
            Ok((StatusCode::CONFLICT, Json(body)).into_response())
        }
        SaveOutcome::Saved {
            bytes_written,
            new_disk_sha256,
            written_normalized_sha256,
            backup_path,
            preserved_line_ending,
            disk_drift,
        } => {
            let script_revision = {
                let mut guard = state.current_live_state.write().await;
                let snapshot = guard
                    .as_mut()
                    .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
                let (cur_binding_id, cur_binding_rev) =
                    snapshot.ensure_script_binding_identity(&workspace_root);
                if snapshot.session.session_id != session_id
                    || cur_binding_id != expected_binding_id
                    || cur_binding_rev != expected_binding_rev
                {
                    return Err(ApiError::conflict_with_code(
                        "script_binding_changed",
                        "session or bound script changed during script save",
                    ));
                }
                if req.target == ScriptSaveTarget::SessionScript {
                    if let Some(applied) = snapshot.applied_script.as_mut() {
                        applied.disk_sha256_at_apply = Some(new_disk_sha256.clone());
                    }
                    // Keep `last_synced_canonical_script` aligned when saving the applied
                    // buffer matching the live SceneDocument so subsequent `.fms` export
                    // stays accurate (and never misreports stale/unapplied disk bytes).
                    if let (Some(doc), Some(applied)) =
                        (snapshot.scene_document.as_ref(), snapshot.applied_script.as_ref())
                    {
                        let matches_applied = !applied.unpatched_scene_drift
                            && applied.scene_revision == doc.revision
                            && (applied.source_sha256 == new_disk_sha256
                                || crate::script::normalized_lf_sha256_hex(
                                    applied.source.as_bytes(),
                                ) == written_normalized_sha256);
                        if matches_applied {
                            if let Ok(scene_sha256) =
                                crate::script::canonical_scene_document_sha256(doc)
                            {
                                *state.last_synced_canonical_script.write().await =
                                    Some(crate::types::SyncedCanonicalScript {
                                        path: target_path.clone(),
                                        scene_revision: doc.revision,
                                        scene_sha256,
                                        script_sha256: new_disk_sha256.clone(),
                                    });
                            }
                        }
                    }
                    // Record self-saved hash even before first `/apply` so the 1.5s stat-poll
                    // watcher does not emit a false `disk_changed` WS event for our own write.
                    disk::record_self_saved_script_sha256(
                        &session_id,
                        &PathBuf::from(session_script_path.trim()),
                        &new_disk_sha256,
                    );
                }
                snapshot.script_revision = snapshot.script_revision.saturating_add(1).max(1);
                snapshot.state_version = snapshot.state_version.wrapping_add(1);
                snapshot.script_revision
            };

            let _ = crate::publish_current_live_script_invalidation(
                &state,
                session_id,
                run_id,
                script_revision,
            )
            .await;

            // Compare BOTH exact written disk SHA and LF-normalized written SHA against
            // `S2_applied` so saving an LF buffer into a CRLF file clears `unsaved_to_disk`.
            let unsaved_to_disk = match req.target {
                ScriptSaveTarget::SessionScript => {
                    let raw_differs = applied_sha
                        .as_deref()
                        .is_some_and(|sha| sha != new_disk_sha256);
                    let norm_differs = applied_normalized_sha
                        .as_deref()
                        .is_some_and(|sha| sha != written_normalized_sha256);
                    raw_differs && norm_differs
                }
                ScriptSaveTarget::ManagedCopy => true,
            };

            Ok(Json(ScriptSaveResponse {
                saved_path: target_path.display().to_string(),
                target: req.target,
                bytes_written,
                disk_sha256: new_disk_sha256,
                script_revision,
                unsaved_to_disk,
                disk_drift,
                backup_path,
                preserved_line_ending,
            })
            .into_response())
        }
    }
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/model/script/restore",
    request_body = ScriptRestoreRequest,
    responses(
        (status = 200, description = "Atomically restored SceneDocument (S3) and S2_applied without executing Python", body = ScriptRestoreResponse),
        (status = 400, description = "Missing x-fullmag-session-scope, sha256 mismatch, or invalid scene payload"),
        (status = 404, description = "No active workspace or target_scene_revision evicted from ring buffer"),
        (status = 409, description = "Optimistic revision mismatch or active run lock (`accepted_execution_input_locked`)"),
    ),
    tag = "model"
)]
pub async fn restore_authoring_script(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ScriptRestoreRequest>,
) -> Result<(HeaderMap, Json<ScriptRestoreResponse>), ApiError> {
    // 1. Require 3-part x-fullmag-session-scope header (API v2 §8.1).
    require_session_scope_header()?;
    if req.applied_source.len() > MAX_SCRIPT_SOURCE_BYTES {
        return Err(ApiError::bad_request(format!(
            "script_source_too_large: restored source exceeds {} byte limit",
            MAX_SCRIPT_SOURCE_BYTES
        )));
    }
    // 2. Verify byte-exact SHA-256 integrity of restored `S2_applied` bytes.
    let computed_sha = crate::script::sha256_hex(req.applied_source.as_bytes());
    if computed_sha != req.applied_source_sha256 {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "script_restore_sha256_mismatch",
            format!(
                "applied_source_sha256 ({}) does not match sha256(applied_source) ({computed_sha})",
                req.applied_source_sha256
            ),
        ));
    }

    let request_context = crate::capture_current_live_request_context(&state).await?;
    let workspace_root = state.current_workspace_root.clone();

    // Parse optional explicit `scene_document` only to verify it does NOT diverge from
    // the server-owned historical snapshot; `/restore` NEVER synthesizes a client pair.
    let parsed_explicit_scene = req
        .scene_document
        .as_ref()
        .map(|val| {
            serde_json::from_value::<SceneDocument>(val.clone())
                .map_err(|error| ApiError::bad_request(format!("invalid scene_document: {error}")))
        })
        .transpose()?;

    // 3. Look up the verified server-owned historical `(scene, S2_applied, binding,
    //    runtime_trace, dependency_fingerprints)` tuple from `script_restore_history`.
    let verified_entry = {
        let mut guard = state.current_live_state.write().await;
        let snapshot = guard
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            &request_context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
        let current_scene_rev = snapshot.scene_document.as_ref().map(|s| s.revision);
        if current_scene_rev != Some(req.expected_scene_revision) {
            return Err(ApiError::conflict_with_code(
                "scene_stale_revision",
                format!(
                    "expected scene_revision {}, current is {:?}",
                    req.expected_scene_revision, current_scene_rev
                ),
            ));
        }
        if snapshot.script_revision != req.expected_script_revision {
            return Err(ApiError::conflict_with_code(
                "script_revision_mismatch",
                format!(
                    "expected script_revision {}, current is {}",
                    req.expected_script_revision, snapshot.script_revision
                ),
            ));
        }
        let (binding_id, binding_rev) = snapshot.ensure_script_binding_identity(&workspace_root);
        let Some(entry) = find_verified_restore_snapshot(
            snapshot,
            &computed_sha,
            req.target_scene_revision,
            &binding_id,
            binding_rev,
        ) else {
            return Err(ApiError::conflict_with_code(
                "script_restore_history_expired",
                "no verified server-owned paired (scene, S2_applied) restore snapshot matches this request in the active 32-entry history; re-apply the script instead",
            ));
        };
        if let Some(explicit) = parsed_explicit_scene.as_ref() {
            let mut explicit_cmp = explicit.clone();
            let mut entry_cmp = entry.scene_document.clone();
            explicit_cmp.revision = 0;
            entry_cmp.revision = 0;
            explicit_cmp.version = "scene.v2".to_string();
            entry_cmp.version = "scene.v2".to_string();
            if explicit_cmp != entry_cmp {
                return Err(ApiError::conflict_with_code(
                    "script_restore_history_expired",
                    "provided scene_document does not match the verified server-owned historical snapshot for applied_source",
                ));
            }
        }
        // Script history owns the physical scene and script. Results definitions
        // are independently edited and must survive an older script restore.
        let current_scene = snapshot.scene_document.as_ref()
            .ok_or_else(|| ApiError::not_found("no active local scene"))?;
        let mut restored = entry.clone();
        restored.scene_document = restore_scene_with_current_analysis(
            restored.scene_document, current_scene,
        );
        restored
    };

    // 4. Atomic restore of S3 + verified S2_applied through the shared scene-mutation
    //    transaction (ZERO Python execution, full mesh/damping/preview invalidation!).
    let ws_for_commit = workspace_root.clone();
    let computed_sha_for_commit = computed_sha.clone();
    let expected_scene_rev = req.expected_scene_revision;
    let expected_script_rev = req.expected_script_revision;
    let target_scene_rev_filter = req.target_scene_revision;
    let expected_binding_id = verified_entry.script_binding_id.clone();
    let expected_binding_rev = verified_entry.binding_revision;
    let restored_applied_template = verified_entry.applied_script.clone();
    let (
        committed_scene,
        (next_script_rev, script_binding_id, binding_revision, bindings, disk_path_opt, disk_sha_at_apply),
        scope_header,
    ) = crate::commit_current_live_scene_document_with_script_mutation(
        &state,
        &request_context,
        verified_entry.scene_document.clone(),
        move |snapshot, _next_scene| {
            let current_scene_rev = snapshot.scene_document.as_ref().map(|s| s.revision);
            if current_scene_rev != Some(expected_scene_rev) {
                return Err(ApiError::conflict_with_code(
                    "scene_stale_revision",
                    format!(
                        "expected scene_revision {expected_scene_rev}, current is {:?}",
                        current_scene_rev
                    ),
                ));
            }
            if snapshot.script_revision != expected_script_rev {
                return Err(ApiError::conflict_with_code(
                    "script_revision_mismatch",
                    format!(
                        "expected script_revision {expected_script_rev}, current is {}",
                        snapshot.script_revision
                    ),
                ));
            }
            let (cur_binding_id, cur_binding_rev) =
                snapshot.ensure_script_binding_identity(&ws_for_commit);
            if cur_binding_id != expected_binding_id || cur_binding_rev != expected_binding_rev {
                return Err(ApiError::conflict_with_code(
                    "script_restore_history_expired",
                    "active script binding changed while restoring historical snapshot",
                ));
            }
            if find_verified_restore_snapshot(
                snapshot,
                &computed_sha_for_commit,
                target_scene_rev_filter,
                &cur_binding_id,
                cur_binding_rev,
            )
            .is_none()
            {
                return Err(ApiError::conflict_with_code(
                    "script_restore_history_expired",
                    "verified server-owned restore snapshot expired while committing restore",
                ));
            }
            Ok(())
        },
        move |snapshot, committed_scene| {
            let script_path_trimmed = snapshot.session.script_path.trim().to_string();
            let path_opt =
                (!script_path_trimmed.is_empty()).then(|| PathBuf::from(&script_path_trimmed));
            let (binding_id, binding_rev) =
                snapshot.ensure_script_binding_identity(&workspace_root);
            snapshot.script_revision = snapshot.script_revision.saturating_add(1).max(1);
            let next_script_rev = snapshot.script_revision;

            // Restore the COMPLETE verified server-owned AppliedScriptSnapshot
            // (exact bytes, bindings, runtime_trace, dependency_fingerprints,
            // disk_sha256_at_apply, unpatched_scene_drift — never synthesizing or clearing!).
            let mut restored_applied = restored_applied_template;
            restored_applied.scene_revision = committed_scene.revision;
            if restored_applied.generated_canonical {
                restored_applied.generated_scene_sha256 =
                    crate::script::canonical_scene_document_sha256(committed_scene).ok();
            }
            let restored_bindings = restored_applied.bindings.clone();
            let restored_disk_sha_at_apply = restored_applied.disk_sha256_at_apply.clone();

            snapshot.applied_script = Some(restored_applied.clone());
            snapshot.record_script_restore_snapshot(PairedScriptRestoreSnapshot {
                scene_revision: committed_scene.revision,
                script_revision: next_script_rev,
                scene_document: committed_scene.clone(),
                applied_script: restored_applied,
                script_binding_id: binding_id.clone(),
                binding_revision: binding_rev,
            });
            (
                next_script_rev,
                binding_id,
                binding_rev,
                restored_bindings,
                path_opt,
                restored_disk_sha_at_apply,
            )
        },
    )
    .await?;
    let next_scene_rev = committed_scene.revision;

    // Hash backing disk file (if any) without holding locks (both raw and LF-normalized).
    let (disk_sha256, disk_normalized_sha256) = if let Some(path) = disk_path_opt {
        match tokio::task::spawn_blocking(move || {
            path.is_file()
                .then(|| crate::script::stream_sha256_and_normalized_lf_regular_file(&path).ok())
                .flatten()
        })
        .await
        .ok()
        .flatten()
        {
            Some((raw, norm)) => (Some(raw), Some(norm)),
            None => (None, None),
        }
    } else {
        (None, None)
    };

    let restored_normalized_sha =
        crate::script::normalized_lf_sha256_hex(req.applied_source.as_bytes());
    let unsaved_to_disk = disk_sha256.as_deref() != Some(computed_sha.as_str())
        && disk_normalized_sha256.as_deref() != Some(restored_normalized_sha.as_str());
    let disk_drift = match (&disk_sha_at_apply, &disk_sha256) {
        (Some(at_apply), Some(now)) => at_apply != now,
        (Some(_), None) => true,
        _ => false,
    };

    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        session_scope::HEADER_NAME,
        axum::http::HeaderValue::from_str(&scope_header)
            .map_err(|error| ApiError::internal(error.to_string()))?,
    );

    Ok((
        resp_headers,
        Json(ScriptRestoreResponse {
            scene_revision: next_scene_rev,
            script_revision: next_script_rev,
            script_binding_id,
            binding_revision,
            source_sha256: computed_sha,
            disk_sha256,
            unsaved_to_disk,
            disk_drift,
            bindings,
        }),
    ))
}

fn find_verified_restore_snapshot<'a>(
    snapshot: &'a SessionStateResponse,
    computed_sha: &str,
    target_scene_revision: Option<u64>,
    binding_id: &str,
    binding_rev: u64,
) -> Option<&'a PairedScriptRestoreSnapshot> {
    snapshot.script_restore_history.iter().rev().find(|entry| {
        entry.applied_script.source_sha256 == computed_sha
            && entry.script_binding_id == binding_id
            && entry.binding_revision == binding_rev
            && target_scene_revision.is_none_or(|rev| entry.scene_revision == rev)
    })
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/model/script/bind",
    request_body = ScriptBindRequest,
    responses(
        (status = 200, description = "Active session bound to workspace script item without executing Python (R2)", body = ScriptBindResponse),
        (status = 400, description = "Missing x-fullmag-session-scope or invalid workspace_item_id"),
        (status = 403, description = "Desktop authoring pin missing or invalid"),
        (status = 404, description = "No active workspace or unknown/forgotten workspace script item"),
        (status = 409, description = "Session context changed while binding script"),
    ),
    tag = "model"
)]
pub async fn bind_authoring_script(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ScriptBindRequest>,
) -> Result<(HeaderMap, Json<ScriptBindResponse>), ApiError> {
    // 1. Require 3-part x-fullmag-session-scope header & desktop authoring pin (R2/R3).
    require_session_scope_header()?;
    verify_desktop_authoring_pin(&state, &headers)?;

    let trimmed_id = req
        .workspace_item_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let trimmed_server_path = req
        .server_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let bind_target = match (trimmed_id, trimmed_server_path) {
        (Some(id_str), None) => {
            if id_str.len() > 18 || !id_str.bytes().all(|b| b.is_ascii_digit()) {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "script_bind_invalid_item_id",
                    format!("invalid workspace_item_id `{id_str}`: expected a decimal item id"),
                ));
            }
            let item_id = id_str.parse::<i64>().map_err(|_| {
                ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "script_bind_invalid_item_id",
                    format!("invalid workspace_item_id `{id_str}`"),
                )
            })?;
            BindTarget::WorkspaceItem(item_id)
        }
        (None, Some(path_str)) => BindTarget::ServerPath(path_str.to_string()),
        (Some(_), Some(_)) => {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "script_bind_invalid_request",
                "provide exactly one of workspace_item_id or server_path",
            ));
        }
        (None, None) => {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "script_bind_invalid_item_id",
                "missing workspace_item_id or server_path",
            ));
        }
    };

    let request_context = crate::capture_current_live_request_context(&state).await?;
    let session_dir =
        crate::router_v2::handlers::fs::active_session_dir_for_state(&state, Some(&request_context.session_id))
            .await;
    let workspace_root = state.current_workspace_root.clone();
    let db_override = state.workspace_db_path_override.clone();
    let policy = state.data_root_policy.clone();

    // 2. Resolve target path server-side, enforce DataRootPolicy, verify regular .py file, and hash.
    let (bound_path, disk_sha256) = tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
        let db_path = match db_override {
            Some(path) => path,
            None => fullmag_workspace::default_database_path().map_err(|error| {
                ApiError::internal(format!("cannot resolve workspace database path: {error}"))
            })?,
        };
        let canonical = match bind_target {
            BindTarget::WorkspaceItem(item_id) => {
                let (workspace, _) = fullmag_workspace::Workspace::open(&db_path).map_err(|error| {
                    ApiError::internal(format!("failed to open workspace database: {error}"))
                })?;
                let item = match workspace.find(item_id).map_err(|error| {
                    ApiError::internal(format!("failed to look up workspace item {item_id}: {error}"))
                })? {
                    Some(item) if !item.forgotten => item,
                    _ => {
                        return Err(ApiError::not_found_with_code(
                            "workspace_item_not_found",
                            format!("workspace script item `{item_id}` was not found"),
                        ));
                    }
                };
                if item.kind != fullmag_workspace::ItemKind::Script {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "script_bind_invalid_item_kind",
                        format!(
                            "workspace item `{item_id}` is not a script (kind: {})",
                            item.kind.as_str()
                        ),
                    ));
                }
                let path = PathBuf::from(&item.path);
                if !path.is_absolute()
                    || path
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir))
                {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "script_bind_invalid_path",
                        "workspace script item path is invalid",
                    ));
                }
                let is_py = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("py"));
                if !is_py {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "script_bind_invalid_path",
                        "workspace script item must refer to a .py script file",
                    ));
                }
                let meta = fs::symlink_metadata(&path).map_err(|error| {
                    ApiError::not_found_with_code(
                        "workspace_item_file_missing",
                        format!(
                            "bound script file for workspace item `{item_id}` is unavailable: {error}"
                        ),
                    )
                })?;
                if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::FORBIDDEN,
                        "script_path_read_only_in_container",
                        "workspace script item must refer to a regular non-symlink file",
                    ));
                }
                let canonical = fs::canonicalize(&path).map_err(|error| {
                    ApiError::internal(format!("failed to canonicalize bound script path: {error}"))
                })?;
                if policy.is_locked()
                    && !policy.is_path_within_policy(&canonical, session_dir.as_deref())
                {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::FORBIDDEN,
                        "path_outside_data_root",
                        format!(
                            "workspace script item `{item_id}` lies outside server DataRootPolicy"
                        ),
                    ));
                }
                canonical
            }
            BindTarget::ServerPath(raw_path) => {
                let resolved = policy.resolve_existing_entry(&raw_path, session_dir.as_deref())?;
                let canonical = resolved.canonical;
                let is_py = canonical
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("py"));
                if !is_py {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "script_bind_invalid_path",
                        "server_path must refer to a .py script file",
                    ));
                }
                let meta = fs::symlink_metadata(&canonical).map_err(|error| {
                    ApiError::not_found_with_code(
                        "file_not_found",
                        format!("script file '{}' is unavailable: {error}", canonical.display()),
                    )
                })?;
                if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::FORBIDDEN,
                        "script_path_read_only_in_container",
                        "server_path must refer to a regular non-symlink file",
                    ));
                }
                if let Ok((workspace, _)) = fullmag_workspace::Workspace::open(&db_path) {
                    let _ = workspace.record(&fullmag_workspace::RecordEvent::new(
                        fullmag_workspace::ItemKind::Script,
                        &canonical,
                        fullmag_workspace::EventKind::Open,
                        fullmag_workspace::Actor::Web,
                    ));
                }
                canonical
            }
        };
        let sha = crate::script::stream_sha256_regular_file(&canonical).map_err(|error| {
            ApiError::internal(format!("failed to hash bound script file: {error}"))
        })?;
        Ok((canonical, sha))
    })
    .await
    .map_err(|error| ApiError::internal(format!("script bind task failed: {error}")))??;

    // 3. Rebind active session atomically under session transition + write lock.
    let (
        session_id,
        run_id,
        script_binding_id,
        binding_revision,
        script_revision,
        disk_write_policy,
        scope_header,
    ) = {
        let _transition = state.current_live_session_transition.lock().await;
        let mut guard = state.current_live_state.write().await;
        let snapshot = guard
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            &request_context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
        if is_session_run_locked(snapshot) {
            return Err(ApiError::conflict_with_code(
                "accepted_execution_input_locked",
                "finish or stop the active run before rebinding the active script",
            ));
        }

        let bound_str = bound_path.display().to_string();
        snapshot.session.script_path = bound_str.clone();
        let prev_binding_rev = snapshot.binding_revision;
        let (binding_id, mut binding_rev) =
            snapshot.ensure_script_binding_identity(&workspace_root);
        if binding_rev == prev_binding_rev {
            snapshot.binding_revision = snapshot.binding_revision.saturating_add(1).max(1);
            binding_rev = snapshot.binding_revision;
        }
        snapshot.script_revision = snapshot.script_revision.saturating_add(1).max(1);
        let next_script_rev = snapshot.script_revision;
        if let Some(applied) = snapshot.applied_script.as_mut() {
            applied.disk_sha256_at_apply = Some(disk_sha256.clone());
        }
        disk::record_self_saved_script_sha256(
            &snapshot.session.session_id,
            &bound_path,
            &disk_sha256,
        );
        snapshot.state_version = snapshot.state_version.wrapping_add(1);

        let explicit_session_dir = crate::router_v2::handlers::fs::explicit_session_dir(snapshot);
        let origin = crate::script::script_origin_for_session(
            &workspace_root,
            explicit_session_dir.as_deref(),
            &bound_str,
        );
        let policy = crate::script::resolve_disk_write_policy(&workspace_root, &bound_path, origin);
        let scope = crate::current_live_publisher_scope_header(&state, snapshot);
        (
            snapshot.session.session_id.clone(),
            snapshot.run.as_ref().map(|r| r.run_id.clone()),
            binding_id,
            binding_rev,
            next_script_rev,
            policy,
            scope,
        )
    };

    // 4. Emit thin WS `Script` invalidation (zero script body).
    let _ = crate::publish_current_live_script_invalidation(
        &state,
        session_id,
        run_id,
        script_revision,
    )
    .await;

    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        session_scope::HEADER_NAME,
        axum::http::HeaderValue::from_str(&scope_header)
            .map_err(|error| ApiError::internal(error.to_string()))?,
    );

    Ok((
        resp_headers,
        Json(ScriptBindResponse {
            script_binding_id,
            binding_revision,
            script_revision,
            disk_sha256: Some(disk_sha256),
            disk_write_policy,
        }),
    ))
}

enum BindTarget {
    WorkspaceItem(i64),
    ServerPath(String),
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/model/script/save-as",
    request_body = ScriptSaveAsRequest,
    responses(
        (status = 200, description = "Overwrote existing script on server within DataRootPolicy", body = ScriptSaveAsResponse),
        (status = 201, description = "Created new script on server within DataRootPolicy", body = ScriptSaveAsResponse),
        (status = 400, description = "Missing x-fullmag-session-scope, oversized source, or non-.py target path"),
        (status = 403, description = "Authoring pin/CSRF check failed or target outside DataRootPolicy / read-only mount"),
        (status = 404, description = "No active workspace"),
        (status = 409, description = "Target already exists with overwrite=false, active run locked, or session context stale"),
    ),
    tag = "model"
)]
pub async fn save_script_as(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ScriptSaveAsRequest>,
) -> Result<(StatusCode, HeaderMap, Json<ScriptSaveAsResponse>), ApiError> {
    require_session_scope_header()?;
    verify_desktop_authoring_pin(&state, &headers)?;
    if req.source.len() > MAX_SCRIPT_SOURCE_BYTES {
        return Err(ApiError::bad_request(format!(
            "script_source_too_large: script exceeds {} byte limit",
            MAX_SCRIPT_SOURCE_BYTES
        )));
    }
    let trimmed_target = req.target_path.trim();
    if trimmed_target.is_empty() {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_script_path",
            "target_path must not be empty",
        ));
    }
    let is_py = std::path::Path::new(trimmed_target)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("py"));
    if !is_py {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_script_path",
            "target_path must end with .py",
        ));
    }

    let request_context = crate::capture_current_live_request_context(&state).await?;
    let workspace_root = state.current_workspace_root.clone();
    let session_dir = {
        let guard = state.current_live_state.read().await;
        let snapshot = guard
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            &request_context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
        if req.bind_session && is_session_run_locked(snapshot) {
            return Err(ApiError::conflict_with_code(
                "accepted_execution_input_locked",
                "finish or stop the active run before saving and rebinding the active script",
            ));
        }
        crate::router_v2::handlers::fs::snapshot_session_dir(snapshot)
    };

    let resolved = state
        .data_root_policy
        .resolve_new_target(trimmed_target, session_dir.as_deref())?;

    // Reject read-only container source root unless FULLMAG_SCRIPT_OUTPUT_ROOT remaps it.
    let container_ro_source = std::path::Path::new("/opt/fullmag/source");
    if std::env::var_os("FULLMAG_SCRIPT_OUTPUT_ROOT").is_none()
        && container_ro_source.is_dir()
        && crate::script::comparable_path(&resolved.full_target)
            .starts_with(crate::script::comparable_path(container_ro_source))
        && !crate::script::comparable_path(&resolved.full_target)
            .starts_with(crate::script::comparable_path(&workspace_root))
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "script_path_read_only_in_container",
            "cannot save script into read-only /opt/fullmag/source mount",
        ));
    }

    let canonical_lock_key = crate::script::comparable_path(&resolved.full_target);
    let path_mutex = script_save_mutex_for_path(&state, &canonical_lock_key);
    let _path_save_guard = path_mutex.lock().await;

    let parent_anchor = resolved.parent_canonical.clone();
    let full_target = resolved.full_target.clone();
    let source_for_save = req.source.clone();
    let overwrite = req.overwrite;
    let db_override = state.workspace_db_path_override.clone();

    let (canonical_saved, bytes_written, disk_sha256, existed_before, workspace_item_id) =
        tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
            let (anchored_dir, file_name) =
                disk::open_anchored_target_parent(&parent_anchor, &full_target, true)?;
            let existing = disk::read_existing_file_in_dir(&anchored_dir, &file_name)?;
            let existed_before = existing.is_some();
            if existed_before && !overwrite {
                return Err(ApiError::conflict_with_code(
                    "file_already_exists",
                    format!(
                        "script file '{}' already exists; set overwrite=true to replace it",
                        full_target.display()
                    ),
                ));
            }
            let line_ending = existing
                .as_deref()
                .map(disk::detect_line_ending_bytes)
                .unwrap_or_else(|| disk::detect_line_ending_bytes(source_for_save.as_bytes()));
            let encoded =
                disk::encode_utf8_no_bom_preserving_line_ending(&source_for_save, line_ending);
            disk::write_file_atomically_in_dir(&anchored_dir, &file_name, &encoded)?;
            let disk_sha256 = crate::script::sha256_hex(&encoded);
            let canonical_saved = fs::canonicalize(&full_target).unwrap_or(full_target);

            let db_path = match db_override {
                Some(path) => Ok(path),
                None => fullmag_workspace::default_database_path(),
            };
            let workspace_item_id = db_path
                .ok()
                .and_then(|path| fullmag_workspace::Workspace::open(&path).ok())
                .and_then(|(ws, _)| {
                    ws.record(&fullmag_workspace::RecordEvent::new(
                        fullmag_workspace::ItemKind::Script,
                        &canonical_saved,
                        fullmag_workspace::EventKind::Save,
                        fullmag_workspace::Actor::Web,
                    ))
                    .ok()
                })
                .map(|receipt| receipt.item_id.to_string());

            Ok((
                canonical_saved,
                encoded.len(),
                disk_sha256,
                existed_before,
                workspace_item_id,
            ))
        })
        .await
        .map_err(|error| ApiError::internal(format!("script save-as task failed: {error}")))??;

    let (
        session_id,
        run_id,
        script_binding_id,
        binding_revision,
        script_revision,
        disk_write_policy,
        scope_header,
    ) = {
        let _transition = state.current_live_session_transition.lock().await;
        let mut guard = state.current_live_state.write().await;
        let snapshot = guard
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            &request_context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
        let saved_str = canonical_saved.display().to_string();
        if req.bind_session {
            if is_session_run_locked(snapshot) {
                return Err(ApiError::conflict_with_code(
                    "accepted_execution_input_locked",
                    "finish or stop the active run before rebinding the active script",
                ));
            }
            snapshot.session.script_path = saved_str.clone();
            let prev_binding_rev = snapshot.binding_revision;
            let (binding_id, mut binding_rev) =
                snapshot.ensure_script_binding_identity(&workspace_root);
            if binding_rev == prev_binding_rev {
                snapshot.binding_revision = snapshot.binding_revision.saturating_add(1).max(1);
                binding_rev = snapshot.binding_revision;
            }
            snapshot.script_revision = snapshot.script_revision.saturating_add(1).max(1);
            let next_script_rev = snapshot.script_revision;
            if let Some(applied) = snapshot.applied_script.as_mut() {
                applied.disk_sha256_at_apply = Some(disk_sha256.clone());
            }
            disk::record_self_saved_script_sha256(
                &snapshot.session.session_id,
                &canonical_saved,
                &disk_sha256,
            );
            snapshot.state_version = snapshot.state_version.wrapping_add(1);
            let explicit_session_dir =
                crate::router_v2::handlers::fs::explicit_session_dir(snapshot);
            let origin = crate::script::script_origin_for_session(
                &workspace_root,
                explicit_session_dir.as_deref(),
                &saved_str,
            );
            let policy =
                crate::script::resolve_disk_write_policy(&workspace_root, &canonical_saved, origin);
            let scope = crate::current_live_publisher_scope_header(&state, snapshot);
            (
                snapshot.session.session_id.clone(),
                snapshot.run.as_ref().map(|r| r.run_id.clone()),
                binding_id,
                binding_rev,
                next_script_rev,
                policy,
                scope,
            )
        } else {
            let (binding_id, binding_rev) = snapshot.ensure_script_binding_identity(&workspace_root);
            let explicit_session_dir =
                crate::router_v2::handlers::fs::explicit_session_dir(snapshot);
            let origin = crate::script::script_origin_for_session(
                &workspace_root,
                explicit_session_dir.as_deref(),
                &saved_str,
            );
            let policy =
                crate::script::resolve_disk_write_policy(&workspace_root, &canonical_saved, origin);
            let scope = crate::current_live_publisher_scope_header(&state, snapshot);
            (
                snapshot.session.session_id.clone(),
                snapshot.run.as_ref().map(|r| r.run_id.clone()),
                binding_id,
                binding_rev,
                snapshot.script_revision,
                policy,
                scope,
            )
        }
    };

    if req.bind_session {
        let _ = crate::publish_current_live_script_invalidation(
            &state,
            session_id,
            run_id,
            script_revision,
        )
        .await;
    }

    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        session_scope::HEADER_NAME,
        axum::http::HeaderValue::from_str(&scope_header)
            .map_err(|error| ApiError::internal(error.to_string()))?,
    );
    let status = if existed_before {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };

    Ok((
        status,
        resp_headers,
        Json(ScriptSaveAsResponse {
            saved_path: canonical_saved.display().to_string(),
            workspace_item_id,
            bytes_written,
            disk_sha256,
            bound: req.bind_session,
            script_binding_id,
            binding_revision,
            script_revision,
            disk_write_policy,
        }),
    ))
}

// ─── Internal Security & Lock Helpers ───────────────────────────────────────

fn require_session_scope_header() -> Result<(), ApiError> {
    if session_scope::current_expected_session_scope().is_none() {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "missing_session_scope",
            "x-fullmag-session-scope header is required for script apply/restore",
        ));
    }
    Ok(())
}

fn constant_time_pin_eq(candidate: &str, expected: &str) -> bool {
    candidate.len() == expected.len()
        && candidate
            .bytes()
            .zip(expected.bytes())
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

fn header_matches_authoring_pin(headers: &HeaderMap, expected: &str) -> bool {
    if compute_operator_auth::is_authorized(headers, Some(expected)) {
        return true;
    }
    headers
        .get(AUTHORING_PIN_HEADER)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|candidate| constant_time_pin_eq(candidate, expected))
}

fn verify_desktop_authoring_pin(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    if let Some(expected_pin) = state.script_authoring_pin.as_deref() {
        if header_matches_authoring_pin(headers, expected_pin) {
            return Ok(());
        }
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "script_authoring_pin_required",
            "script authoring pin is required to execute script authoring mutations",
        ));
    }
    if state.server_config.server_mode.is_remote() {
        if state.server_config.auth_required {
            // Request already passed bearer_auth_middleware with FULLMAG_API_AUTH_TOKEN.
            return Ok(());
        }
        if let Some(expected) = state.local_compute_operator_token.as_deref() {
            if header_matches_authoring_pin(headers, expected) {
                return Ok(());
            }
        }
        if state.server_config.allow_insecure_no_auth {
            return crate::router_v2::middleware::auth::verify_remote_csrf_origin(
                headers,
                &state.server_config.cors_allow_origins,
            );
        }
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "script_authoring_pin_required",
            "remote script authoring requires Bearer auth, operator token, or same-origin insecure-no-auth mode",
        ));
    }
    if state.docker_dev_browser_script_authoring {
        return Ok(());
    }
    let Some(expected) = state.local_compute_operator_token.as_deref() else {
        return Ok(());
    };
    if header_matches_authoring_pin(headers, expected) {
        return Ok(());
    }
    Err(ApiError::with_status_and_code(
        StatusCode::FORBIDDEN,
        "script_authoring_pin_required",
        "desktop/Tauri session authoring pin is required to execute script apply",
    ))
}

fn is_session_run_locked(snapshot: &SessionStateResponse) -> bool {
    let run_active = snapshot.run.as_ref().is_some_and(|run| {
        !matches!(
            run.status.as_str(),
            "completed"
                | "succeeded"
                | "failed"
                | "cancelled"
                | "stopped"
                | "closed"
                | "waiting_for_compute"
                | "waiting_for_solve"
        )
    });
    snapshot.runtime_status.is_busy || snapshot.runtime_status.code == "paused" || run_active
}

fn script_save_mutex_for_path(
    state: &AppState,
    canonical_target: &std::path::Path,
) -> Arc<tokio::sync::Mutex<()>> {
    let mut map = state
        .script_save_locks
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if map.len() >= 256 && !map.contains_key(canonical_target) {
        map.retain(|_, lock| Arc::strong_count(lock) > 1);
    }
    Arc::clone(
        map.entry(canonical_target.to_path_buf())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
    )
}

fn resolve_save_target_with_anchor(
    workspace_root: &std::path::Path,
    session_id: &str,
    session_script_path: &str,
    origin: &str,
    target: ScriptSaveTarget,
) -> Result<(PathBuf, PathBuf, bool), ApiError> {
    if target == ScriptSaveTarget::ManagedCopy {
        let base = if session_script_path.is_empty() {
            workspace_root.join("scene_document.py")
        } else {
            PathBuf::from(session_script_path)
        };
        let copy = crate::script::managed_export_copy_path(workspace_root, session_id, &base);
        let canonical_ws = crate::script::comparable_path(workspace_root);
        let canonical_copy = crate::script::comparable_path(&copy);
        if !canonical_copy.starts_with(&canonical_ws) {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "script_path_read_only_in_container",
                "managed export copy path escaped workspace root",
            ));
        }
        return Ok((copy, workspace_root.to_path_buf(), true));
    }

    if origin == crate::script::SCRIPT_ORIGIN_NONE || session_script_path.is_empty() {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "host_dialog_required",
            "session has no bound script file; save through host dialog or managed_copy",
        ));
    }

    let script_path = PathBuf::from(session_script_path);
    if origin == crate::script::SCRIPT_ORIGIN_GENERATED {
        if script_path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "script_path_read_only_in_container",
                "generated script path may not contain parent traversal (`..`)",
            ));
        }
        let canonical_ws = crate::script::comparable_path(workspace_root);
        let canonical_target = crate::script::comparable_path(&script_path);
        let anchor = if canonical_target.starts_with(&canonical_ws) {
            workspace_root.to_path_buf()
        } else {
            script_path
                .parent()
                .map(PathBuf::from)
                .unwrap_or_else(|| workspace_root.to_path_buf())
        };
        return Ok((script_path, anchor, true));
    }

    // `user_file`: enforce policy & Docker container containment (Review Focus #4).
    let policy = crate::script::resolve_disk_write_policy(workspace_root, &script_path, origin);
    if policy == DiskWritePolicy::HostDialogRequired {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "host_dialog_required",
            "saving this user script requires the desktop host file dialog",
        ));
    }
    let resolved = crate::session_persistence::resolve_script_save_target(&script_path)?;
    if let Some(output_root) = std::env::var_os("FULLMAG_SCRIPT_OUTPUT_ROOT").map(PathBuf::from) {
        return Ok((resolved, output_root, true));
    }
    let parent = resolved
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| ApiError::bad_request("script save target has no parent directory"))?;
    Ok((resolved, parent, false))
}

/// Results definitions are edited independently of the paired script history.
fn restore_scene_with_current_analysis(mut historical: SceneDocument, current: &SceneDocument) -> SceneDocument {
    historical.analysis = current.analysis.clone();
    historical
}

#[cfg(test)]
mod scene_analysis_restore_tests {
    use super::*;

    #[test]
    fn paired_restore_keeps_current_texture_analysis_including_explicit_clear() {
        let historical: SceneDocument = serde_json::from_value(serde_json::json!({
            "version": "scene.v2", "revision": 1,
            "analysis": {"postprocessing_definitions": [{
                "definition_id": "old", "revision": 1, "module_id": "analysis.test",
                "module_version": "1", "definition_schema": "analysis.test.v1",
                "node_kind": "analysis.test.recipe", "label": "Old",
                "data_ref": {"run_id": "run", "dataset_id": "data", "dataset_revision": "1"},
                "settings": {"value": 1}
            }]}
        })).unwrap();
        let mut current = historical.clone();
        current.revision = 2;
        current.analysis.postprocessing_definitions[0].definition_id = "new".into();
        let restored = restore_scene_with_current_analysis(historical.clone(), &current);
        assert_eq!(restored.revision, 1);
        assert_eq!(restored.analysis, current.analysis);
        current.analysis = Default::default();
        assert!(restore_scene_with_current_analysis(historical, &current).analysis.is_empty());
    }
}
