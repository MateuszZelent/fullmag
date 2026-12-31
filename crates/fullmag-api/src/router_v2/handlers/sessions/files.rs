//! Per-session working directory file management (`/v2/sessions/current/files/*`,
//! automatically mirrored to `/v2/sessions/{session_id}/files/*` via `session_target.rs`).

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use axum::extract::{Multipart, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use sha2::{Digest, Sha256};

use crate::data_root::{
    is_dir_writable, is_symlink_or_reparse, open_anchored_dir_nofollow,
    validate_single_segment_name, DataRootPolicy,
};
use crate::error::ApiError;
use crate::router_v2::handlers::fs::{
    classify_fs_entry, publish_part_file_with_policy, read_utf8_file_bounded,
    remove_dir_tree_nofollow, stream_existing_file_response, stream_field_to_part,
};
use crate::schemas::realtime::{RealtimeResourceChange, RealtimeResourceName};
use crate::schemas::server_fs::UploadConflictPolicy;
use crate::schemas::session_files::{
    SessionAssetImportFromSessionRequest, SessionAssetImportFromSessionResponse,
    SessionFileDeleteQuery, SessionFileDeleteResponse, SessionFileEntryResource,
    SessionFileListResource, SessionFileMkdirRequest, SessionFilePathQuery,
    SessionFileReadResponse, SessionFileRenameRequest, SessionFileUploadResponse,
    SessionFilesListQuery, SessionUploadedFileResource,
};
use crate::session_files::{
    ensure_snapshot_has_session_dir, is_internal_session_rel_path, INTERNAL_SESSION_META_DIR,
};
use crate::types::AppState;

const MAX_SESSION_FILE_ENTRIES: usize = 2000;

struct ActiveSessionContext {
    session_id: String,
    run_id: Option<String>,
    session_dir: PathBuf,
    bound_script_path: Option<PathBuf>,
    session_files_revision: u64,
}

async fn resolve_active_session_dir(state: &Arc<AppState>) -> Result<ActiveSessionContext, ApiError> {
    let mut guard = state.current_live_state.write().await;
    let snapshot = guard
        .as_mut()
        .ok_or_else(|| ApiError::not_found("no active live session"))?;
    let layout = ensure_snapshot_has_session_dir(&state.data_root_policy, snapshot)?;
    let bound_script_path = (!snapshot.session.script_path.trim().is_empty())
        .then(|| PathBuf::from(snapshot.session.script_path.trim()))
        .and_then(|p| fs::canonicalize(&p).ok().or(Some(p)));
    Ok(ActiveSessionContext {
        session_id: snapshot.session.session_id.clone(),
        run_id: snapshot.run.as_ref().map(|r| r.run_id.clone()),
        session_dir: layout.session_dir,
        bound_script_path,
        session_files_revision: snapshot.session_files_revision,
    })
}

async fn bump_session_files_revision_and_notify(
    state: &Arc<AppState>,
    replaced_bound_script: bool,
) -> Result<u64, ApiError> {
    let (session_id, run_id, next_files_rev, maybe_script_rev) = {
        let mut guard = state.current_live_state.write().await;
        let snapshot = guard
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active live session"))?;
        let next_files_rev = snapshot.session_files_revision.saturating_add(1);
        snapshot.session_files_revision = next_files_rev;
        state
            .bound_session
            .session_files_revision
            .store(next_files_rev, Ordering::Release);

        let maybe_script_rev = if replaced_bound_script {
            let next_script_rev = snapshot.script_revision.saturating_add(1);
            snapshot.script_revision = next_script_rev;
            snapshot.binding_revision = snapshot.binding_revision.saturating_add(1);
            // ADR 0091 R3: overwriting the currently bound script invalidates prior consent.
            snapshot.applied_script = None;
            Some(next_script_rev)
        } else {
            None
        };

        (
            snapshot.session.session_id.clone(),
            snapshot.run.as_ref().map(|r| r.run_id.clone()),
            next_files_rev,
            maybe_script_rev,
        )
    };

    let mut changes = vec![RealtimeResourceChange {
        resource: RealtimeResourceName::SessionFiles,
        revision: next_files_rev,
        resource_id: None,
        quantity_ids: Vec::new(),
        broad: false,
        domain_generation_id: None,
        recommended_fetch: Some("/v2/sessions/current/files".to_string()),
    }];
    if let Some(script_rev) = maybe_script_rev {
        changes.push(RealtimeResourceChange {
            resource: RealtimeResourceName::Script,
            revision: script_rev,
            resource_id: None,
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/model/script".to_string()),
        });
    }

    let _ = crate::publish_current_live_realtime_resource_changes(
        state.as_ref(),
        session_id,
        run_id,
        changes,
        false,
        0,
    )
    .await;

    Ok(next_files_rev)
}

fn normalize_rel_dir_input(raw: Option<&str>) -> Result<String, ApiError> {
    let trimmed = raw.unwrap_or("").trim().trim_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return Ok(String::new());
    }
    if is_internal_session_rel_path(trimmed) {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "protected_session_metadata",
            format!("access to internal '{INTERNAL_SESSION_META_DIR}' directory is forbidden"),
        ));
    }
    Ok(trimmed.to_string())
}

fn rel_posix(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(Path::new(""))
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/")
}

fn modified_unix_ms(meta: &fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()
        .and_then(|ts| ts.duration_since(UNIX_EPOCH).ok())
        .map(|dur| dur.as_millis() as u64)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/files",
    params(SessionFilesListQuery),
    responses(
        (status = 200, description = "Contents of the active session working directory", body = SessionFileListResource),
        (status = 400, description = "Invalid relative path"),
        (status = 403, description = "Forbidden path or symlink escape"),
        (status = 404, description = "No active session or subdirectory not found"),
    ),
    tag = "sessions"
)]
pub async fn list_session_files(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SessionFilesListQuery>,
) -> Result<Json<SessionFileListResource>, ApiError> {
    let ctx = resolve_active_session_dir(&state).await?;
    let rel_dir = normalize_rel_dir_input(query.path.as_deref())?;
    let max_upload_bytes = state.server_config.max_upload_bytes;

    let response = tokio::task::spawn_blocking(move || -> Result<SessionFileListResource, ApiError> {
        let target_dir = if rel_dir.is_empty() {
            ctx.session_dir.clone()
        } else {
            DataRootPolicy::resolve_relative_in_dir(&ctx.session_dir, &rel_dir)?
        };
        if !target_dir.exists() {
            return Err(ApiError::not_found_with_code(
                "file_not_found",
                format!("session subdirectory '{rel_dir}' not found"),
            ));
        }
        if !target_dir.is_dir() {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "path_not_directory",
                format!("'{rel_dir}' is not a directory"),
            ));
        }

        let read_dir = fs::read_dir(&target_dir).map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "path_unreadable",
                format!("cannot read session directory: {error}"),
            )
        })?;

        let mut entries = Vec::new();
        let mut total_bytes: u64 = 0;

        let incomplete = || ApiError::with_status_and_code(
            StatusCode::CONFLICT,
            "session_directory_changed",
            "Cannot enumerate all session files. Refresh the directory and retry.",
        );
        for raw in read_dir {
            let path = raw.map_err(|_| incomplete())?.path();
            let name = path.file_name().and_then(OsStr::to_str).map(str::to_string)
                .ok_or_else(incomplete)?;
            if name == INTERNAL_SESSION_META_DIR
                || name.starts_with(fullmag_runner::SOLVER_STAGING_PREFIX)
                || (name.starts_with(".fullmag-upload-") && name.ends_with(".part"))
            {
                continue;
            }
            let meta = fs::symlink_metadata(&path).map_err(|_| incomplete())?;
            if is_symlink_or_reparse(&meta) {
                continue;
            }
            if entries.len() >= MAX_SESSION_FILE_ENTRIES {
                return Err(ApiError::with_status_and_code(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "session_directory_too_large",
                    format!("Directory exceeds {MAX_SESSION_FILE_ENTRIES} entries. No partial listing was returned."),
                ));
            }
            let is_dir = meta.is_dir();
            let size_bytes = if is_dir { None } else { Some(meta.len()) };
            if let Some(sz) = size_bytes {
                total_bytes = total_bytes.saturating_add(sz);
            }
            let kind = classify_fs_entry(&path, &name, is_dir);
            let relative_path = rel_posix(&ctx.session_dir, &path);
            let (readable, writable) = if is_dir {
                (fs::read_dir(&path).is_ok(), is_dir_writable(&path))
            } else {
                (File::open(&path).is_ok(), !meta.permissions().readonly())
            };
            entries.push(SessionFileEntryResource {
                name,
                relative_path,
                absolute_path: path.to_string_lossy().into_owned(),
                kind,
                size_bytes,
                modified_unix_ms: modified_unix_ms(&meta),
                readable,
                writable,
            });
        }

        entries.sort_by(|a, b| {
            a.kind
                .cmp(&b.kind)
                .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });

        let parent_rel_path = if rel_dir.is_empty() {
            None
        } else {
            match rel_dir.rsplit_once('/') {
                Some((parent, _)) => Some(parent.to_string()),
                None => Some(String::new()),
            }
        };

        Ok(SessionFileListResource {
            session_id: ctx.session_id,
            session_dir: ctx.session_dir.to_string_lossy().into_owned(),
            current_rel_path: rel_dir,
            parent_rel_path,
            entries,
            total_bytes,
            max_upload_bytes,
            session_files_revision: ctx.session_files_revision,
        })
    })
    .await
    .map_err(|error| ApiError::internal(format!("session files list task failed: {error}")))??;

    Ok(Json(response))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/files/upload",
    responses(
        (status = 201, description = "Uploaded one or more files into the active session directory", body = SessionFileUploadResponse),
        (status = 400, description = "Invalid multipart payload or relative path"),
        (status = 403, description = "Forbidden path or symlink escape"),
        (status = 404, description = "No active session"),
        (status = 409, description = "File already exists (conflict_policy=fail/reject)"),
        (status = 413, description = "Upload exceeds max_upload_bytes"),
    ),
    tag = "sessions"
)]
pub async fn upload_session_files(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<SessionFileUploadResponse>), ApiError> {
    let ctx = resolve_active_session_dir(&state).await?;
    let max_upload_bytes = state.server_config.max_upload_bytes;

    let mut target_subdir = String::new();
    let mut conflict_policy = UploadConflictPolicy::Fail;
    let mut uploaded = Vec::new();
    let mut total_received: u64 = 0;
    let mut any_bound_script_replaced = false;

    while let Some(field) = multipart.next_field().await.map_err(|error| {
        ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_multipart_payload",
            format!("failed reading multipart upload field: {error}"),
        )
    })? {
        let field_name = field.name().unwrap_or_default().to_string();
        match field_name.as_str() {
            "target_dir" | "subpath" => {
                let raw = field.text().await.map_err(|error| {
                    ApiError::bad_request(format!("invalid {field_name} field: {error}"))
                })?;
                target_subdir = normalize_rel_dir_input(Some(&raw))?;
            }
            "conflict_policy" => {
                let raw = field.text().await.map_err(|error| {
                    ApiError::bad_request(format!("invalid conflict_policy field: {error}"))
                })?;
                conflict_policy =
                    UploadConflictPolicy::parse_str(&raw).map_err(ApiError::bad_request)?;
            }
            "file" | "files" => {
                let raw_name = field
                    .file_name()
                    .map(str::to_string)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| ApiError::bad_request("multipart file part missing filename"))?;
                let base_name = raw_name
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(&raw_name)
                    .to_string();
                validate_single_segment_name(OsStr::new(&base_name))?;
                if base_name == INTERNAL_SESSION_META_DIR {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::FORBIDDEN,
                        "protected_session_metadata",
                        "cannot upload into internal .fullmag name",
                    ));
                }

                // Resolve and anchor destination directory (creating missing subdirs safely with O_NOFOLLOW).
                let rel_segments: Vec<String> = if target_subdir.is_empty() {
                    Vec::new()
                } else {
                    DataRootPolicy::resolve_relative_in_dir(&ctx.session_dir, &target_subdir)?;
                    target_subdir.split('/').map(str::to_string).collect()
                };
                let rel_os: Vec<&OsStr> = rel_segments.iter().map(|s| OsStr::new(s.as_str())).collect();
                let anchored = open_anchored_dir_nofollow(&ctx.session_dir, &rel_os, true)?;
                let dest_dir = anchored.path;

                let (mut part_guard, size_bytes, sha256) = stream_field_to_part(
                    &dest_dir,
                    field,
                    max_upload_bytes,
                    &mut total_received,
                )
                .await?;

                let (final_path, final_name, renamed_from) = publish_part_file_with_policy(
                    &dest_dir,
                    &mut part_guard,
                    &base_name,
                    conflict_policy,
                )?;

                let canonical_final =
                    fs::canonicalize(&final_path).unwrap_or_else(|_| final_path.clone());
                let invalidated_bound_script = ctx
                    .bound_script_path
                    .as_ref()
                    .is_some_and(|bound| bound == &canonical_final);
                if invalidated_bound_script {
                    any_bound_script_replaced = true;
                }

                let kind = classify_fs_entry(&final_path, &final_name, false);
                let relative_path = rel_posix(&ctx.session_dir, &final_path);
                uploaded.push(SessionUploadedFileResource {
                    relative_path,
                    absolute_path: canonical_final.to_string_lossy().into_owned(),
                    name: final_name,
                    size_bytes,
                    sha256,
                    kind,
                    renamed_from,
                    invalidated_bound_script,
                });
            }
            _ => {
                let mut field = field;
                while let Some(chunk) = field.chunk().await.map_err(|error| {
                    ApiError::bad_request(format!("failed reading multipart field: {error}"))
                })? {
                    total_received = total_received.saturating_add(chunk.len() as u64);
                    if total_received > max_upload_bytes {
                        return Err(ApiError::with_status_and_code(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            "upload_too_large",
                            format!(
                                "uploaded payload exceeds configured max_upload_bytes ({max_upload_bytes} bytes)"
                            ),
                        ));
                    }
                }
            }
        }
    }

    if uploaded.is_empty() {
        return Err(ApiError::bad_request(
            "multipart upload must include at least one 'file' part",
        ));
    }

    let session_files_revision =
        bump_session_files_revision_and_notify(&state, any_bound_script_replaced).await?;

    Ok((
        StatusCode::CREATED,
        Json(SessionFileUploadResponse {
            session_id: ctx.session_id,
            session_dir: ctx.session_dir.to_string_lossy().into_owned(),
            uploaded,
            session_files_revision,
        }),
    ))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/files/mkdir",
    request_body = SessionFileMkdirRequest,
    responses(
        (status = 201, description = "Created subdirectory in active session", body = SessionFileEntryResource),
        (status = 400, description = "Invalid relative path"),
        (status = 403, description = "Forbidden internal path or symlink escape"),
        (status = 404, description = "No active session"),
        (status = 409, description = "Subdirectory already exists"),
    ),
    tag = "sessions"
)]
pub async fn mkdir_session_files(
    State(state): State<Arc<AppState>>,
    Json(request): Json<SessionFileMkdirRequest>,
) -> Result<(StatusCode, Json<SessionFileEntryResource>), ApiError> {
    let ctx = resolve_active_session_dir(&state).await?;
    let rel_path = normalize_rel_dir_input(Some(&request.path))?;
    if rel_path.is_empty() {
        return Err(ApiError::bad_request("directory path must not be empty"));
    }

    let entry = tokio::task::spawn_blocking(move || {
        let target = DataRootPolicy::resolve_relative_in_dir(&ctx.session_dir, &rel_path)?;
        if target.exists() || fs::symlink_metadata(&target).is_ok() {
            return Err(ApiError::conflict_with_code(
                "already_exists",
                format!("session path '{rel_path}' already exists"),
            ));
        }
        let segments: Vec<String> = rel_path.split('/').map(str::to_string).collect();
        let os_segs: Vec<&OsStr> = segments.iter().map(|s| OsStr::new(s.as_str())).collect();
        let anchored = open_anchored_dir_nofollow(&ctx.session_dir, &os_segs, true)?;
        let meta = fs::metadata(&anchored.path).ok();
        let name = anchored
            .path
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or_default()
            .to_string();
        Ok(SessionFileEntryResource {
            name,
            relative_path: rel_posix(&ctx.session_dir, &anchored.path),
            absolute_path: anchored.path.to_string_lossy().into_owned(),
            kind: crate::schemas::server_fs::ServerFsEntryKind::Dir,
            size_bytes: None,
            modified_unix_ms: meta.as_ref().and_then(modified_unix_ms),
            readable: true,
            writable: is_dir_writable(&anchored.path),
        })
    })
    .await
    .map_err(|error| ApiError::internal(format!("session mkdir task failed: {error}")))??;

    let _ = bump_session_files_revision_and_notify(&state, false).await?;
    Ok((StatusCode::CREATED, Json(entry)))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/files/rename",
    request_body = SessionFileRenameRequest,
    responses(
        (status = 200, description = "Renamed or moved entry within active session directory", body = SessionFileEntryResource),
        (status = 400, description = "Invalid relative path"),
        (status = 403, description = "Forbidden internal path or symlink escape"),
        (status = 404, description = "No active session or source not found"),
        (status = 409, description = "Destination already exists"),
    ),
    tag = "sessions"
)]
pub async fn rename_session_files(
    State(state): State<Arc<AppState>>,
    Json(request): Json<SessionFileRenameRequest>,
) -> Result<Json<SessionFileEntryResource>, ApiError> {
    let ctx = resolve_active_session_dir(&state).await?;
    let from_rel = normalize_rel_dir_input(Some(&request.from_path))?;
    let to_rel = normalize_rel_dir_input(Some(&request.to_path))?;
    if from_rel.is_empty() || to_rel.is_empty() {
        return Err(ApiError::bad_request(
            "from_path and to_path must be non-empty relative paths",
        ));
    }

    let entry = tokio::task::spawn_blocking(move || {
        let from_abs = DataRootPolicy::resolve_relative_in_dir(&ctx.session_dir, &from_rel)?;
        let to_abs = DataRootPolicy::resolve_relative_in_dir(&ctx.session_dir, &to_rel)?;
        if !from_abs.exists() {
            return Err(ApiError::not_found_with_code(
                "file_not_found",
                format!("session file '{from_rel}' not found"),
            ));
        }
        if to_abs.exists() || fs::symlink_metadata(&to_abs).is_ok() {
            return Err(ApiError::conflict_with_code(
                "file_exists",
                format!("destination '{to_rel}' already exists"),
            ));
        }
        if let Some(parent) = to_abs.parent() {
            let parent_rel = rel_posix(&ctx.session_dir, parent);
            let segs: Vec<String> = if parent_rel.is_empty() {
                Vec::new()
            } else {
                parent_rel.split('/').map(str::to_string).collect()
            };
            let os_segs: Vec<&OsStr> = segs.iter().map(|s| OsStr::new(s.as_str())).collect();
            let _ = open_anchored_dir_nofollow(&ctx.session_dir, &os_segs, true)?;
        }
        fs::rename(&from_abs, &to_abs)
            .map_err(|error| ApiError::internal(format!("session rename failed: {error}")))?;
        let meta = fs::metadata(&to_abs)
            .map_err(|error| ApiError::internal(format!("cannot stat renamed target: {error}")))?;
        let is_dir = meta.is_dir();
        let name = to_abs
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or_default()
            .to_string();
        let kind = classify_fs_entry(&to_abs, &name, is_dir);
        Ok(SessionFileEntryResource {
            name,
            relative_path: rel_posix(&ctx.session_dir, &to_abs),
            absolute_path: to_abs.to_string_lossy().into_owned(),
            kind,
            size_bytes: if is_dir { None } else { Some(meta.len()) },
            modified_unix_ms: modified_unix_ms(&meta),
            readable: true,
            writable: if is_dir {
                is_dir_writable(&to_abs)
            } else {
                !meta.permissions().readonly()
            },
        })
    })
    .await
    .map_err(|error| ApiError::internal(format!("session rename task failed: {error}")))??;

    let _ = bump_session_files_revision_and_notify(&state, false).await?;
    Ok(Json(entry))
}

#[utoipa::path(
    delete,
    path = "/v2/sessions/current/files",
    params(SessionFileDeleteQuery),
    responses(
        (status = 200, description = "Deleted file or directory from active session", body = SessionFileDeleteResponse),
        (status = 400, description = "Invalid relative path or non-empty directory without recursive=true"),
        (status = 403, description = "Cannot delete session root or internal .fullmag directory"),
        (status = 404, description = "No active session or entry not found"),
    ),
    tag = "sessions"
)]
pub async fn delete_session_file(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SessionFileDeleteQuery>,
) -> Result<Json<SessionFileDeleteResponse>, ApiError> {
    let ctx = resolve_active_session_dir(&state).await?;
    let rel_path = normalize_rel_dir_input(Some(&query.path))?;
    if rel_path.is_empty() {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "protected_root",
            "cannot delete session root directory via /files",
        ));
    }
    let recursive = query.recursive.unwrap_or(false);

    let (deleted_rel_path, was_dir) = tokio::task::spawn_blocking(move || {
        let target = DataRootPolicy::resolve_relative_in_dir(&ctx.session_dir, &rel_path)?;
        let meta = fs::symlink_metadata(&target).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => ApiError::not_found_with_code(
                "file_not_found",
                format!("session entry '{rel_path}' not found"),
            ),
            _ => ApiError::internal(format!("failed to inspect '{rel_path}': {error}")),
        })?;
        if is_symlink_or_reparse(&meta) {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "path_outside_data_root",
                "symbolic link deletion rejected inside session directory",
            ));
        }
        let was_dir = meta.is_dir();
        if was_dir {
            if recursive {
                remove_dir_tree_nofollow(&target)?;
            } else {
                fs::remove_dir(&target).map_err(|error| {
                    ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "directory_not_empty",
                        format!(
                            "directory '{rel_path}' is not empty (pass recursive=true): {error}"
                        ),
                    )
                })?;
            }
        } else {
            fs::remove_file(&target).map_err(|error| {
                ApiError::internal(format!("failed to delete '{rel_path}': {error}"))
            })?;
        }
        Ok((rel_path, was_dir))
    })
    .await
    .map_err(|error| ApiError::internal(format!("session delete task failed: {error}")))??;

    let session_files_revision = bump_session_files_revision_and_notify(&state, false).await?;
    Ok(Json(SessionFileDeleteResponse {
        deleted_rel_path,
        was_dir,
        session_files_revision,
    }))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/files/download",
    params(SessionFilePathQuery),
    responses(
        (status = 200, description = "Streamed binary download of a file from active session", content_type = "application/octet-stream"),
        (status = 400, description = "Invalid relative path"),
        (status = 403, description = "Forbidden path or symlink"),
        (status = 404, description = "No active session or file not found"),
    ),
    tag = "sessions"
)]
pub async fn download_session_file(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SessionFilePathQuery>,
) -> Result<Response, ApiError> {
    let ctx = resolve_active_session_dir(&state).await?;
    let rel_path = normalize_rel_dir_input(Some(&query.path))?;
    if rel_path.is_empty() {
        return Err(ApiError::bad_request("path must specify a file"));
    }
    let resolved = tokio::task::spawn_blocking(move || {
        DataRootPolicy::resolve_relative_in_dir(&ctx.session_dir, &rel_path)
    })
    .await
    .map_err(|error| ApiError::internal(format!("session download resolve failed: {error}")))??;
    let file_name = resolved
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("download.bin")
        .to_string();
    stream_existing_file_response(resolved, &file_name)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/files/read",
    params(SessionFilePathQuery),
    responses(
        (status = 200, description = "Bounded UTF-8 text preview of a file in active session", body = SessionFileReadResponse),
        (status = 400, description = "Invalid relative path"),
        (status = 403, description = "Forbidden path or symlink"),
        (status = 404, description = "No active session or file not found"),
        (status = 415, description = "File is binary or not valid UTF-8"),
    ),
    tag = "sessions"
)]
pub async fn read_session_file(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SessionFilePathQuery>,
) -> Result<Json<SessionFileReadResponse>, ApiError> {
    let ctx = resolve_active_session_dir(&state).await?;
    let rel_path = normalize_rel_dir_input(Some(&query.path))?;
    if rel_path.is_empty() {
        return Err(ApiError::bad_request("path must specify a file"));
    }
    let max_bytes = state.server_config.max_text_read_bytes;
    let response = tokio::task::spawn_blocking(move || -> Result<SessionFileReadResponse, ApiError> {
        let target = DataRootPolicy::resolve_relative_in_dir(&ctx.session_dir, &rel_path)?;
        let (content, size_bytes, sha256, truncated) = read_utf8_file_bounded(&target, max_bytes)?;
        let name = target
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or_default()
            .to_string();
        Ok(SessionFileReadResponse {
            relative_path: rel_path,
            absolute_path: target.to_string_lossy().into_owned(),
            name,
            size_bytes,
            sha256,
            content,
            truncated,
        })
    })
    .await
    .map_err(|error| ApiError::internal(format!("session read task failed: {error}")))??;
    Ok(Json(response))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/persistence/assets/import-from-session",
    request_body = SessionAssetImportFromSessionRequest,
    responses(
        (status = 200, description = "Validated existing session file for scene/asset import without re-uploading bytes", body = SessionAssetImportFromSessionResponse),
        (status = 400, description = "Invalid relative path or unsupported/malformed geometry"),
        (status = 403, description = "Forbidden path or symlink"),
        (status = 404, description = "No active session or file not found"),
    ),
    tag = "persistence"
)]
pub async fn import_asset_from_session(
    State(state): State<Arc<AppState>>,
    Json(request): Json<SessionAssetImportFromSessionRequest>,
) -> Result<Json<SessionAssetImportFromSessionResponse>, ApiError> {
    let ctx = resolve_active_session_dir(&state).await?;
    let rel_path = normalize_rel_dir_input(Some(&request.relative_path))?;
    if rel_path.is_empty() {
        return Err(ApiError::bad_request("relative_path must specify a file"));
    }

    let response = tokio::task::spawn_blocking(move || -> Result<SessionAssetImportFromSessionResponse, ApiError> {
        let target = DataRootPolicy::resolve_relative_in_dir(&ctx.session_dir, &rel_path)?;
        let meta = fs::symlink_metadata(&target).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => ApiError::not_found_with_code(
                "file_not_found",
                format!("session asset '{rel_path}' not found"),
            ),
            _ => ApiError::internal(format!("cannot inspect '{rel_path}': {error}")),
        })?;
        if is_symlink_or_reparse(&meta) || !meta.is_file() {
            return Err(ApiError::bad_request(format!(
                "session asset '{rel_path}' must be a regular file"
            )));
        }
        let name = target
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or_default()
            .to_string();
        let lower = name.to_ascii_lowercase();
        let format = if lower.ends_with(".stl") {
            "stl"
        } else if lower.ends_with(".msh") {
            "gmsh"
        } else if lower.ends_with(".mesh.json") {
            "mesh_json"
        } else if lower.ends_with(".ovf") || lower.ends_with(".omf") {
            "ovf"
        } else if lower.ends_with(".field-state.json") {
            "field_state_json"
        } else {
            "file"
        }
        .to_string();

        let bytes = fs::read(&target).map_err(|error| {
            ApiError::internal(format!("failed reading session asset '{rel_path}': {error}"))
        })?;
        let sha256 = format!("{:x}", Sha256::digest(&bytes));
        let (triangle_count, bounds_min, bounds_max) = if format == "stl" {
            let surface = fullmag_authoring::parse_stl_surface(&bytes)
                .map_err(ApiError::bad_request)?;
            (
                Some(surface.triangle_indices.len()),
                Some(surface.bounds_min),
                Some(surface.bounds_max),
            )
        } else {
            (None, None, None)
        };

        Ok(SessionAssetImportFromSessionResponse {
            relative_path: rel_path,
            absolute_path: target.to_string_lossy().into_owned(),
            name,
            size_bytes: meta.len(),
            sha256,
            format,
            triangle_count,
            bounds_min,
            bounds_max,
        })
    })
    .await
    .map_err(|error| ApiError::internal(format!("session asset import task failed: {error}")))??;

    Ok(Json(response))
}
