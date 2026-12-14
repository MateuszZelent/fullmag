//! Shared helpers for server-side `.fms` project I/O: ZIP manifest discrimination,
//! `DataRootPolicy` + `workspace.db` resolution, `FileRepositoryError` mapping,
//! staged-import token validation/cleanup, and provenance-preserving envelope helpers.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use fullmag_application::{
    ApplicationError, DocumentMode, DurabilityGuarantee, FileProjectRepository,
    FileRepositoryError, OpaqueDocument, ProjectApplication, ProjectEnvelope, ProjectSource,
    SaveReceipt,
};
use fullmag_authoring::SceneDocument;
use fullmag_workspace::{Actor, EventKind, ItemKind, RecordEvent, Workspace};
use fullmag_workspace_inspect::provenance::{
    carry_thumbnail, stamp_envelope, validate_preview, PROVENANCE_PATH, THUMBNAIL_PATH,
};
use fullmag_workspace_inspect::scanner::{describe, store_observed};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::data_root::{is_symlink_or_reparse, DataRootPolicy};
use crate::error::ApiError;
use crate::imported_geometry_sources;
use crate::resource_limits::PROJECT_ARCHIVE_MAX_BYTES;
use crate::router_v2::handlers::persistence::script_project::EMBEDDED_SCRIPT_PATH;
use crate::schemas::projects::ProjectMigrationResource;
use crate::schemas::server_projects::{
    ProjectOutcomePreviewInput, ProjectServerSaveDurabilityResource, ProjectServerSaveResource,
    ServerProjectDocumentMode, ServerProjectDocumentResource,
    SessionArchiveRequiresImportErrorResource,
};

pub(crate) const STAGED_IMPORTS_SUBDIR: &str = "staged-imports";
pub(crate) const PROJECT_UPLOADS_SUBDIR: &str = "project-uploads";
pub(crate) const IMPORT_PREFLIGHT_SUBDIR: &str = "import-preflight";
const STAGED_ENTRY_TTL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FmsArchiveKind {
    PureSession,
    ProjectOrLegacyOrOther,
}

/// Validate that a `staged_import_token` is a strict 32-char lowercase hex identifier.
pub(crate) fn validate_staged_import_token(token: &str) -> Result<String, ApiError> {
    let trimmed = token.trim();
    if trimmed.len() != 32
        || !trimmed
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_staged_import_token",
            "staged_import_token must be a 32-character lowercase hexadecimal token",
        ));
    }
    Ok(trimmed.to_string())
}

/// Resolve an active staged session import archive from `<state_root>/tmp/staged-imports/<token>.fms`.
pub(crate) fn resolve_staged_import_path(
    policy: &DataRootPolicy,
    token: &str,
) -> Result<PathBuf, ApiError> {
    let valid_token = validate_staged_import_token(token)?;
    let staged_dir = policy.state_tmp_dir().join(STAGED_IMPORTS_SUBDIR);
    let candidate = staged_dir.join(format!("{valid_token}.fms"));
    let meta = fs::symlink_metadata(&candidate).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => ApiError::not_found_with_code(
            "staged_import_expired",
            format!("staged import token '{valid_token}' was not found or has expired"),
        ),
        _ => ApiError::internal(format!(
            "failed to inspect staged import '{valid_token}': {error}"
        )),
    })?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "path_outside_data_root",
            "staged import path must be a regular non-symlink file",
        ));
    }
    Ok(candidate)
}

/// Best-effort startup cleanup for stale `.part` staging files and expired temporary
/// project uploads / staged session imports under `<state_root>/tmp/`.
pub(crate) fn cleanup_expired_server_project_staging(policy: &DataRootPolicy) {
    let tmp_dir = policy.state_tmp_dir();
    let now = SystemTime::now();
    for subdir in [
        STAGED_IMPORTS_SUBDIR,
        PROJECT_UPLOADS_SUBDIR,
        IMPORT_PREFLIGHT_SUBDIR,
    ] {
        let dir = tmp_dir.join(subdir);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_symlink_or_reparse(&meta) {
                continue;
            }
            let is_part = path
                .file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|name| name.ends_with(".part"));
            let is_expired = meta
                .modified()
                .ok()
                .and_then(|modified| now.duration_since(modified).ok())
                .is_some_and(|age| age > STAGED_ENTRY_TTL);
            if is_part || is_expired {
                if meta.is_dir() {
                    let _ = fs::remove_dir_all(&path);
                } else {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }
}

pub(super) fn ensure_fms_extension(path: &Path) -> Result<(), ApiError> {
    let valid = path
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.to_ascii_lowercase().ends_with(".fms"));
    if !valid {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_project_path",
            format!(
                "project path '{}' must end with the .fms extension",
                path.display()
            ),
        ));
    }
    Ok(())
}

fn parse_workspace_item_id(raw: &str) -> Result<i64, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 18 || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_workspace_item_id",
            format!("invalid workspace_item_id '{trimmed}': expected decimal string"),
        ));
    }
    trimmed.parse::<i64>().map_err(|_| {
        ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_workspace_item_id",
            format!("invalid workspace_item_id '{trimmed}'"),
        )
    })
}

pub(super) fn resolve_project_path_or_item(
    policy: &DataRootPolicy,
    db_path: &Path,
    raw_path: Option<&str>,
    workspace_item_id: Option<&str>,
    session_dir: Option<&Path>,
) -> Result<(PathBuf, Option<String>), ApiError> {
    let path_opt = raw_path.map(str::trim).filter(|s| !s.is_empty());
    let item_opt = workspace_item_id.map(str::trim).filter(|s| !s.is_empty());
    match (path_opt, item_opt) {
        (Some(_), Some(_)) | (None, None) => Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_project_selector",
            "provide exactly one of `path` or `workspace_item_id`",
        )),
        (Some(raw), None) => {
            let resolved = policy.resolve_existing_entry(raw, session_dir)?;
            Ok((resolved.canonical, None))
        }
        (None, Some(item_str)) => {
            let item_id = parse_workspace_item_id(item_str)?;
            let (workspace, _) = Workspace::open(db_path).map_err(|error| {
                ApiError::internal(format!("failed to open workspace database: {error}"))
            })?;
            let item = match workspace.find(item_id) {
                Ok(Some(item)) if !item.forgotten => item,
                Ok(_) => {
                    return Err(ApiError::not_found_with_code(
                        "workspace_item_not_found",
                        format!("workspace item '{item_id}' was not found"),
                    ));
                }
                Err(error) => {
                    return Err(ApiError::internal(format!(
                        "failed to look up workspace item '{item_id}': {error}"
                    )));
                }
            };
            if item.kind != ItemKind::Project {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "invalid_workspace_item_kind",
                    format!("workspace item '{item_id}' is not a project"),
                ));
            }
            if policy.is_locked()
                && !policy.is_path_within_policy(Path::new(&item.path), session_dir)
            {
                return Err(ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "path_outside_data_root",
                    format!(
                        "workspace item '{item_id}' lies outside the server data_root policy"
                    ),
                ));
            }
            let resolved = policy.resolve_existing_entry(&item.path, session_dir)?;
            Ok((resolved.canonical, Some(item.id.to_string())))
        }
    }
}

pub(super) fn open_file_nofollow(path: &Path) -> Result<(File, fs::Metadata), ApiError> {
    let sym = fs::symlink_metadata(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => ApiError::not_found_with_code(
            "file_not_found",
            format!("file '{}' not found", path.display()),
        ),
        io::ErrorKind::PermissionDenied => ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "path_unreadable",
            format!("file '{}' is not readable", path.display()),
        ),
        _ => ApiError::internal(format!("failed to stat '{}': {error}", path.display())),
    })?;
    if is_symlink_or_reparse(&sym) {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "path_outside_data_root",
            format!("symbolic link rejected at '{}'", path.display()),
        ));
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = opts.open(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => ApiError::not_found_with_code(
            "file_not_found",
            format!("file '{}' not found", path.display()),
        ),
        io::ErrorKind::PermissionDenied => ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "path_unreadable",
            format!("file '{}' is not readable ({error})", path.display()),
        ),
        _ => {
            #[cfg(unix)]
            if error.raw_os_error() == Some(libc::ELOOP) {
                return ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "path_outside_data_root",
                    format!("symbolic link rejected at '{}'", path.display()),
                );
            }
            ApiError::internal(format!("failed to open '{}': {error}", path.display()))
        }
    })?;
    let meta = file.metadata().map_err(|error| {
        ApiError::internal(format!("failed to inspect '{}': {error}", path.display()))
    })?;
    if !meta.is_file() {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "path_not_file",
            format!("path '{}' is not a regular file", path.display()),
        ));
    }
    Ok((file, meta))
}

/// Inspect ZIP central directory entries without decompressing payloads.
///
/// Only a pure session archive (`manifest/session.json` without `manifest/project.json`
/// and without `manifest/workspace.json`) returns `PureSession`, preserving legacy
/// `parse_legacy_archive` migration when `manifest/workspace.json` is present.
pub(super) fn inspect_fms_zip_kind(path: &Path) -> Result<FmsArchiveKind, ApiError> {
    let (file, _) = open_file_nofollow(path)?;
    let Ok(archive) = ZipArchive::new(file) else {
        return Ok(FmsArchiveKind::ProjectOrLegacyOrOther);
    };
    let mut has_project = false;
    let mut has_session = false;
    let mut has_workspace = false;
    for index in 0..archive.len() {
        if let Some(name) = archive.name_for_index(index) {
            match name {
                "manifest/project.json" => has_project = true,
                "manifest/session.json" => has_session = true,
                "manifest/workspace.json" => has_workspace = true,
                _ => {}
            }
        }
    }
    if has_session && !has_project && !has_workspace {
        Ok(FmsArchiveKind::PureSession)
    } else {
        Ok(FmsArchiveKind::ProjectOrLegacyOrOther)
    }
}

pub(super) fn session_archive_requires_import_response(
    server_path: Option<String>,
    staged_import_token: Option<String>,
) -> Response {
    let message = "This .fms file is a session archive (manifest/session.json) and must be imported as a session rather than opened as a project document."
        .to_string();
    let body = SessionArchiveRequiresImportErrorResource {
        code: "session_archive_requires_import".to_string(),
        error: message.clone(),
        message,
        archive_kind: "session".to_string(),
        staged_import_token,
        server_path,
    };
    (StatusCode::UNPROCESSABLE_ENTITY, Json(body)).into_response()
}

fn scene_contains_source_asset(value: &Value) -> bool {
    match value {
        Value::Object(fields) => {
            fields.contains_key("source_asset") || fields.values().any(scene_contains_source_asset)
        }
        Value::Array(items) => items.iter().any(scene_contains_source_asset),
        _ => false,
    }
}

fn extract_embedded_script_source(envelope: &ProjectEnvelope) -> Option<String> {
    if let Some(source) = envelope.source.as_ref() {
        if let Ok(text) = std::str::from_utf8(source.bytes()) {
            return Some(text.to_string());
        }
    }
    envelope
        .opaque_documents
        .iter()
        .find(|doc| doc.path() == EMBEDDED_SCRIPT_PATH)
        .and_then(|doc| std::str::from_utf8(doc.bytes()).ok())
        .map(str::to_string)
}

fn materialize_opened_scene_document(
    application: &ProjectApplication<FileProjectRepository>,
    view: &fullmag_application::DocumentView,
    workspace_root: &Path,
) -> Result<Option<BTreeMap<String, Value>>, ApiError> {
    let envelope = application
        .current_document()
        .ok_or_else(|| ApiError::internal("project application lost opened document"))?;
    let archived_scene = envelope.definition.scene.value();
    let current_project_scene = view.schema_version == fullmag_application::CURRENT_PROJECT_SCHEMA
        && view.migration.source_schema == fullmag_application::CURRENT_PROJECT_SCHEMA
        && !view.migration.migrated
        && view.mode.is_writable()
        && archived_scene.get("version").and_then(Value::as_str) == Some("scene.v2");
    if current_project_scene && scene_contains_source_asset(archived_scene) {
        let scene: SceneDocument = serde_json::from_value(archived_scene.clone()).map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_project_document",
                format!("invalid project scene: {error}"),
            )
        })?;
        imported_geometry_sources::validate_embedded_stl_assets(&scene, &envelope.assets)?;
    }

    let mut authoring_scene_document =
        crate::router_v2::handlers::persistence::projects::opened_authoring_scene(
            application,
            view,
        );
    if let Some(scene_map) = authoring_scene_document.as_mut() {
        let raw_obj = Value::Object(scene_map.clone().into_iter().collect());
        let mut activation_scene: SceneDocument = serde_json::from_value(raw_obj.clone())
            .map_err(|error| {
                ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "invalid_project_document",
                    format!("invalid activation scene: {error}"),
                )
            })?;
        if !envelope.assets.is_empty() && scene_contains_source_asset(&raw_obj) {
            imported_geometry_sources::materialize_embedded_stl_sources(
                &mut activation_scene,
                &envelope.assets,
                workspace_root,
            )?;
            let mut activation_value = raw_obj;
            imported_geometry_sources::patch_scene_asset_fields(
                &mut activation_value,
                &activation_scene,
            )?;
            *scene_map = activation_value
                .as_object()
                .ok_or_else(|| ApiError::internal("activation scene is not an object"))?
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
        }
    }
    Ok(authoring_scene_document)
}

pub(super) fn open_server_project_blocking(
    path: &Path,
    reported_server_path: Option<String>,
    workspace_item_id: Option<String>,
    include_archive_base64: bool,
    max_archive_bytes: u64,
    workspace_root: &Path,
    db_path: Option<&Path>,
) -> Result<ServerProjectDocumentResource, ApiError> {
    let (_, meta) = open_file_nofollow(path)?;
    let size_bytes = meta.len();
    let effective_limit = if include_archive_base64 {
        PROJECT_ARCHIVE_MAX_BYTES as u64
    } else {
        max_archive_bytes.max(PROJECT_ARCHIVE_MAX_BYTES as u64)
    };
    if size_bytes > effective_limit {
        return Err(ApiError::with_status_and_code(
            StatusCode::PAYLOAD_TOO_LARGE,
            "project_archive_too_large",
            format!("project archive is {size_bytes} bytes; limit is {effective_limit} bytes"),
        ));
    }

    let mut application = ProjectApplication::new(FileProjectRepository::new());
    let opened = application
        .open(ProjectSource::Path(path.to_path_buf()))
        .map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_project_document",
                format!("invalid project document: {error}"),
            )
        })?;
    let envelope = application
        .current_document()
        .ok_or_else(|| ApiError::internal("project application lost opened document"))?;

    let authoring_scene_document =
        materialize_opened_scene_document(&application, &opened.view, workspace_root)?;
    let embedded_script_source = extract_embedded_script_source(envelope);

    let archive_base64 = if include_archive_base64 {
        let bytes = if opened.view.mode.is_writable() {
            FileProjectRepository::new()
                .encode_archive(envelope)
                .map_err(|error| {
                    ApiError::bad_request(format!("project archive is not writable: {error}"))
                })?
        } else {
            fs::read(path).map_err(|error| {
                ApiError::internal(format!("failed reading project archive bytes: {error}"))
            })?
        };
        if bytes.len() > PROJECT_ARCHIVE_MAX_BYTES {
            return Err(ApiError::with_status_and_code(
                StatusCode::PAYLOAD_TOO_LARGE,
                "project_archive_too_large",
                format!(
                    "encoded project archive exceeds {PROJECT_ARCHIVE_MAX_BYTES} byte base64 limit"
                ),
            ));
        }
        Some(STANDARD.encode(bytes))
    } else {
        None
    };

    let (mode, read_only_reason) = match &opened.view.mode {
        DocumentMode::ReadWrite => (ServerProjectDocumentMode::ReadWrite, None),
        DocumentMode::ReadOnly { reason } => {
            (ServerProjectDocumentMode::ReadOnly, Some(reason.clone()))
        }
    };

    let mut resolved_item_id = workspace_item_id;
    if let (Some(db), Some(_)) = (db_path, reported_server_path.as_ref()) {
        if let Some(id) = record_workspace_project_open(
            db,
            path,
            opened.view.project_id.as_str(),
            &envelope.definition.name,
            opened.view.revision,
            mode == ServerProjectDocumentMode::ReadOnly,
        ) {
            resolved_item_id = Some(id);
        }
    }

    Ok(ServerProjectDocumentResource {
        project_id: opened.view.project_id.as_str().to_string(),
        name: envelope.definition.name.clone(),
        schema_version: opened.view.schema_version,
        revision: opened.view.revision,
        persisted_revision: opened.view.persisted_revision,
        dirty: opened.view.dirty,
        mode,
        read_only_reason,
        source_hash: opened.view.source_hash,
        size_bytes,
        server_path: reported_server_path,
        workspace_item_id: resolved_item_id,
        migration: ProjectMigrationResource {
            source_schema: opened.view.migration.source_schema,
            target_schema: opened.view.migration.target_schema,
            migrated: opened.view.migration.migrated,
            can_write: opened.view.migration.can_write,
            warnings: opened.view.migration.warnings,
            preserved_paths: opened.view.migration.preserved_paths,
        },
        authoring_scene_document,
        embedded_script_source,
        archive_base64,
    })
}

fn record_workspace_event_best_effort(
    db_path: &Path,
    path: &Path,
    event: &RecordEvent,
) -> Option<String> {
    let Ok((workspace, _)) = Workspace::open(db_path) else {
        return None;
    };
    if workspace.read_only_reason().is_some() {
        return workspace
            .find(path)
            .ok()
            .flatten()
            .map(|item| item.id.to_string());
    }
    let described = describe(path, ItemKind::Project);
    let _ = store_observed(&workspace, &described, Actor::Web, true);
    workspace
        .record(event)
        .ok()
        .map(|receipt| receipt.item_id.to_string())
        .or_else(|| {
            workspace
                .find(path)
                .ok()
                .flatten()
                .map(|item| item.id.to_string())
        })
}

pub(super) fn record_workspace_project_open(
    db_path: &Path,
    path: &Path,
    project_id: &str,
    name: &str,
    revision: u64,
    read_only: bool,
) -> Option<String> {
    let event = RecordEvent::new(ItemKind::Project, path, EventKind::Open, Actor::Web)
        .with_project_id(project_id)
        .with_name(name)
        .with_detail(json!({
            "revision": revision,
            "mode": if read_only { "read_only" } else { "read_write" },
        }))
        .with_meta_patch(json!({ "revision": revision }));
    record_workspace_event_best_effort(db_path, path, &event)
}

pub(super) fn record_workspace_project_save(
    db_path: &Path,
    path: &Path,
    project_id: &str,
    revision: u64,
    save_as: bool,
) -> Option<String> {
    let event = RecordEvent::new(ItemKind::Project, path, EventKind::Save, Actor::Web)
        .with_project_id(project_id)
        .with_detail(json!({ "revision": revision, "save_as": save_as }))
        .with_meta_patch(json!({ "revision": revision }));
    record_workspace_event_best_effort(db_path, path, &event)
}

pub(super) fn record_workspace_project_run(
    db_path: &Path,
    path: &Path,
    project_id: &str,
    run: &Value,
    revision: u64,
    now: &str,
) -> Option<String> {
    let text = |key: &str| run.get(key).and_then(Value::as_str);
    let mut detail = Map::new();
    let mut last_run = Map::new();
    if let Some(run_id) = text("run_id") {
        detail.insert("run_id".into(), json!(run_id));
        last_run.insert("run_id".into(), json!(run_id));
    }
    if let Some(status) = text("status") {
        detail.insert("status".into(), json!(status));
        last_run.insert("status".into(), json!(status));
    }
    detail.insert("revision".into(), json!(revision));
    let at = text("finished_at").or(text("started_at")).unwrap_or(now);
    last_run.insert("at".into(), json!(at));
    let event = RecordEvent::new(ItemKind::Project, path, EventKind::Run, Actor::Web)
        .with_project_id(project_id)
        .with_detail(Value::Object(detail))
        .with_meta_patch(json!({ "revision": revision, "last_run": last_run }));
    record_workspace_event_best_effort(db_path, path, &event)
}

pub(super) fn map_file_repository_error(error: FileRepositoryError) -> ApiError {
    match error {
        FileRepositoryError::TargetAlreadyExists { path } => ApiError::conflict_with_code(
            "file_already_exists",
            format!("project target already exists: {}", path.display()),
        ),
        FileRepositoryError::ProjectIdentityConflict {
            path,
            expected,
            found,
            found_name,
        } => ApiError::conflict_with_code(
            "project_identity_conflict",
            format!(
                "project identity conflict at {}: expected {}, found {} ({})",
                path.display(),
                expected.as_str(),
                found.as_str(),
                found_name
            ),
        ),
        FileRepositoryError::RevisionConflict {
            path,
            expected,
            found,
        } => ApiError::conflict_with_code(
            "project_revision_conflict",
            format!(
                "project revision conflict at {}: expected {}, found {}",
                path.display(),
                expected,
                found
            ),
        ),
        FileRepositoryError::TargetReadOnly { path, reason } => ApiError::conflict_with_code(
            "project_read_only",
            format!(
                "project at {} is read-only and cannot be modified: {reason}",
                path.display()
            ),
        ),
        FileRepositoryError::TargetNotWritableProject { path, reason } => {
            ApiError::conflict_with_code(
                "target_not_writable_project",
                format!(
                    "target at {} is not a writable Fullmag project archive: {reason}",
                    path.display()
                ),
            )
        }
        FileRepositoryError::WriterLockBusy {
            lock_path,
            owner,
            reason,
        } => {
            let owner_suffix = owner
                .as_deref()
                .filter(|v| !v.is_empty())
                .map(|v| format!(" [owner: {v}]"))
                .unwrap_or_default();
            ApiError::conflict_with_code(
                "writer_lock_busy",
                format!(
                    "project writer lock is busy ({}){owner_suffix}: {reason}",
                    lock_path.display()
                ),
            )
        }
        FileRepositoryError::Message(message) => {
            let lower = message.to_ascii_lowercase();
            if lower.contains("symlink") {
                ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "path_outside_data_root",
                    message,
                )
            } else if lower.contains("permission denied")
                || lower.contains("read-only file system")
            {
                ApiError::with_status_and_code(StatusCode::FORBIDDEN, "path_read_only", message)
            } else {
                ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "invalid_project_document",
                    message,
                )
            }
        }
    }
}

pub(super) fn map_server_application_error(
    error: ApplicationError<FileRepositoryError>,
) -> ApiError {
    match error {
        ApplicationError::Repository(repo_error) => map_file_repository_error(repo_error),
        ApplicationError::ReadOnly { reason, .. } => ApiError::conflict_with_code(
            "project_read_only",
            format!("project archive is read-only: {reason}"),
        ),
        ApplicationError::RevisionConflict { expected, actual } => ApiError::conflict_with_code(
            "project_revision_conflict",
            format!("project revision conflict: expected {expected:?}, found {actual:?}"),
        ),
        ApplicationError::ProjectIdMismatch => ApiError::conflict_with_code(
            "project_identity_conflict",
            "project identity differs from the current document",
        ),
        ApplicationError::InvalidRequest(message)
        | ApplicationError::InvalidDefinition(message) => ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_project_document",
            message,
        ),
        ApplicationError::RepositoryContract(message) => ApiError::internal(message),
        other => ApiError::internal(format!("project application error: {other}")),
    }
}

pub(super) fn stored_opaque_doc(envelope: &ProjectEnvelope, path: &str) -> Option<OpaqueDocument> {
    envelope
        .opaque_documents
        .iter()
        .find(|doc| doc.path() == path)
        .cloned()
}

/// Stamp provenance, carry stored thumbnail, sync raw definition fields, and validate.
pub(super) fn finalize_stamped_draft(
    draft: &mut ProjectEnvelope,
    provenance_source: &ProjectEnvelope,
    author_identity: &Value,
    at: &str,
    recorded_revision: u64,
) -> Result<(), ApiError> {
    let stored_prov = stored_opaque_doc(provenance_source, PROVENANCE_PATH);
    let stored_thumb = stored_opaque_doc(provenance_source, THUMBNAIL_PATH);
    stamp_envelope(
        draft,
        stored_prov.as_ref(),
        author_identity,
        at,
        recorded_revision,
    );
    carry_thumbnail(draft, stored_thumb.as_ref());
    draft
        .rewrite_known_fields()
        .map_err(|error| ApiError::bad_request(format!("invalid project definition: {error}")))?;
    draft
        .validate_for_save()
        .map_err(|error| ApiError::bad_request(format!("invalid project archive: {error}")))?;
    Ok(())
}

pub(super) fn apply_applied_source_preserving_archival(
    draft: &mut ProjectEnvelope,
    applied_bytes: Vec<u8>,
) -> Result<(), ApiError> {
    let previous_source = draft
        .source
        .as_ref()
        .map(|source| (source.path().to_string(), source.bytes().to_vec()));
    let source_entry_path = draft
        .source
        .as_ref()
        .map(|source| source.path().to_string())
        .filter(|path| path != EMBEDDED_SCRIPT_PATH)
        .unwrap_or_else(|| "project/source.py".to_string());

    if let Some((prev_path, prev_bytes)) = previous_source.as_ref() {
        if prev_path == EMBEDDED_SCRIPT_PATH {
            if draft
                .assets
                .iter()
                .any(|asset| asset.path() == EMBEDDED_SCRIPT_PATH)
            {
                return Err(ApiError::conflict(
                    "asset conflicts with immutable archival script path",
                ));
            }
            if let Some(existing) = draft
                .opaque_documents
                .iter()
                .find(|doc| doc.path() == EMBEDDED_SCRIPT_PATH)
            {
                if existing.bytes() != prev_bytes.as_slice() {
                    return Err(ApiError::conflict(
                        "immutable archival script entry already contains different bytes",
                    ));
                }
            } else {
                draft.opaque_documents.push(
                    OpaqueDocument::new(EMBEDDED_SCRIPT_PATH, prev_bytes.clone()).map_err(
                        |error| {
                            ApiError::internal(format!("invalid archival script path: {error}"))
                        },
                    )?,
                );
            }
        } else if prev_bytes != &applied_bytes {
            let history_path = format!("project/source-history/{:x}.py", Sha256::digest(prev_bytes));
            let occupied = draft
                .source
                .as_ref()
                .is_some_and(|source| source.path() == history_path.as_str())
                || draft
                    .assets
                    .iter()
                    .any(|asset| asset.path() == history_path.as_str());
            if !occupied
                && !draft
                    .opaque_documents
                    .iter()
                    .any(|doc| doc.path() == history_path.as_str())
            {
                draft.opaque_documents.push(
                    OpaqueDocument::new(history_path, prev_bytes.clone()).map_err(|error| {
                        ApiError::internal(format!("invalid source history path: {error}"))
                    })?,
                );
            }
        }
    }

    if draft
        .assets
        .iter()
        .any(|asset| asset.path() == source_entry_path.as_str())
    {
        return Err(ApiError::conflict(format!(
            "asset conflicts with source path {source_entry_path}"
        )));
    }
    draft
        .opaque_documents
        .retain(|doc| doc.path() != source_entry_path.as_str());
    draft.source = Some(
        OpaqueDocument::new(source_entry_path, applied_bytes)
            .map_err(|error| ApiError::bad_request(format!("invalid source path: {error}")))?,
    );
    Ok(())
}

pub(super) fn save_receipt_to_resource(
    receipt: SaveReceipt,
    workspace_item_id: Option<String>,
) -> Result<ProjectServerSaveResource, ApiError> {
    let target_path = receipt.target.path();
    let size_bytes = fs::metadata(target_path).map(|m| m.len()).unwrap_or(0);
    let durability = match receipt.durability {
        DurabilityGuarantee::FilesystemSynced {
            data_file_synced,
            parent_directory_synced,
            power_loss_qualified,
        } => ProjectServerSaveDurabilityResource {
            kind: "filesystem_synced".to_string(),
            data_file_synced,
            parent_directory_synced,
            power_loss_qualified,
        },
        DurabilityGuarantee::MemoryOnly => ProjectServerSaveDurabilityResource {
            kind: "memory_only".to_string(),
            data_file_synced: false,
            parent_directory_synced: false,
            power_loss_qualified: false,
        },
        DurabilityGuarantee::Unspecified => ProjectServerSaveDurabilityResource {
            kind: "unspecified".to_string(),
            data_file_synced: false,
            parent_directory_synced: false,
            power_loss_qualified: false,
        },
    };
    Ok(ProjectServerSaveResource {
        project_id: receipt.project_id.as_str().to_string(),
        previous_project_id: receipt
            .previous_project_id
            .map(|id| id.as_str().to_string()),
        revision: receipt.revision,
        server_path: target_path.display().to_string(),
        workspace_item_id,
        source_hash: receipt.source_hash,
        size_bytes,
        save_as: receipt.save_as,
        durability,
    })
}

pub(super) fn decode_and_validate_preview(
    preview: &ProjectOutcomePreviewInput,
) -> Result<(Vec<u8>, &str), ApiError> {
    let png = STANDARD
        .decode(preview.png_base64.as_bytes())
        .map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_preview",
                format!("invalid preview base64 encoding: {error}"),
            )
        })?;
    validate_preview(&png, &preview.colouring).map_err(|error| {
        ApiError::with_status_and_code(StatusCode::BAD_REQUEST, "invalid_preview", error)
    })?;
    Ok((png, preview.colouring.as_str()))
}
