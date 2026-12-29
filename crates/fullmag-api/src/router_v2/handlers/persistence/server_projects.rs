//! Server-side `.fms` project I/O handlers (`/v2/persistence/projects/*`) and
//! streaming session archive upload (`/v2/persistence/imports/upload`).
//!
//! All project reads and commits go exclusively through
//! `ProjectApplication<FileProjectRepository>` (ADR 0033 amendment), jailed by
//! `DataRootPolicy`, without starting any Python process, solver, or runtime session
//! (ADR 0033, ADR 0039, ADR 0091 R1).

mod support;
mod transfer;

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use chrono::{SecondsFormat, Utc};
use fullmag_application::{
    CommitOverwritePolicy, CreateProjectRequest, FileProjectRepository, OpaqueDocument,
    ProjectApplication, ProjectId, ProjectRepository, ProjectSource, ProjectTarget,
    RawJsonEnvelope, SaveAsProjectRequest, SaveProjectRequest,
};
use fullmag_authoring::{validate_scene_document_for_authoring, SceneDocument};
use fullmag_workspace_inspect::provenance::{
    record_preview, record_run, set_document, PROVENANCE_PATH, THUMBNAIL_PATH,
};
use serde_json::Value;

use crate::data_root::{is_symlink_or_reparse, DataRootPolicy};
use crate::error::ApiError;
use crate::imported_geometry_sources;
use crate::resource_limits::{DISK_SCRIPT_IMPORT_MAX_BYTES, PROJECT_ARCHIVE_MAX_BYTES};
use crate::router_v2::handlers::fs::active_session_dir_for_state;
use crate::router_v2::handlers::workspace_limits::workspace_db_path;
use crate::schemas::server_projects::{
    ProjectServerRecordOutcomeRequest, ProjectServerSaveRequest, ProjectServerSaveResource,
    ServerProjectDocumentResource, ServerProjectOpenPathRequest,
    SessionArchiveRequiresImportErrorResource,
};
use crate::types::AppState;

pub(crate) use support::{
    cleanup_expired_server_project_staging, resolve_staged_import_path,
    validate_staged_import_token, PROJECT_UPLOADS_SUBDIR, STAGED_IMPORTS_SUBDIR,
};
pub use transfer::*;
use support::{
    apply_applied_source_preserving_archival, decode_and_validate_preview, ensure_fms_extension,
    finalize_stamped_draft, inspect_fms_zip_kind, map_server_application_error, open_file_nofollow,
    open_server_project_blocking, record_workspace_project_run, record_workspace_project_save,
    resolve_project_path_or_item, save_receipt_to_resource,
    session_archive_requires_import_response, stored_opaque_doc, FmsArchiveKind,
};

/// `POST /v2/persistence/projects/open-path`
#[utoipa::path(
    post,
    path = "/v2/persistence/projects/open-path",
    request_body = ServerProjectOpenPathRequest,
    responses(
        (status = 200, description = "Opened and validated server-side .fms project document", body = ServerProjectDocumentResource),
        (status = 400, description = "Invalid project selector or invalid project document"),
        (status = 403, description = "Requested path lies outside DataRootPolicy"),
        (status = 404, description = "Project file or workspace item not found"),
        (status = 413, description = "Project archive exceeds size limit"),
        (status = 422, description = "Archive is a pure session archive and must be imported as a session", body = SessionArchiveRequiresImportErrorResource),
    ),
    tag = "persistence"
)]
pub async fn open_project_path(
    State(state): State<Arc<AppState>>,
    Json(request): Json<ServerProjectOpenPathRequest>,
) -> Result<Response, ApiError> {
    let policy = state.data_root_policy.clone();
    let max_upload_bytes = state.server_config.max_upload_bytes;
    let workspace_root = state.current_workspace_root.clone();
    let db_path = workspace_db_path(&state)?;
    let session_dir = active_session_dir_for_state(&state, None).await;

    tokio::task::spawn_blocking(move || {
        let (canonical, item_id) = resolve_project_path_or_item(
            &policy,
            &db_path,
            request.path.as_deref(),
            request.workspace_item_id.as_deref(),
            session_dir.as_deref(),
        )?;
        let display_path = canonical.display().to_string();
        if inspect_fms_zip_kind(&canonical)? == FmsArchiveKind::PureSession {
            return Ok(session_archive_requires_import_response(
                Some(display_path),
                None,
            ));
        }
        let resource = open_server_project_blocking(
            &canonical,
            Some(display_path),
            item_id,
            request.include_archive_base64,
            max_upload_bytes,
            &workspace_root,
            Some(&db_path),
        )?;
        Ok((StatusCode::OK, Json(resource)).into_response())
    })
    .await
    .map_err(|error| ApiError::internal(format!("open project task failed: {error}")))?
}

/// `POST /v2/persistence/projects/save`
#[utoipa::path(
    post,
    path = "/v2/persistence/projects/save",
    request_body = ProjectServerSaveRequest,
    responses(
        (status = 200, description = "Updated existing server-side .fms project file", body = ProjectServerSaveResource),
        (status = 201, description = "Created new server-side .fms project file", body = ProjectServerSaveResource),
        (status = 400, description = "Invalid scene document, target path, or archive"),
        (status = 403, description = "Target or source path lies outside DataRootPolicy or is read-only"),
        (status = 409, description = "File already exists, revision/identity conflict, target read-only/non-project, or writer lock busy"),
    ),
    tag = "persistence"
)]
pub async fn save_project_server(
    State(state): State<Arc<AppState>>,
    Json(request): Json<ProjectServerSaveRequest>,
) -> Result<(StatusCode, Json<ProjectServerSaveResource>), ApiError> {
    let policy = state.data_root_policy.clone();
    let author_identity = state.server_config.author_identity.clone();
    let db_path = workspace_db_path(&state)?;
    let session_dir = active_session_dir_for_state(&state, None).await;
    let base_stl_roots = imported_geometry_sources::allowed_stl_roots(
        &state,
        session_dir
            .as_ref()
            .map(std::slice::from_ref)
            .unwrap_or(&[]),
    );

    let (saved, scene) = tokio::task::spawn_blocking(move || {
        save_project_server_blocking(
            request,
            &policy,
            &author_identity,
            &db_path,
            session_dir.as_deref(),
            base_stl_roots,
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("save project task failed: {error}")))??;
    if let Ok(scene) = serde_json::from_value::<SceneDocument>(scene) {
        crate::scene_draft::mark_saved_in_sessions(&state, &scene).await;
    }
    Ok(saved)
}

fn parse_save_inputs(
    request: &mut ProjectServerSaveRequest,
) -> Result<(Option<(Value, SceneDocument)>, Option<Vec<u8>>, Option<ProjectId>), ApiError> {
    let parsed_scene = if let Some(scene_map) = request.scene_document.take() {
        let scene_value = Value::Object(scene_map.into_iter().collect());
        if scene_value.get("version").and_then(Value::as_str) != Some("scene.v2") {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_scene_document",
                "scene_document.version must explicitly be scene.v2",
            ));
        }
        let scene_doc: SceneDocument =
            serde_json::from_value(scene_value.clone()).map_err(|error| {
                ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "invalid_scene_document",
                    format!("invalid scene_document: {error}"),
                )
            })?;
        validate_scene_document_for_authoring(&scene_doc).map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_scene_document",
                format!("invalid scene_document: {error}"),
            )
        })?;
        Some((scene_value, scene_doc))
    } else {
        None
    };

    let applied_source_bytes = if let Some(raw) = request.applied_source.take() {
        if raw.contains('\0') {
            return Err(ApiError::bad_request(
                "applied_source must not contain NUL bytes",
            ));
        }
        let bytes = raw.into_bytes();
        if bytes.is_empty() || bytes.len() as u64 > DISK_SCRIPT_IMPORT_MAX_BYTES {
            return Err(ApiError::bad_request(format!(
                "applied_source must be non-empty and within {DISK_SCRIPT_IMPORT_MAX_BYTES} bytes"
            )));
        }
        Some(bytes)
    } else {
        None
    };

    let expected_project_id = request
        .expected_project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ProjectId::parse)
        .transpose()
        .map_err(|error| ApiError::bad_request(format!("invalid expected_project_id: {error}")))?;

    Ok((parsed_scene, applied_source_bytes, expected_project_id))
}

/// Returns the response together with the scene written to the file.
fn save_project_server_blocking(
    mut request: ProjectServerSaveRequest,
    policy: &DataRootPolicy,
    author_identity: &Value,
    db_path: &Path,
    session_dir: Option<&Path>,
    mut stl_allowed_roots: Vec<PathBuf>,
) -> Result<((StatusCode, Json<ProjectServerSaveResource>), Value), ApiError> {
    let resolved_target = policy.resolve_new_target(&request.target_path, session_dir)?;
    ensure_fms_extension(&resolved_target.full_target)?;
    if resolved_target.full_target.parent() != Some(resolved_target.parent_canonical.as_path())
        || !resolved_target.parent_canonical.is_dir()
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_target_path",
            format!(
                "target parent directory '{}' does not exist",
                resolved_target
                    .full_target
                    .parent()
                    .unwrap_or(&resolved_target.parent_canonical)
                    .display()
            ),
        ));
    }
    let target_path = resolved_target.full_target.clone();
    let target_exists = match fs::symlink_metadata(&target_path) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) {
                return Err(ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "path_outside_data_root",
                    format!(
                        "project target may not be a symlink: {}",
                        target_path.display()
                    ),
                ));
            }
            true
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "path_unreadable",
                format!("cannot inspect target '{}': {error}", target_path.display()),
            ));
        }
    };

    let (parsed_scene, applied_source_bytes, expected_project_id) = parse_save_inputs(&mut request)?;

    let source_canonical = match request
        .source_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => Some(policy.resolve_existing_entry(raw, session_dir)?.canonical),
        None => None,
    };

    if let Some(src_parent) = source_canonical.as_deref().and_then(Path::parent) {
        if !stl_allowed_roots.iter().any(|r| r == src_parent) {
            stl_allowed_roots.push(src_parent.to_path_buf());
        }
    }
    if !stl_allowed_roots
        .iter()
        .any(|r| r == &resolved_target.parent_canonical)
    {
        stl_allowed_roots.push(resolved_target.parent_canonical.clone());
    }
    let asset_base_dir = source_canonical
        .as_deref()
        .and_then(Path::parent)
        .or(session_dir)
        .unwrap_or(&resolved_target.parent_canonical);

    let mut application = ProjectApplication::new(FileProjectRepository::new());
    let mut opened_from_disk_target = false;
    let base_revision: u64;

    if let Some(archive_b64) = request
        .archive_base64
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let bytes = STANDARD.decode(archive_b64.as_bytes()).map_err(|error| {
            ApiError::bad_request(format!("invalid_project_archive_encoding: {error}"))
        })?;
        if bytes.len() > PROJECT_ARCHIVE_MAX_BYTES {
            return Err(ApiError::with_status_and_code(
                StatusCode::PAYLOAD_TOO_LARGE,
                "project_archive_too_large",
                format!(
                    "archive_base64 exceeds {PROJECT_ARCHIVE_MAX_BYTES} byte transport limit"
                ),
            ));
        }
        let opened = application
            .open(ProjectSource::Bytes {
                display_name: target_path
                    .file_name()
                    .and_then(OsStr::to_str)
                    .unwrap_or("project.fms")
                    .to_string(),
                bytes,
            })
            .map_err(map_server_application_error)?;
        if !opened.view.mode.is_writable() || !opened.view.migration.can_write {
            return Err(ApiError::conflict_with_code(
                "project_read_only",
                "project archive is read-only and cannot be saved",
            ));
        }
        base_revision = opened.view.revision;
    } else if let Some(src_path) = source_canonical.as_ref() {
        let opened = application
            .open(ProjectSource::Path(src_path.clone()))
            .map_err(map_server_application_error)?;
        if !opened.view.mode.is_writable() || !opened.view.migration.can_write {
            return Err(ApiError::conflict_with_code(
                "project_read_only",
                "source project archive is read-only and cannot be saved",
            ));
        }
        if let Some(expected_id) = expected_project_id.as_ref() {
            if &opened.view.project_id != expected_id {
                return Err(ApiError::conflict_with_code(
                    "project_identity_conflict",
                    format!(
                        "source project identity conflict: expected {}, found {}",
                        expected_id.as_str(),
                        opened.view.project_id.as_str()
                    ),
                ));
            }
        }
        if let Some(expected_rev) = request.expected_revision {
            if opened.view.revision != expected_rev {
                return Err(ApiError::conflict_with_code(
                    "project_revision_conflict",
                    format!(
                        "source project revision conflict: expected {expected_rev}, found {}",
                        opened.view.revision
                    ),
                ));
            }
        }
        opened_from_disk_target = src_path == &target_path;
        base_revision = opened.view.revision;
    } else {
        let fallback_name = request
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                target_path
                    .file_stem()
                    .and_then(OsStr::to_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Untitled Project")
                    .to_string()
            });
        let created = application
            .create(CreateProjectRequest::new(fallback_name))
            .map_err(map_server_application_error)?;
        base_revision = created.revision;
    }

    let mut draft = application
        .current_document()
        .cloned()
        .ok_or_else(|| ApiError::internal("project application has no current document"))?;

    if let Some(new_name) = request
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        draft.definition.name = new_name.to_string();
    }
    if let Some((mut scene_value, mut scene_doc)) = parsed_scene {
        let new_assets = imported_geometry_sources::resolve_authoring_stl_sources(
            &mut scene_doc,
            &draft.assets,
            asset_base_dir,
            &stl_allowed_roots,
        )?;
        imported_geometry_sources::patch_scene_asset_fields(&mut scene_value, &scene_doc)?;
        draft.assets.extend(new_assets);
        let raw_scene = RawJsonEnvelope::from_value(scene_value).map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_scene_document",
                format!("invalid scene document: {error}"),
            )
        })?;
        draft.replace_scene(raw_scene).map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_scene_document",
                format!("invalid scene document: {error}"),
            )
        })?;
    }
    if let Some(applied_bytes) = applied_source_bytes {
        apply_applied_source_preserving_archival(&mut draft, applied_bytes)?;
    }
    let saved_scene = draft.definition.scene.value().clone();

    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let same_path = source_canonical.as_deref() == Some(target_path.as_path());
    let status_code = if target_exists {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };

    let receipt = if !request.save_as {
        if let Some(src) = source_canonical.as_ref() {
            if src != &target_path {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "in-place Save cannot change an existing project path; use save_as: true",
                ));
            }
        }
        if opened_from_disk_target {
            if expected_project_id.is_none() || request.expected_revision.is_none() {
                return Err(ApiError::conflict_with_code(
                    "project_revision_conflict",
                    "in-place project save requires both expected_project_id and expected_revision",
                ));
            }
            let provenance_snapshot = draft.clone();
            finalize_stamped_draft(
                &mut draft,
                &provenance_snapshot,
                author_identity,
                &now,
                base_revision.saturating_add(1),
            )?;
            application
                .replace_draft(draft, base_revision)
                .map_err(map_server_application_error)?;
            application
                .save(SaveProjectRequest {
                    target: None,
                    expected_revision: Some(base_revision),
                    client_intent_id: request.client_intent_id,
                })
                .map_err(map_server_application_error)?
        } else if target_exists {
            let (expected_id, expected_rev) =
                match (expected_project_id.as_ref(), request.expected_revision) {
                    (None, None) => {
                        return Err(ApiError::conflict_with_code(
                            "file_already_exists",
                            format!("project target already exists: {}", target_path.display()),
                        ));
                    }
                    (Some(_), None) | (None, Some(_)) => {
                        return Err(ApiError::conflict_with_code(
                            "project_revision_conflict",
                            "in-place project save requires both expected_project_id and expected_revision",
                        ));
                    }
                    (Some(id), Some(rev)) => (id, rev),
                };
            let mut target_app = ProjectApplication::new(FileProjectRepository::new());
            let opened_existing = target_app
                .open(ProjectSource::Path(target_path.clone()))
                .map_err(map_server_application_error)?;
            if !opened_existing.view.mode.is_writable() || !opened_existing.view.migration.can_write
            {
                return Err(ApiError::conflict_with_code(
                    "project_read_only",
                    "existing project at target is read-only and cannot be updated",
                ));
            }
            if &opened_existing.view.project_id != expected_id {
                return Err(ApiError::conflict_with_code(
                    "project_identity_conflict",
                    format!(
                        "project identity conflict at {}: expected {}, found {}",
                        target_path.display(),
                        expected_id.as_str(),
                        opened_existing.view.project_id.as_str()
                    ),
                ));
            }
            if opened_existing.view.revision != expected_rev {
                return Err(ApiError::conflict_with_code(
                    "project_revision_conflict",
                    format!(
                        "project revision conflict at {}: expected {expected_rev}, found {}",
                        target_path.display(),
                        opened_existing.view.revision
                    ),
                ));
            }
            if &draft.definition.project_id != expected_id {
                return Err(ApiError::conflict_with_code(
                    "project_identity_conflict",
                    format!(
                        "supplied archive project identity {} does not match expected_project_id {}",
                        draft.definition.project_id.as_str(),
                        expected_id.as_str()
                    ),
                ));
            }
            let existing_doc = target_app
                .current_document()
                .cloned()
                .ok_or_else(|| ApiError::internal("target application lost current document"))?;
            draft.definition.project_id = opened_existing.view.project_id.clone();
            finalize_stamped_draft(
                &mut draft,
                &existing_doc,
                author_identity,
                &now,
                opened_existing.view.revision.saturating_add(1),
            )?;
            target_app
                .replace_draft(draft, opened_existing.view.revision)
                .map_err(map_server_application_error)?;
            target_app
                .save(SaveProjectRequest {
                    target: None,
                    expected_revision: Some(opened_existing.view.revision),
                    client_intent_id: request.client_intent_id,
                })
                .map_err(map_server_application_error)?
        } else {
            let provenance_snapshot = draft.clone();
            finalize_stamped_draft(
                &mut draft,
                &provenance_snapshot,
                author_identity,
                &now,
                base_revision.saturating_add(1),
            )?;
            application
                .replace_draft(draft, base_revision)
                .map_err(map_server_application_error)?;
            application
                .save_detached(
                    ProjectTarget::Path(target_path.clone()),
                    request.client_intent_id,
                )
                .map_err(map_server_application_error)?
        }
    } else if same_path && opened_from_disk_target {
        if !request.overwrite {
            return Err(ApiError::conflict_with_code(
                "file_already_exists",
                format!("project target already exists: {}", target_path.display()),
            ));
        }
        let provenance_snapshot = draft.clone();
        finalize_stamped_draft(
            &mut draft,
            &provenance_snapshot,
            author_identity,
            &now,
            base_revision.saturating_add(1),
        )?;
        application
            .replace_draft(draft, base_revision)
            .map_err(map_server_application_error)?;
        application
            .save_as(SaveAsProjectRequest {
                target: ProjectTarget::Path(target_path.clone()),
                project_id: None,
                client_intent_id: request.client_intent_id,
                overwrite_policy: CommitOverwritePolicy::UpdateExistingSameProject,
            })
            .map_err(map_server_application_error)?
    } else {
        let overwrite_policy = if !target_exists {
            CommitOverwritePolicy::CreateOnly
        } else if !request.overwrite {
            return Err(ApiError::conflict_with_code(
                "file_already_exists",
                format!("project target already exists: {}", target_path.display()),
            ));
        } else if !request.force_replace_different_project {
            let opened_target = FileProjectRepository::new()
                .open(ProjectSource::Path(target_path.clone()))
                .map_err(|error| {
                    ApiError::conflict_with_code(
                        "target_not_writable_project",
                        format!(
                            "target at {} is not a writable Fullmag project archive: {error}",
                            target_path.display()
                        ),
                    )
                })?;
            if !opened_target.migration.can_write || opened_target.read_only_reason.is_some() {
                return Err(ApiError::conflict_with_code(
                    "project_read_only",
                    format!(
                        "target project at {} is read-only and cannot be overwritten",
                        target_path.display()
                    ),
                ));
            }
            if opened_target.migration.migrated {
                return Err(ApiError::conflict_with_code(
                    "target_not_writable_project",
                    format!(
                        "target at {} is a session/legacy archive and cannot be replaced as a project",
                        target_path.display()
                    ),
                ));
            }
            if opened_target.envelope.definition.project_id != draft.definition.project_id {
                return Err(ApiError::conflict_with_code(
                    "project_identity_conflict",
                    format!(
                        "target '{}' belongs to a different project '{}' ({}); confirm force_replace_different_project to replace it",
                        target_path.display(),
                        opened_target.envelope.definition.name,
                        opened_target.envelope.definition.project_id.as_str()
                    ),
                ));
            }
            let mut same_id_app = ProjectApplication::new(FileProjectRepository::new());
            let reopened = same_id_app
                .open(ProjectSource::Path(target_path.clone()))
                .map_err(map_server_application_error)?;
            if let Some(expected_rev) = request.expected_revision {
                if reopened.view.revision != expected_rev {
                    return Err(ApiError::conflict_with_code(
                        "project_revision_conflict",
                        format!(
                            "project revision conflict at {}: expected {expected_rev}, found {}",
                            target_path.display(),
                            reopened.view.revision
                        ),
                    ));
                }
            }
            let existing_doc = same_id_app
                .current_document()
                .cloned()
                .ok_or_else(|| ApiError::internal("target application lost current document"))?;
            finalize_stamped_draft(
                &mut draft,
                &existing_doc,
                author_identity,
                &now,
                reopened.view.revision.saturating_add(1),
            )?;
            same_id_app
                .replace_draft(draft, reopened.view.revision)
                .map_err(map_server_application_error)?;
            let same_receipt = same_id_app
                .save(SaveProjectRequest {
                    target: None,
                    expected_revision: Some(reopened.view.revision),
                    client_intent_id: request.client_intent_id,
                })
                .map_err(map_server_application_error)?;
            let item_id = record_workspace_project_save(
                db_path,
                &target_path,
                same_receipt.project_id.as_str(),
                same_receipt.revision,
                same_receipt.save_as,
            );
            return Ok((
                (
                    status_code,
                    Json(save_receipt_to_resource(same_receipt, item_id)?),
                ),
                saved_scene,
            ));
        } else {
            CommitOverwritePolicy::ReplaceExistingWritableProject
        };

        let provenance_snapshot = draft.clone();
        // `ProjectEnvelope::for_save_as` resets revision to 0 for the newly minted ProjectId.
        finalize_stamped_draft(&mut draft, &provenance_snapshot, author_identity, &now, 0)?;
        application
            .replace_draft(draft, base_revision)
            .map_err(map_server_application_error)?;
        application
            .save_as(SaveAsProjectRequest {
                target: ProjectTarget::Path(target_path.clone()),
                project_id: None,
                client_intent_id: request.client_intent_id,
                overwrite_policy,
            })
            .map_err(map_server_application_error)?
    };

    let item_id = record_workspace_project_save(
        db_path,
        &target_path,
        receipt.project_id.as_str(),
        receipt.revision,
        receipt.save_as,
    );
    Ok((
        (
            status_code,
            Json(save_receipt_to_resource(receipt, item_id)?),
        ),
        saved_scene,
    ))
}

/// `POST /v2/persistence/projects/record-outcome`
#[utoipa::path(
    post,
    path = "/v2/persistence/projects/record-outcome",
    request_body = ProjectServerRecordOutcomeRequest,
    responses(
        (status = 200, description = "Recorded run outcome and optional preview thumbnail into server .fms file", body = ProjectServerSaveResource),
        (status = 400, description = "Invalid run entry or invalid preview PNG / colouring"),
        (status = 403, description = "Project path lies outside DataRootPolicy"),
        (status = 404, description = "Project file not found"),
        (status = 409, description = "Project revision, identity, read-only, or writer lock conflict"),
    ),
    tag = "persistence"
)]
pub async fn record_project_outcome_server(
    State(state): State<Arc<AppState>>,
    Json(request): Json<ProjectServerRecordOutcomeRequest>,
) -> Result<Json<ProjectServerSaveResource>, ApiError> {
    let policy = state.data_root_policy.clone();
    let author_identity = state.server_config.author_identity.clone();
    let db_path = workspace_db_path(&state)?;
    let session_dir = active_session_dir_for_state(&state, None).await;

    let resource = tokio::task::spawn_blocking(move || {
        record_project_outcome_blocking(
            request,
            &policy,
            &author_identity,
            &db_path,
            session_dir.as_deref(),
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("record outcome task failed: {error}")))??;
    Ok(Json(resource))
}

fn record_project_outcome_blocking(
    request: ProjectServerRecordOutcomeRequest,
    policy: &DataRootPolicy,
    author_identity: &Value,
    db_path: &Path,
    session_dir: Option<&Path>,
) -> Result<ProjectServerSaveResource, ApiError> {
    let preview = request
        .preview
        .as_ref()
        .map(decode_and_validate_preview)
        .transpose()?;
    let resolved = policy.resolve_existing_entry(&request.path, session_dir)?;
    ensure_fms_extension(&resolved.canonical)?;
    let _ = open_file_nofollow(&resolved.canonical)?;

    let mut application = ProjectApplication::new(FileProjectRepository::new());
    let view = application
        .open(ProjectSource::Path(resolved.canonical.clone()))
        .map_err(map_server_application_error)?
        .view;

    if !view.mode.is_writable() || !view.migration.can_write {
        return Err(ApiError::conflict_with_code(
            "project_read_only",
            "project is read-only and cannot record run outcomes",
        ));
    }
    if let Some(expected_id) = request
        .expected_project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if view.project_id.as_str() != expected_id {
            return Err(ApiError::conflict_with_code(
                "project_identity_conflict",
                format!(
                    "project identity conflict: expected {expected_id}, found {}",
                    view.project_id.as_str()
                ),
            ));
        }
    }
    if let Some(expected_rev) = request.expected_revision {
        if view.revision != expected_rev {
            return Err(ApiError::conflict_with_code(
                "project_revision_conflict",
                format!(
                    "project revision conflict: expected {expected_rev}, found {}",
                    view.revision
                ),
            ));
        }
    }

    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let mut candidate = application
        .current_document()
        .cloned()
        .ok_or_else(|| ApiError::internal("project application has no current document"))?;
    let stored = stored_opaque_doc(&candidate, PROVENANCE_PATH);
    let next_revision = view.revision.saturating_add(1);
    let mut prov_bytes = record_run(
        stored.as_ref().map(OpaqueDocument::bytes),
        &request.run_entry,
        author_identity,
        &now,
        next_revision,
    )
    .map_err(|error| {
        ApiError::with_status_and_code(StatusCode::BAD_REQUEST, "invalid_run_entry", error)
    })?;

    let run_id = request
        .run_entry
        .get("run_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if let Some((png, colouring)) = preview {
        prov_bytes = record_preview(&prov_bytes, colouring, run_id, &now)
            .map_err(ApiError::bad_request)?;
        set_document(&mut candidate, THUMBNAIL_PATH, png).map_err(ApiError::bad_request)?;
    }
    set_document(&mut candidate, PROVENANCE_PATH, prov_bytes).map_err(ApiError::bad_request)?;

    application
        .replace_draft(candidate, view.revision)
        .map_err(map_server_application_error)?;
    let receipt = application
        .save(SaveProjectRequest {
            target: None,
            expected_revision: Some(view.revision),
            client_intent_id: None,
        })
        .map_err(map_server_application_error)?;

    let item_id = record_workspace_project_run(
        db_path,
        &resolved.canonical,
        receipt.project_id.as_str(),
        &request.run_entry,
        receipt.revision,
        &now,
    );
    save_receipt_to_resource(receipt, item_id)
}
