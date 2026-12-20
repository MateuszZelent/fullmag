//! Unified jailed server filesystem handlers (`/v2/fs/*`) and shared directory
//! classification helpers reused across `workspace_items` and `sessions/files`.

mod transfer;

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use axum::extract::{Multipart, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use fullmag_workspace::Workspace;

use crate::data_root::{
    is_dir_writable, is_symlink_or_reparse, open_anchored_dir_nofollow,
    validate_single_segment_name, DataRootPolicy,
};
use crate::error::ApiError;
use crate::router_v2::handlers::analysis::results::dir_has_saved_result_artifacts;
use crate::schemas::server_fs::{
    ServerFsBrowseQuery, ServerFsBrowseResponse, ServerFsDeleteQuery, ServerFsDeleteResponse,
    ServerFsDownloadQuery, ServerFsEntryKind, ServerFsEntryResource, ServerFsMkdirRequest,
    ServerFsReadQuery, ServerFsReadResponse, ServerFsRenameRequest, ServerFsRootKind,
    ServerFsRootResource, ServerFsRootsQuery, ServerFsRootsResponse, ServerFsUploadResponse,
    ServerFsUploadedFileResource, UploadConflictPolicy,
};
use crate::types::AppState;

pub(crate) use transfer::{
    publish_part_file_with_policy, read_utf8_file_bounded, remove_dir_tree_nofollow,
    sanitize_download_filename, split_compound_extension, stream_existing_file_response,
    stream_field_to_part, PartFileGuard,
};

pub(crate) const MAX_BROWSE_ENTRIES: usize = 2000;

/// Resolve the active session's dedicated `session_dir` (if an active session exists).
pub(crate) async fn active_session_dir_for_state(
    state: &Arc<AppState>,
    explicit_session_id: Option<&str>,
) -> Option<PathBuf> {
    if let Some(sid) = explicit_session_id.map(str::trim).filter(|s| !s.is_empty()) {
        for (id, ctx) in state.all_live_sessions() {
            if id == sid {
                let guard = ctx.current_live_state.read().await;
                if let Some(snapshot) = guard.as_ref() {
                    if let Some(dir) = snapshot_session_dir(snapshot) {
                        return Some(dir);
                    }
                }
            }
        }
    }
    if let Some((_, ctx)) = state.current_live_session_entry() {
        let guard = ctx.current_live_state.read().await;
        if let Some(dir) = guard.as_ref().and_then(snapshot_session_dir) {
            return Some(dir);
        }
    }
    let guard = state.current_live_state.read().await;
    guard.as_ref().and_then(snapshot_session_dir)
}

pub(crate) fn explicit_session_dir(
    snapshot: &crate::types::SessionStateResponse,
) -> Option<PathBuf> {
    let explicit = snapshot.session.session_dir.trim();
    (!explicit.is_empty()).then(|| PathBuf::from(explicit))
}

pub(crate) fn snapshot_session_dir(
    snapshot: &crate::types::SessionStateResponse,
) -> Option<PathBuf> {
    if let Some(dir) = explicit_session_dir(snapshot) {
        return Some(dir);
    }
    crate::session::current_artifact_dir(snapshot)
}

pub(crate) fn is_zarr_directory_fast(dir: &Path) -> bool {
    dir.join("zarr.json").is_file()
        || dir.join(".zgroup").is_file()
        || dir.join(".zarray").is_file()
}

pub(crate) fn is_run_directory_fast(dir: &Path) -> bool {
    dir_has_saved_result_artifacts(dir)
        || (dir.join("artifacts").is_dir() && dir_has_saved_result_artifacts(&dir.join("artifacts")))
        || dir.join("manifest.json").is_file()
        || dir.join("run_manifest.json").is_file()
        || dir.join("frames.json").is_file()
        || dir.join("playback.json").is_file()
}

pub(crate) fn classify_fs_entry(path: &Path, name: &str, is_dir: bool) -> ServerFsEntryKind {
    let lower = name.to_ascii_lowercase();
    if is_dir {
        if lower.ends_with(".zarr") && is_zarr_directory_fast(path) {
            ServerFsEntryKind::Zarr
        } else if is_run_directory_fast(path) {
            ServerFsEntryKind::RunDir
        } else {
            ServerFsEntryKind::Dir
        }
    } else if lower.ends_with(".fms") {
        ServerFsEntryKind::Project
    } else if lower.ends_with(".py") {
        ServerFsEntryKind::Script
    } else if lower.ends_with(".zarr.zip") {
        ServerFsEntryKind::Zarr
    } else if lower.ends_with(".h5") || lower.ends_with(".hdf5") {
        ServerFsEntryKind::Hdf5
    } else if lower.ends_with(".stl")
        || lower.ends_with(".msh")
        || lower.ends_with(".vtk")
        || lower.ends_with(".vtu")
        || lower.ends_with(".step")
        || lower.ends_with(".stp")
        || lower.ends_with(".mesh.json")
    {
        ServerFsEntryKind::Mesh
    } else if lower.ends_with(".ovf")
        || lower.ends_with(".omf")
        || lower.ends_with(".field-state.json")
    {
        ServerFsEntryKind::FieldState
    } else if lower.ends_with(".csv") || lower.ends_with(".tsv") {
        ServerFsEntryKind::Csv
    } else {
        ServerFsEntryKind::File
    }
}

fn modified_unix_ms(meta: &fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()
        .and_then(|ts| ts.duration_since(UNIX_EPOCH).ok())
        .map(|dur| dur.as_millis() as u64)
}

#[utoipa::path(
    get,
    path = "/v2/fs/roots",
    params(ServerFsRootsQuery),
    responses(
        (status = 200, description = "Sidebar shortcut roots for the server file browser", body = ServerFsRootsResponse),
    ),
    tag = "server_fs"
)]
pub async fn fs_roots(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ServerFsRootsQuery>,
) -> Result<Json<ServerFsRootsResponse>, ApiError> {
    let policy = state.data_root_policy.clone();
    let session_dir = active_session_dir_for_state(&state, query.session_id.as_deref()).await;

    let response = tokio::task::spawn_blocking(move || build_roots_response(&policy, session_dir))
        .await
        .map_err(|error| ApiError::internal(format!("fs roots task failed: {error}")))?;
    Ok(Json(response))
}

fn build_roots_response(
    policy: &DataRootPolicy,
    session_dir: Option<PathBuf>,
) -> ServerFsRootsResponse {
    let mut roots = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    if let Some(dir) = session_dir.filter(|p| p.is_dir()) {
        let canonical = fs::canonicalize(&dir).unwrap_or(dir);
        if seen.insert(canonical.clone()) {
            roots.push(ServerFsRootResource {
                id: "current_session".to_string(),
                label: "Current Session".to_string(),
                path: canonical.to_string_lossy().into_owned(),
                kind: ServerFsRootKind::CurrentSession,
                writable: is_dir_writable(&canonical),
            });
        }
    }

    for entry in policy.allowed_roots() {
        if entry.id == "session_files_root" {
            continue;
        }
        if seen.insert(entry.path.clone()) {
            let kind = if entry.id == "data_root" {
                ServerFsRootKind::DataRoot
            } else {
                ServerFsRootKind::ExtraDataRoot
            };
            roots.push(ServerFsRootResource {
                id: entry.id.clone(),
                label: entry.label.clone(),
                path: entry.path.to_string_lossy().into_owned(),
                kind,
                writable: entry.writable,
            });
        }
    }

    if let Ok((workspace, _)) = Workspace::open_default() {
        if let Ok(saved_roots) = workspace.roots() {
            for (idx, saved) in saved_roots.into_iter().enumerate() {
                if !saved.enabled {
                    continue;
                }
                let path = PathBuf::from(&saved.path);
                if !path.is_dir() || !policy.is_path_within_policy(&path, None) {
                    continue;
                }
                let canonical = fs::canonicalize(&path).unwrap_or(path);
                if seen.insert(canonical.clone()) {
                    let label = canonical
                        .file_name()
                        .and_then(OsStr::to_str)
                        .filter(|name| !name.is_empty())
                        .map(|name| name.to_string())
                        .unwrap_or_else(|| format!("Workspace {}", idx + 1));
                    roots.push(ServerFsRootResource {
                        id: format!("workspace_{idx}"),
                        label,
                        path: canonical.to_string_lossy().into_owned(),
                        kind: ServerFsRootKind::WorkspaceRoot,
                        writable: is_dir_writable(&canonical),
                    });
                }
            }
        }
    }

    ServerFsRootsResponse {
        roots,
        browse_root_locked: policy.is_locked(),
        default_path: policy.primary_data_root().to_string_lossy().into_owned(),
    }
}

#[utoipa::path(
    get,
    path = "/v2/fs/browse",
    params(ServerFsBrowseQuery),
    responses(
        (status = 200, description = "Jailed server directory listing", body = ServerFsBrowseResponse),
        (status = 400, description = "Invalid path or non-directory target"),
        (status = 403, description = "Path outside data_root or unreadable"),
        (status = 404, description = "Directory not found"),
    ),
    tag = "server_fs"
)]
pub async fn fs_browse(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ServerFsBrowseQuery>,
) -> Result<Json<ServerFsBrowseResponse>, ApiError> {
    let policy = state.data_root_policy.clone();
    let session_dir = active_session_dir_for_state(&state, query.session_id.as_deref()).await;
    let include_hidden = query.include_hidden.unwrap_or(false);
    let ext_filters: Vec<String> = query
        .filter_ext
        .as_deref()
        .map(|raw| {
            raw.split(',')
                .map(|ext| ext.trim().to_ascii_lowercase())
                .filter(|ext| !ext.is_empty())
                .map(|ext| {
                    if ext.starts_with('.') {
                        ext
                    } else {
                        format!(".{ext}")
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let requested = query
        .path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let response = tokio::task::spawn_blocking(move || -> Result<ServerFsBrowseResponse, ApiError> {
        browse_server_directory_blocking(
            &policy,
            requested.as_deref(),
            session_dir.as_deref(),
            include_hidden,
            &ext_filters,
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("fs browse task failed: {error}")))??;
    Ok(Json(response))
}

pub(crate) fn browse_server_directory_blocking(
    policy: &DataRootPolicy,
    requested_path: Option<&str>,
    session_dir: Option<&Path>,
    include_hidden: bool,
    ext_filters: &[String],
) -> Result<ServerFsBrowseResponse, ApiError> {
    let resolved = match requested_path {
        Some(raw) => policy.resolve_existing_entry(raw, session_dir)?,
        None => policy.resolve_existing_entry(
            &policy.primary_data_root().to_string_lossy(),
            session_dir,
        )?,
    };

    if !resolved.canonical.is_dir() {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "path_not_directory",
            format!("expected a directory, got '{}'", resolved.canonical.display()),
        ));
    }

    let read_dir = fs::read_dir(&resolved.canonical).map_err(|error| {
        ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "path_unreadable",
            format!(
                "cannot read directory '{}': {error}",
                resolved.canonical.display()
            ),
        )
    })?;

    let mut entries = Vec::new();
    let mut truncated = false;

    for raw_entry in read_dir.flatten() {
        let path = raw_entry.path();
        let Some(name) = path.file_name().and_then(OsStr::to_str).map(str::to_string) else {
            continue;
        };
        if !include_hidden && name.starts_with('.') {
            continue;
        }

        let sym_meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        let canonical_entry = if is_symlink_or_reparse(&sym_meta) {
            match fs::canonicalize(&path) {
                Ok(target) => {
                    if policy.is_locked() && !policy.is_path_within_policy(&target, session_dir) {
                        continue;
                    }
                    target
                }
                Err(_) => {
                    if policy.is_locked() {
                        continue;
                    }
                    path.clone()
                }
            }
        } else {
            path.clone()
        };

        let meta = match fs::metadata(&canonical_entry) {
            Ok(meta) => meta,
            Err(_) => {
                if !ext_filters.is_empty() {
                    continue;
                }
                if entries.len() >= MAX_BROWSE_ENTRIES {
                    truncated = true;
                    break;
                }
                entries.push(ServerFsEntryResource {
                    name,
                    path: canonical_entry.to_string_lossy().into_owned(),
                    kind: ServerFsEntryKind::File,
                    size_bytes: None,
                    modified_unix_ms: None,
                    readable: false,
                    writable: false,
                });
                continue;
            }
        };

        let is_dir = meta.is_dir();
        let kind = classify_fs_entry(&canonical_entry, &name, is_dir);

        if !is_dir && !ext_filters.is_empty() {
            let lower = name.to_ascii_lowercase();
            if !ext_filters.iter().any(|ext| lower.ends_with(ext)) {
                continue;
            }
        }

        if entries.len() >= MAX_BROWSE_ENTRIES {
            truncated = true;
            break;
        }

        let (size_bytes, readable, writable) = if is_dir {
            (
                None,
                fs::read_dir(&canonical_entry).is_ok(),
                is_dir_writable(&canonical_entry),
            )
        } else {
            (
                Some(meta.len()),
                File::open(&canonical_entry).is_ok(),
                !meta.permissions().readonly(),
            )
        };

        entries.push(ServerFsEntryResource {
            name,
            path: canonical_entry.to_string_lossy().into_owned(),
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

    let parent_path = if policy.is_locked() && policy.is_jail_root(&resolved.canonical) {
        None
    } else {
        resolved
            .canonical
            .parent()
            .filter(|parent| {
                !policy.is_locked() || policy.is_path_within_policy(parent, session_dir)
            })
            .map(|parent| parent.to_string_lossy().into_owned())
    };

    Ok(ServerFsBrowseResponse {
        current_path: resolved.canonical.to_string_lossy().into_owned(),
        parent_path,
        root_id: resolved.root_id,
        browse_root_locked: policy.is_locked(),
        truncated,
        entries,
    })
}

#[utoipa::path(
    post,
    path = "/v2/fs/mkdir",
    request_body = ServerFsMkdirRequest,
    responses(
        (status = 201, description = "Created subdirectory", body = ServerFsEntryResource),
        (status = 400, description = "Invalid folder name or parent"),
        (status = 403, description = "Path outside data_root or read-only"),
        (status = 409, description = "Entry already exists"),
    ),
    tag = "server_fs"
)]
pub async fn fs_mkdir(
    State(state): State<Arc<AppState>>,
    Json(request): Json<ServerFsMkdirRequest>,
) -> Result<(StatusCode, Json<ServerFsEntryResource>), ApiError> {
    let policy = state.data_root_policy.clone();
    let session_dir = active_session_dir_for_state(&state, None).await;
    let entry = tokio::task::spawn_blocking(move || {
        validate_single_segment_name(OsStr::new(&request.name))?;
        let parent = policy.resolve_existing_entry(&request.parent_path, session_dir.as_deref())?;
        if !parent.canonical.is_dir() {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "path_not_directory",
                format!("parent '{}' is not a directory", parent.canonical.display()),
            ));
        }
        let target_raw = parent.canonical.join(&request.name);
        let validated =
            policy.resolve_new_target(&target_raw.to_string_lossy(), session_dir.as_deref())?;

        let anchored = open_anchored_dir_nofollow(&parent.canonical, &[], false)?;
        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::fd::AsRawFd;
            let cname = CString::new(request.name.as_bytes())
                .map_err(|_| ApiError::bad_request("directory name contains NUL byte"))?;
            let rc = unsafe { libc::mkdirat(anchored.dir_fd.as_raw_fd(), cname.as_ptr(), 0o755) };
            if rc < 0 {
                return Err(map_mkdir_error(io::Error::last_os_error(), &request.name));
            }
        }
        #[cfg(not(unix))]
        {
            let _ = anchored;
            fs::create_dir(&validated.full_target)
                .map_err(|err| map_mkdir_error(err, &request.name))?;
        }

        let meta = fs::metadata(&validated.full_target).ok();
        Ok(ServerFsEntryResource {
            name: request.name,
            path: validated.full_target.to_string_lossy().into_owned(),
            kind: ServerFsEntryKind::Dir,
            size_bytes: None,
            modified_unix_ms: meta.as_ref().and_then(modified_unix_ms),
            readable: true,
            writable: is_dir_writable(&validated.full_target),
        })
    })
    .await
    .map_err(|error| ApiError::internal(format!("fs mkdir task failed: {error}")))??;

    Ok((StatusCode::CREATED, Json(entry)))
}

fn map_mkdir_error(error: io::Error, name: &str) -> ApiError {
    match error.kind() {
        io::ErrorKind::AlreadyExists => {
            ApiError::conflict_with_code("already_exists", format!("entry '{name}' already exists"))
        }
        io::ErrorKind::PermissionDenied => ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "path_read_only",
            format!("cannot create directory '{name}': permission denied"),
        ),
        _ => ApiError::internal(format!("failed to create directory '{name}': {error}")),
    }
}

#[utoipa::path(
    post,
    path = "/v2/fs/rename",
    request_body = ServerFsRenameRequest,
    responses(
        (status = 200, description = "Renamed entry", body = ServerFsEntryResource),
        (status = 400, description = "Invalid path or new name"),
        (status = 403, description = "Path outside data_root or protected root"),
        (status = 404, description = "Source entry not found"),
        (status = 409, description = "Target name already exists"),
    ),
    tag = "server_fs"
)]
pub async fn fs_rename(
    State(state): State<Arc<AppState>>,
    Json(request): Json<ServerFsRenameRequest>,
) -> Result<Json<ServerFsEntryResource>, ApiError> {
    let policy = state.data_root_policy.clone();
    let session_dir = active_session_dir_for_state(&state, None).await;
    let entry = tokio::task::spawn_blocking(move || {
        validate_single_segment_name(OsStr::new(&request.new_name))?;
        let source = policy.resolve_existing_entry(&request.path, session_dir.as_deref())?;
        if policy.is_protected_root(&source.canonical) {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "protected_root",
                "cannot rename a protected server data root",
            ));
        }
        let parent = source.canonical.parent().ok_or_else(|| {
            ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "protected_root",
                "cannot rename filesystem root",
            )
        })?;
        let target_path = parent.join(&request.new_name);
        let validated =
            policy.resolve_new_target(&target_path.to_string_lossy(), session_dir.as_deref())?;
        if validated.full_target.exists() || fs::symlink_metadata(&validated.full_target).is_ok() {
            return Err(ApiError::conflict_with_code(
                "already_exists",
                format!("entry '{}' already exists", request.new_name),
            ));
        }

        let old_name = source
            .canonical
            .file_name()
            .ok_or_else(|| ApiError::bad_request("source path has no filename"))?;
        let anchored = open_anchored_dir_nofollow(parent, &[], false)?;
        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::fd::AsRawFd;
            use std::os::unix::ffi::OsStrExt;
            let c_old = CString::new(old_name.as_bytes())
                .map_err(|_| ApiError::bad_request("invalid source name"))?;
            let c_new = CString::new(request.new_name.as_bytes())
                .map_err(|_| ApiError::bad_request("invalid new name"))?;
            let rc = unsafe {
                libc::renameat(
                    anchored.dir_fd.as_raw_fd(),
                    c_old.as_ptr(),
                    anchored.dir_fd.as_raw_fd(),
                    c_new.as_ptr(),
                )
            };
            if rc < 0 {
                return Err(ApiError::internal(format!(
                    "rename failed: {}",
                    io::Error::last_os_error()
                )));
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (anchored, old_name);
            fs::rename(&source.canonical, &validated.full_target)
                .map_err(|err| ApiError::internal(format!("rename failed: {err}")))?;
        }

        let meta = fs::metadata(&validated.full_target).map_err(|err| {
            ApiError::internal(format!("renamed target could not be inspected: {err}"))
        })?;
        let is_dir = meta.is_dir();
        let kind = classify_fs_entry(&validated.full_target, &request.new_name, is_dir);
        Ok(ServerFsEntryResource {
            name: request.new_name,
            path: validated.full_target.to_string_lossy().into_owned(),
            kind,
            size_bytes: if is_dir { None } else { Some(meta.len()) },
            modified_unix_ms: modified_unix_ms(&meta),
            readable: true,
            writable: if is_dir {
                is_dir_writable(&validated.full_target)
            } else {
                !meta.permissions().readonly()
            },
        })
    })
    .await
    .map_err(|error| ApiError::internal(format!("fs rename task failed: {error}")))??;

    Ok(Json(entry))
}

#[utoipa::path(
    delete,
    path = "/v2/fs/entry",
    params(ServerFsDeleteQuery),
    responses(
        (status = 200, description = "Deleted file or directory", body = ServerFsDeleteResponse),
        (status = 400, description = "Invalid path or non-empty directory without recursive=true"),
        (status = 403, description = "Path outside data_root or protected root"),
        (status = 404, description = "Entry not found"),
    ),
    tag = "server_fs"
)]
pub async fn fs_delete_entry(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ServerFsDeleteQuery>,
) -> Result<Json<ServerFsDeleteResponse>, ApiError> {
    let policy = state.data_root_policy.clone();
    let session_dir = active_session_dir_for_state(&state, None).await;
    let recursive = query.recursive.unwrap_or(false);

    let response = tokio::task::spawn_blocking(move || -> Result<ServerFsDeleteResponse, ApiError> {
        let resolved = policy.resolve_existing_entry(&query.path, session_dir.as_deref())?;
        if policy.is_protected_root(&resolved.canonical) {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "protected_root",
                "refusing to delete a protected server data root or state directory",
            ));
        }
        let meta = fs::symlink_metadata(&resolved.canonical).map_err(|error| {
            ApiError::not_found_with_code(
                "file_not_found",
                format!("entry '{}' not found: {error}", resolved.canonical.display()),
            )
        })?;
        if is_symlink_or_reparse(&meta) {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "path_outside_data_root",
                "refusing to follow or delete a symlink via server_fs",
            ));
        }
        let was_dir = meta.is_dir();
        if was_dir {
            if recursive {
                remove_dir_tree_nofollow(&resolved.canonical)?;
            } else {
                fs::remove_dir(&resolved.canonical).map_err(|error| {
                    ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "directory_not_empty",
                        format!(
                            "directory '{}' could not be removed (pass recursive=true for non-empty directories): {error}",
                            resolved.canonical.display()
                        ),
                    )
                })?;
            }
        } else {
            fs::remove_file(&resolved.canonical).map_err(|error| {
                ApiError::internal(format!(
                    "failed to delete '{}': {error}",
                    resolved.canonical.display()
                ))
            })?;
        }
        Ok(ServerFsDeleteResponse {
            deleted_path: resolved.canonical.to_string_lossy().into_owned(),
            was_dir,
        })
    })
    .await
    .map_err(|error| ApiError::internal(format!("fs delete task failed: {error}")))??;

    Ok(Json(response))
}

#[utoipa::path(
    get,
    path = "/v2/fs/read",
    params(ServerFsReadQuery),
    responses(
        (status = 200, description = "Bounded UTF-8 text file content", body = ServerFsReadResponse),
        (status = 400, description = "Invalid path or non-file target"),
        (status = 403, description = "Path outside data_root or unreadable"),
        (status = 404, description = "File not found"),
        (status = 415, description = "File is binary or not valid UTF-8"),
    ),
    tag = "server_fs"
)]
pub async fn fs_read(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ServerFsReadQuery>,
) -> Result<Json<ServerFsReadResponse>, ApiError> {
    let policy = state.data_root_policy.clone();
    let max_bytes = query
        .max_bytes
        .unwrap_or(state.server_config.max_text_read_bytes)
        .min(state.server_config.max_text_read_bytes);
    let session_dir = active_session_dir_for_state(&state, None).await;

    let response = tokio::task::spawn_blocking(move || -> Result<ServerFsReadResponse, ApiError> {
        let resolved = policy.resolve_existing_entry(&query.path, session_dir.as_deref())?;
        let (content, size_bytes, sha256, truncated) =
            read_utf8_file_bounded(&resolved.canonical, max_bytes)?;
        let name = resolved
            .canonical
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or_default()
            .to_string();
        Ok(ServerFsReadResponse {
            path: resolved.canonical.to_string_lossy().into_owned(),
            name,
            size_bytes,
            sha256,
            content,
            truncated,
        })
    })
    .await
    .map_err(|error| ApiError::internal(format!("fs read task failed: {error}")))??;

    Ok(Json(response))
}

#[utoipa::path(
    get,
    path = "/v2/fs/download",
    params(ServerFsDownloadQuery),
    responses(
        (status = 200, description = "Streamed binary download of a file within DataRootPolicy", content_type = "application/octet-stream"),
        (status = 400, description = "Invalid path or non-file target"),
        (status = 403, description = "Path outside data_root or unreadable"),
        (status = 404, description = "File not found"),
    ),
    tag = "server_fs"
)]
pub async fn fs_download(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ServerFsDownloadQuery>,
) -> Result<Response, ApiError> {
    let policy = state.data_root_policy.clone();
    let session_dir = active_session_dir_for_state(&state, None).await;
    let resolved = tokio::task::spawn_blocking(move || {
        policy.resolve_existing_entry(&query.path, session_dir.as_deref())
    })
    .await
    .map_err(|error| ApiError::internal(format!("fs download resolve failed: {error}")))??;

    let download_name = resolved
        .canonical
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("download.bin")
        .to_string();
    stream_existing_file_response(resolved.canonical, &download_name)
}

#[utoipa::path(
    post,
    path = "/v2/fs/upload",
    responses(
        (status = 201, description = "Uploaded one or more files into the target server directory", body = ServerFsUploadResponse),
        (status = 400, description = "Invalid multipart payload or target directory"),
        (status = 403, description = "Target directory outside data_root or read-only"),
        (status = 409, description = "File already exists (conflict_policy=fail)"),
        (status = 413, description = "Upload exceeds max_upload_bytes"),
    ),
    tag = "server_fs"
)]
pub async fn fs_upload(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<ServerFsUploadResponse>), ApiError> {
    let policy = state.data_root_policy.clone();
    let max_upload_bytes = state.server_config.max_upload_bytes;
    let session_dir = active_session_dir_for_state(&state, None).await;

    let mut target_dir: Option<PathBuf> = None;
    let mut conflict_policy = UploadConflictPolicy::Fail;
    let mut uploaded = Vec::new();
    let mut total_received: u64 = 0;

    while let Some(field) = multipart.next_field().await.map_err(|error| {
        ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_multipart_payload",
            format!("failed reading multipart field: {error}"),
        )
    })? {
        let field_name = field.name().unwrap_or_default().to_string();
        match field_name.as_str() {
            "target_dir" => {
                let raw = field.text().await.map_err(|error| {
                    ApiError::bad_request(format!("invalid target_dir field: {error}"))
                })?;
                let resolved = policy.resolve_existing_entry(&raw, session_dir.as_deref())?;
                if !resolved.canonical.is_dir() {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "path_not_directory",
                        format!(
                            "target_dir '{}' is not a directory",
                            resolved.canonical.display()
                        ),
                    ));
                }
                let _anchored = open_anchored_dir_nofollow(&resolved.canonical, &[], false)?;
                target_dir = Some(resolved.canonical);
            }
            "conflict_policy" => {
                let raw = field.text().await.map_err(|error| {
                    ApiError::bad_request(format!("invalid conflict_policy field: {error}"))
                })?;
                conflict_policy =
                    UploadConflictPolicy::parse_str(&raw).map_err(ApiError::bad_request)?;
            }
            "file" | "files" => {
                let dir = match target_dir.as_ref() {
                    Some(dir) => dir.clone(),
                    None => policy.primary_data_root().to_path_buf(),
                };
                let raw_file_name = field
                    .file_name()
                    .map(str::to_string)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        ApiError::bad_request("multipart file part is missing filename")
                    })?;
                let base_name = raw_file_name
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(&raw_file_name)
                    .to_string();
                validate_single_segment_name(OsStr::new(&base_name))?;
                let _ = policy.resolve_new_target(
                    &dir.join(&base_name).to_string_lossy(),
                    session_dir.as_deref(),
                )?;

                let (mut part_guard, size_bytes, sha256) = stream_field_to_part(
                    &dir,
                    field,
                    max_upload_bytes,
                    &mut total_received,
                )
                .await?;

                let (final_path, final_name, renamed_from) = publish_part_file_with_policy(
                    &dir,
                    &mut part_guard,
                    &base_name,
                    conflict_policy,
                )?;
                let kind = classify_fs_entry(&final_path, &final_name, false);
                uploaded.push(ServerFsUploadedFileResource {
                    path: final_path.to_string_lossy().into_owned(),
                    name: final_name,
                    size_bytes,
                    sha256,
                    kind,
                    renamed_from,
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

    let resolved_dir = target_dir.unwrap_or_else(|| policy.primary_data_root().to_path_buf());
    Ok((
        StatusCode::CREATED,
        Json(ServerFsUploadResponse {
            target_dir: resolved_dir.to_string_lossy().into_owned(),
            uploaded,
        }),
    ))
}
