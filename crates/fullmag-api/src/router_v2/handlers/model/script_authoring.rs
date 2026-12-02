//! Bidirectional Python script authoring endpoints and DSL schema catalog (ADR 0090).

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

/// Optional desktop host capability header accepted alongside `Authorization: Bearer`
/// when `AppState::local_compute_operator_token` is configured (Tauri session pin).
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
        contract_version: "script-authoring-capabilities.v1".to_string(),
        dsl_schema_version: "dsl_schema.v1".to_string(),
        dsl_schema_endpoint: "/v2/platform/dsl-schema".to_string(),
        surgical_sync: true,
        cst_analysis: true,
        paired_restore: true,
        authoritative_s2_compute: true,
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

/// Atomic non-executing server-side paired Undo/Redo restore request (ADR 0090 / R1).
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
        (status = 400, description = "Invalid patch payload or oversized source"),
        (status = 404, description = "No active workspace or requested scene revision evicted from 32-rev ring buffer"),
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
    let _request_context = crate::capture_current_live_request_context(&state).await?;
    let cached = cached_enriched_dsl_schema()?;

    // Resolve source text, bindings, and optional base/target scenes from session state.
    let (
        source,
        script_path_opt,
        script_revision,
        applied_bindings,
        applied_sha,
        base_scene_opt,
        target_scene_opt,
        resolved_base_rev,
        resolved_target_rev,
    ) = {
        let guard = state.current_live_state.read().await;
        let snapshot = guard
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        let path_str = snapshot.session.script_path.trim();
        let path_opt = (!path_str.is_empty()).then(|| path_str.to_string());
        let applied_sha = snapshot
            .applied_script
            .as_ref()
            .map(|a| a.source_sha256.clone());
        let applied_bindings = snapshot
            .applied_script
            .as_ref()
            .map(|a| a.bindings.clone())
            .unwrap_or_default();

        let source_opt = req
            .source
            .clone()
            .or_else(|| snapshot.applied_script.as_ref().map(|a| a.source.clone()));

        let need_scene_diff = req.ops.is_empty()
            && req.proposed_target_paths.is_empty()
            && (req.proposed_target_scene.is_some() || req.target_scene_revision.is_some());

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

            let requested_base_rev = req
                .base_scene_revision
                .or_else(|| snapshot.applied_script.as_ref().map(|a| a.scene_revision))
                .or_else(|| snapshot.scene_document.as_ref().map(|s| s.revision));

            let base_scene = match requested_base_rev {
                Some(rev) => snapshot
                    .scene_revision_in_history(rev)
                    .cloned()
                    .ok_or_else(|| {
                        ApiError::not_found_with_code(
                            "scene_revision_not_in_history",
                            format!(
                                "base_scene_revision {rev} is not in the active 32-revision ring buffer"
                            ),
                        )
                    })?,
                None => {
                    return Err(ApiError::bad_request(
                        "no base SceneDocument available to compute surgical diff",
                    ));
                }
            };
            let b_rev = Some(base_scene.revision);
            let t_rev = Some(target_scene.revision);
            (Some(base_scene), Some(target_scene), b_rev, t_rev)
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

    let patched_source_sha256 = result
        .patched_source
        .as_ref()
        .map(|s| crate::script::sha256_hex(s.as_bytes()));

    Ok(Json(ScriptPatchResponse {
        result,
        derived_ops: ops,
        source_sha256,
        patched_source_sha256,
        script_revision,
        base_scene_revision: resolved_base_rev,
        target_scene_revision: resolved_target_rev,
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

    // 5. Verify binding identity, binding_revision, and optimistic revisions before running Python.
    let (logical_script_path, expected_binding_id, expected_binding_rev) = {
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
        let trimmed = snapshot.session.script_path.trim();
        let logical_path = if trimmed.is_empty() {
            workspace_root.join("scene_document.py")
        } else {
            PathBuf::from(trimmed)
        };
        (logical_path, binding_id, binding_rev)
    };

    // 6. Execute fast `export-scene-document --source-snapshot --with-provenance` off the state lock.
    let source_for_exec = req.source.clone();
    let logical_for_exec = logical_script_path.clone();
    let ws_for_exec = workspace_root.clone();
    let (mut lowered_scene, runtime_trace, disk_sha256, dependency_fingerprints) =
        tokio::task::spawn_blocking(move || -> Result<_, ApiError> {
            let (scene, trace) = crate::script::export_scene_document_from_source_snapshot(
                &repo_root,
                &ws_for_exec,
                &logical_for_exec,
                source_for_exec.as_bytes(),
            )?;
            let disk_sha = if logical_for_exec.is_file() {
                fs::read(&logical_for_exec)
                    .ok()
                    .map(|bytes| crate::script::sha256_hex(&bytes))
            } else {
                None
            };
            let deps = diff::collect_dependency_fingerprints(
                &scene,
                &trace,
                &source_for_exec,
                &logical_for_exec,
            );
            Ok((scene, trace, disk_sha, deps))
        })
        .await
        .map_err(|error| ApiError::internal(format!("script apply task failed: {error}")))??;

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

    // 8. Commit S3 (`SceneDocument`) + S2_applied (`AppliedScriptSnapshot`) atomically.
    let (
        scene_revision,
        script_revision,
        realtime_snapshot,
        display_revision,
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
        // Re-check binding identity and optimistic revisions under the write lock (no TOCTOU).
        let (cur_binding_id, cur_binding_rev) =
            snapshot.ensure_script_binding_identity(&workspace_root);
        if cur_binding_id != expected_binding_id || cur_binding_rev != expected_binding_rev {
            return Err(ApiError::conflict_with_code(
                "script_binding_changed",
                "active script binding changed while applying script; re-confirm consent",
            ));
        }
        if let Some(base_rev) = req.base_scene_revision {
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
        if let Some(exp_script_rev) = req.expected_script_revision {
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

        // Preserve session scene id when present so downstream consumers stay bound.
        if let Some(prev) = snapshot.scene_document.as_ref() {
            if lowered_scene.scene.id.trim().is_empty() && !prev.scene.id.trim().is_empty() {
                lowered_scene.scene.id = prev.scene.id.clone();
            }
        }
        lowered_scene.version = "scene.v2".to_string();

        // Check active run lock (ADR 0053 F8 — blocks physical mutations during active run).
        let retired = enforce_run_lock_for_scene_mutation(&state, snapshot, &lowered_scene).await?;
        if retired {
            apply_superseded_run_retirement(snapshot);
        }

        let previous_scene = snapshot.scene_document.clone();
        let next_scene_rev = previous_scene
            .as_ref()
            .map(|prev| prev.revision.saturating_add(1))
            .unwrap_or(1);
        lowered_scene.revision = next_scene_rev;

        if snapshot.scene_history.is_empty() {
            if let Some(prev) = previous_scene.as_ref() {
                snapshot.record_scene_history(prev.clone());
            }
        }
        snapshot.record_scene_history(lowered_scene.clone());

        let region_impact = previous_scene
            .as_ref()
            .map(|before| {
                fullmag_authoring::classify_region_realization_impact(before, &lowered_scene)
            })
            .unwrap_or(fullmag_authoring::RegionRealizationImpact {
                topology: true,
                membership: true,
                coefficients: true,
                initial_state: true,
            });
        snapshot.region_realization_revisions =
            snapshot.region_realization_revisions.advance(region_impact);
        snapshot.builder_adapter =
            fullmag_authoring::scene_document_to_script_builder(&lowered_scene).ok();
        snapshot.scene_document = Some(lowered_scene);
        snapshot.script_revision = snapshot.script_revision.saturating_add(1).max(1);
        let next_script_rev = snapshot.script_revision;

        snapshot.applied_script = Some(AppliedScriptSnapshot {
            source: req.source.clone(),
            source_sha256: source_sha256.clone(),
            disk_sha256_at_apply: disk_sha256.clone(),
            scene_revision: next_scene_rev,
            bindings: bindings.clone(),
            runtime_trace,
            unpatched_scene_drift: false,
            dependency_fingerprints: dependency_fingerprints.clone(),
        });
        snapshot.record_script_restore_snapshot(PairedScriptRestoreSnapshot {
            scene_revision: next_scene_rev,
            script_revision: next_script_rev,
            source: req.source.clone(),
            source_sha256: source_sha256.clone(),
            bindings: bindings.clone(),
        });
        snapshot.state_version = snapshot.state_version.wrapping_add(1);

        let scope = crate::current_live_publisher_scope_header(&state, snapshot);
        let display_rev = snapshot.display_selection.revision;
        (
            next_scene_rev,
            next_script_rev,
            snapshot.clone(),
            display_rev,
            scope,
        )
    };

    // 9. Emit thin WS invalidation for both SceneDocument and Script (zero script body).
    let realtime_state =
        crate::current_live_realtime_state_from_snapshot(&state, &realtime_snapshot, display_revision)
            .await;
    let _ = crate::publish_current_live_realtime_batch_changed(&state, &realtime_state, false, 0)
        .await;

    let unsaved_to_disk = disk_sha256.as_deref() != Some(source_sha256.as_str());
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

    let (session_id, run_id, session_script_path, origin, disk_sha_at_apply, applied_sha) = {
        let guard = state.current_live_state.read().await;
        let snapshot = guard
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            &request_context,
            state.current_live_session_epoch.load(Ordering::Acquire),
        )?;
        let trimmed = snapshot.session.script_path.trim().to_string();
        let origin = crate::script::script_origin(&workspace_root, &trimmed);
        let disk_at_apply = snapshot
            .applied_script
            .as_ref()
            .and_then(|a| a.disk_sha256_at_apply.clone());
        let applied_sha = snapshot
            .applied_script
            .as_ref()
            .map(|a| a.source_sha256.clone());
        (
            snapshot.session.session_id.clone(),
            snapshot.run.as_ref().map(|r| r.run_id.clone()),
            trimmed,
            origin,
            disk_at_apply,
            applied_sha,
        )
    };

    // Resolve server-owned save target path (R2: never accepts renderer-supplied path).
    let target_path = resolve_save_target_path(
        &workspace_root,
        &session_script_path,
        origin,
        req.target,
    )?;

    let source_for_save = req.source.clone();
    let expected_disk_sha = req.expected_disk_sha256.clone();
    let force_overwrite = req.force_overwrite;
    let save_target = req.target;
    let ws_for_save = workspace_root.clone();
    let target_for_save = target_path.clone();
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
        let (line_ending, backup_path) = if target_for_save.is_file() {
            let existing_bytes = fs::read(&target_for_save).map_err(|error| {
                ApiError::internal(format!(
                    "failed to read existing script '{}': {error}",
                    target_for_save.display()
                ))
            })?;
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
            let backup =
                disk::create_timestamped_script_backup(&ws_for_save, &target_for_save, &existing_bytes)?;
            (detected, Some(backup.display().to_string()))
        } else {
            (disk::detect_line_ending_bytes(source_for_save.as_bytes()), None)
        };

        let encoded =
            disk::encode_utf8_no_bom_preserving_line_ending(&source_for_save, line_ending);
        disk::write_file_atomically(&target_for_save, &encoded)?;
        let new_sha = crate::script::sha256_hex(&encoded);
        let disk_drift = match save_target {
            ScriptSaveTarget::SessionScript => false,
            ScriptSaveTarget::ManagedCopy => {
                let current_session_disk_sha = session_script_for_drift
                    .as_ref()
                    .filter(|path| path.is_file())
                    .and_then(|path| fs::read(path).ok())
                    .map(|bytes| crate::script::sha256_hex(&bytes));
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
            backup_path,
            preserved_line_ending,
            disk_drift,
        } => {
            let script_revision = {
                let mut guard = state.current_live_state.write().await;
                let snapshot = guard
                    .as_mut()
                    .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
                if snapshot.session.session_id != session_id {
                    return Err(ApiError::conflict("session changed during script save"));
                }
                if req.target == ScriptSaveTarget::SessionScript {
                    if let Some(applied) = snapshot.applied_script.as_mut() {
                        applied.disk_sha256_at_apply = Some(new_disk_sha256.clone());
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

            let unsaved_to_disk = match req.target {
                ScriptSaveTarget::SessionScript => applied_sha
                    .as_deref()
                    .is_some_and(|sha| sha != new_disk_sha256),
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
    let cached = cached_enriched_dsl_schema()?;
    let workspace_root = state.current_workspace_root.clone();

    // Pre-parse explicit `scene_document` outside the lock if provided.
    let parsed_explicit_scene = req
        .scene_document
        .as_ref()
        .map(|val| {
            serde_json::from_value::<SceneDocument>(val.clone())
                .map_err(|error| ApiError::bad_request(format!("invalid scene_document: {error}")))
        })
        .transpose()?;

    // 3. Atomic restore of S3 + S2_applied under write lock (ZERO Python execution!).
    let (
        next_scene_rev,
        next_script_rev,
        script_binding_id,
        binding_revision,
        bindings,
        disk_path_opt,
        disk_sha_at_apply,
        realtime_snapshot,
        display_revision,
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

        let mut target_scene = if let Some(target_rev) = req.target_scene_revision {
            snapshot
                .scene_revision_in_history(target_rev)
                .cloned()
                .or_else(|| parsed_explicit_scene.clone())
                .ok_or_else(|| {
                    ApiError::not_found_with_code(
                        "scene_revision_not_in_history",
                        format!(
                            "target_scene_revision {target_rev} is not available in the 32-revision ring buffer"
                        ),
                    )
                })?
        } else if let Some(explicit) = parsed_explicit_scene {
            explicit
        } else {
            return Err(ApiError::bad_request(
                "restore requires either target_scene_revision or scene_document",
            ));
        };
        target_scene.version = "scene.v2".to_string();

        // Check active run lock (ADR 0053 F8).
        let retired = enforce_run_lock_for_scene_mutation(&state, snapshot, &target_scene).await?;
        if retired {
            apply_superseded_run_retirement(snapshot);
        }

        let script_path_trimmed = snapshot.session.script_path.trim().to_string();
        let path_opt = (!script_path_trimmed.is_empty()).then(|| PathBuf::from(&script_path_trimmed));

        // Restore historical bindings from request, paired history, or fast pure-Rust CST.
        let restored_bindings = if let Some(provided) = req.bindings {
            provided
        } else if let Some(hist) = snapshot
            .script_restore_history
            .iter()
            .rev()
            .find(|entry| entry.source_sha256 == computed_sha)
        {
            hist.bindings.clone()
        } else {
            analyze_script_with_path(
                &req.applied_source,
                (!script_path_trimmed.is_empty()).then_some(script_path_trimmed.as_str()),
                None,
                &cached.schema,
                None,
            )
            .bindings
        };

        let previous_scene = snapshot.scene_document.clone();
        let next_scene_rev = req.expected_scene_revision.saturating_add(1);
        target_scene.revision = next_scene_rev;

        if snapshot.scene_history.is_empty() {
            if let Some(prev) = previous_scene.as_ref() {
                snapshot.record_scene_history(prev.clone());
            }
        }
        snapshot.record_scene_history(target_scene.clone());

        let region_impact = previous_scene
            .as_ref()
            .map(|before| {
                fullmag_authoring::classify_region_realization_impact(before, &target_scene)
            })
            .unwrap_or(fullmag_authoring::RegionRealizationImpact {
                topology: true,
                membership: true,
                coefficients: true,
                initial_state: true,
            });
        snapshot.region_realization_revisions =
            snapshot.region_realization_revisions.advance(region_impact);
        snapshot.builder_adapter =
            fullmag_authoring::scene_document_to_script_builder(&target_scene).ok();
        snapshot.scene_document = Some(target_scene);

        let (binding_id, binding_rev) = snapshot.ensure_script_binding_identity(&workspace_root);
        snapshot.script_revision = snapshot.script_revision.saturating_add(1).max(1);
        let next_script_rev = snapshot.script_revision;

        let prev_disk_at_apply = snapshot
            .applied_script
            .as_ref()
            .and_then(|a| a.disk_sha256_at_apply.clone());
        let prev_deps = snapshot
            .applied_script
            .as_ref()
            .map(|a| a.dependency_fingerprints.clone())
            .unwrap_or_default();
        snapshot.applied_script = Some(AppliedScriptSnapshot {
            source: req.applied_source.clone(),
            source_sha256: computed_sha.clone(),
            disk_sha256_at_apply: prev_disk_at_apply.clone(),
            scene_revision: next_scene_rev,
            bindings: restored_bindings.clone(),
            runtime_trace: Vec::new(),
            unpatched_scene_drift: false,
            dependency_fingerprints: prev_deps,
        });
        snapshot.record_script_restore_snapshot(PairedScriptRestoreSnapshot {
            scene_revision: next_scene_rev,
            script_revision: next_script_rev,
            source: req.applied_source.clone(),
            source_sha256: computed_sha.clone(),
            bindings: restored_bindings.clone(),
        });
        snapshot.state_version = snapshot.state_version.wrapping_add(1);

        let scope = crate::current_live_publisher_scope_header(&state, snapshot);
        let display_rev = snapshot.display_selection.revision;
        (
            next_scene_rev,
            next_script_rev,
            binding_id,
            binding_rev,
            restored_bindings,
            path_opt,
            prev_disk_at_apply,
            snapshot.clone(),
            display_rev,
            scope,
        )
    };

    // Hash backing disk file (if any) without holding locks.
    let disk_sha256 = if let Some(path) = disk_path_opt {
        tokio::task::spawn_blocking(move || {
            path.is_file()
                .then(|| fs::read(&path).ok().map(|b| crate::script::sha256_hex(&b)))
                .flatten()
        })
        .await
        .ok()
        .flatten()
    } else {
        None
    };

    // 4. Emit thin WS invalidation for both SceneDocument and Script (zero script body).
    let realtime_state =
        crate::current_live_realtime_state_from_snapshot(&state, &realtime_snapshot, display_revision)
            .await;
    let _ = crate::publish_current_live_realtime_batch_changed(&state, &realtime_state, false, 0)
        .await;

    let unsaved_to_disk = disk_sha256.as_deref() != Some(computed_sha.as_str());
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

fn verify_desktop_authoring_pin(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    let Some(expected) = state.local_compute_operator_token.as_deref() else {
        return Ok(());
    };
    if compute_operator_auth::is_authorized(headers, Some(expected)) {
        return Ok(());
    }
    let pin_matches = headers
        .get(AUTHORING_PIN_HEADER)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|candidate| {
            candidate.len() == expected.len()
                && candidate
                    .bytes()
                    .zip(expected.bytes())
                    .fold(0u8, |diff, (a, b)| diff | (a ^ b))
                    == 0
        });
    if pin_matches {
        return Ok(());
    }
    Err(ApiError::with_status_and_code(
        StatusCode::FORBIDDEN,
        "script_authoring_pin_required",
        "desktop/Tauri session authoring pin is required to execute script apply",
    ))
}

async fn enforce_run_lock_for_scene_mutation(
    state: &AppState,
    snapshot: &SessionStateResponse,
    next_scene: &SceneDocument,
) -> Result<bool, ApiError> {
    let retired = crate::live_execution_binding::validate_active_scene_mutation(
        state, snapshot, next_scene, false,
    )
    .await?;
    let physical_changed = snapshot.scene_document.as_ref().is_none_or(|before| {
        fullmag_authoring::scene_execution_input_identity(before)
            .ok()
            .zip(fullmag_authoring::scene_execution_input_identity(next_scene).ok())
            .is_none_or(|(b, a)| b != a)
    });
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
    if physical_changed
        && (snapshot.runtime_status.is_busy
            || snapshot.runtime_status.code == "paused"
            || run_active)
    {
        return Err(ApiError::conflict_with_code(
            "accepted_execution_input_locked",
            "finish or stop the active run before changing geometry, materials, initial state, stages, runtime, or outputs; your buffer remains intact",
        ));
    }
    Ok(retired)
}

fn apply_superseded_run_retirement(target: &mut SessionStateResponse) {
    if let Some(run) = target.run.as_mut() {
        target.preclaim_cancelled_run_id = Some(run.run_id.clone());
        run.status = "cancelled".into();
    }
    target.session.status = "awaiting_command".into();
    target.session.finished_at_unix_ms = 0;
    target.stage_execution = None;
    target.simulation_preparation = None;
    if let Some(live) = target.live_state.as_mut() {
        live.status = "awaiting_command".into();
    }
    crate::session::refresh_runtime_status(target);
}

fn resolve_save_target_path(
    workspace_root: &std::path::Path,
    session_script_path: &str,
    origin: &str,
    target: ScriptSaveTarget,
) -> Result<PathBuf, ApiError> {
    if target == ScriptSaveTarget::ManagedCopy {
        let base = if session_script_path.is_empty() {
            workspace_root.join("scene_document.py")
        } else {
            PathBuf::from(session_script_path)
        };
        let copy = crate::script::managed_export_copy_path(workspace_root, &base);
        let canonical_ws = crate::script::comparable_path(workspace_root);
        let canonical_copy = crate::script::comparable_path(&copy);
        if !canonical_copy.starts_with(&canonical_ws) {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "script_path_read_only_in_container",
                "managed export copy path escaped workspace root",
            ));
        }
        return Ok(copy);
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
        return Ok(script_path);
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
    crate::session_persistence::resolve_script_save_target(&script_path)
}
