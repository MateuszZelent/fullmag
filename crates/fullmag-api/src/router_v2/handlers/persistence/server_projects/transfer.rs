//! Streaming multipart upload and download handlers for server-side `.fms`
//! project archives and large session import archives (`O(1)` memory).

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{Multipart, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use fullmag_application::{FileProjectRepository, ProjectRepository, ProjectSource};
use fullmag_session::preflight_fms_staged;
use fullmag_workspace::{Actor, ItemKind, Workspace};
use fullmag_workspace_inspect::scanner::{describe, store_observed};

use crate::data_root::{is_dir_writable, validate_single_segment_name};
use crate::error::ApiError;
use crate::router_v2::handlers::fs::{
    active_session_dir_for_state, publish_part_file_with_policy, stream_existing_file_response,
    stream_field_to_part, PartFileGuard,
};
use crate::router_v2::handlers::workspace_limits::workspace_db_path;
use crate::schemas::server_fs::UploadConflictPolicy;
use crate::schemas::server_projects::{
    ServerProjectDownloadQuery, ServerProjectUploadResponse,
    SessionArchiveRequiresImportErrorResource, StagedSessionImportUploadResponse,
};
use crate::types::AppState;

use super::support::{
    ensure_fms_extension, inspect_fms_zip_kind, open_server_project_blocking,
    resolve_project_path_or_item, session_archive_requires_import_response, FmsArchiveKind,
    IMPORT_PREFLIGHT_SUBDIR, PROJECT_UPLOADS_SUBDIR, STAGED_IMPORTS_SUBDIR,
};

struct TempDirGuard {
    path: PathBuf,
    armed: bool,
}

impl TempDirGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

fn parse_bool_field(raw: &str, default: bool) -> bool {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => default,
    }
}

fn parse_conflict_policy_field(raw: &str) -> Result<UploadConflictPolicy, ApiError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "fail" | "reject" => Ok(UploadConflictPolicy::Fail),
        "overwrite" => Ok(UploadConflictPolicy::Overwrite),
        "auto_rename" | "auto-rename" => Ok(UploadConflictPolicy::AutoRename),
        other => Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_conflict_policy",
            format!(
                "unsupported conflict_policy '{other}'; expected fail, overwrite, or auto_rename"
            ),
        )),
    }
}

fn move_or_stream_copy_part(src_part: &Path, dst_dir: &Path) -> Result<PartFileGuard, ApiError> {
    let dst_part = dst_dir.join(format!(".fullmag-project-{}.part", uuid::Uuid::new_v4()));
    let guard = PartFileGuard::new(dst_part.clone());
    if fs::rename(src_part, &dst_part).is_ok() {
        return Ok(guard);
    }
    let mut reader = File::open(src_part).map_err(|error| {
        ApiError::internal(format!("failed to open staged project upload: {error}"))
    })?;
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&dst_part)
        .map_err(|error| {
            ApiError::with_status_and_code(
                if error.kind() == io::ErrorKind::PermissionDenied {
                    StatusCode::FORBIDDEN
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                },
                "upload_staging_failed",
                format!("failed to create target project staging file: {error}"),
            )
        })?;
    io::copy(&mut reader, &mut writer).map_err(|error| {
        ApiError::internal(format!(
            "failed copying uploaded project to target directory: {error}"
        ))
    })?;
    writer.sync_all().map_err(|error| {
        ApiError::internal(format!(
            "failed syncing uploaded project in target directory: {error}"
        ))
    })?;
    Ok(guard)
}

/// `POST /v2/persistence/projects/upload`
///
/// Streaming `multipart/form-data` upload of a `.fms` project archive (O(1) RAM).
/// Fields: `file` (required), optional `target_dir`, `open` (default `true`),
/// `include_archive_base64` (default `false`), `conflict_policy` (`fail` | `overwrite` | `auto_rename`).
#[utoipa::path(
    post,
    path = "/v2/persistence/projects/upload",
    responses(
        (status = 201, description = "Uploaded .fms project archive (and optionally opened it)", body = ServerProjectUploadResponse),
        (status = 400, description = "Invalid multipart payload or invalid .fms project"),
        (status = 403, description = "target_dir lies outside DataRootPolicy or is read-only"),
        (status = 409, description = "Target file already exists under conflict_policy=fail"),
        (status = 413, description = "Uploaded archive exceeds max_upload_bytes"),
        (status = 422, description = "Uploaded file is a pure session archive; staged_import_token returned for 1-click session import", body = SessionArchiveRequiresImportErrorResource),
    ),
    tag = "persistence"
)]
pub async fn upload_project_server(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<Response, ApiError> {
    let policy = state.data_root_policy.clone();
    let max_upload_bytes = state.server_config.max_upload_bytes;
    let workspace_root = state.current_workspace_root.clone();
    let db_path = workspace_db_path(&state)?;
    let session_dir = active_session_dir_for_state(&state, None).await;

    let temp_upload_path = policy
        .state_tmp_dir()
        .join(PROJECT_UPLOADS_SUBDIR)
        .join(uuid::Uuid::new_v4().simple().to_string());
    fs::create_dir_all(&temp_upload_path).map_err(|error| {
        ApiError::internal(format!(
            "failed to create project upload staging directory: {error}"
        ))
    })?;
    let mut temp_upload_dir = TempDirGuard::new(temp_upload_path);

    let mut target_dir_raw: Option<String> = None;
    let mut should_open = true;
    let mut include_archive_base64 = false;
    let mut conflict_policy = UploadConflictPolicy::Fail;
    let mut staged_file: Option<(PartFileGuard, String, u64, String)> = None;
    let mut total_received: u64 = 0;

    while let Some(field) = multipart.next_field().await.map_err(|error| {
        ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_multipart_payload",
            format!("failed reading multipart upload: {error}"),
        )
    })? {
        let field_name = field.name().unwrap_or_default().to_string();
        match field_name.as_str() {
            "target_dir" => {
                let text = field.text().await.map_err(|error| {
                    ApiError::bad_request(format!("invalid target_dir: {error}"))
                })?;
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    target_dir_raw = Some(trimmed.to_string());
                }
            }
            "open" => {
                let text = field
                    .text()
                    .await
                    .map_err(|error| ApiError::bad_request(format!("invalid open flag: {error}")))?;
                should_open = parse_bool_field(&text, true);
            }
            "include_archive_base64" => {
                let text = field.text().await.map_err(|error| {
                    ApiError::bad_request(format!("invalid include_archive_base64 flag: {error}"))
                })?;
                include_archive_base64 = parse_bool_field(&text, false);
            }
            "conflict_policy" => {
                let text = field.text().await.map_err(|error| {
                    ApiError::bad_request(format!("invalid conflict_policy: {error}"))
                })?;
                conflict_policy = parse_conflict_policy_field(&text)?;
            }
            "file" => {
                if staged_file.is_some() {
                    return Err(ApiError::bad_request(
                        "projects/upload accepts exactly one `file` field",
                    ));
                }
                let raw_name = field
                    .file_name()
                    .map(str::to_string)
                    .unwrap_or_else(|| "uploaded-project.fms".to_string());
                let leaf_name = Path::new(&raw_name)
                    .file_name()
                    .and_then(OsStr::to_str)
                    .unwrap_or("uploaded-project.fms")
                    .to_string();
                validate_single_segment_name(OsStr::new(&leaf_name))?;
                ensure_fms_extension(Path::new(&leaf_name))?;

                let (guard, size_bytes, sha256) = stream_field_to_part(
                    temp_upload_dir.path(),
                    field,
                    max_upload_bytes,
                    &mut total_received,
                )
                .await?;
                staged_file = Some((guard, leaf_name, size_bytes, sha256));
            }
            _ => {}
        }
    }

    let Some((mut temp_part_guard, desired_name, size_bytes, sha256)) = staged_file else {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "file_required",
            "multipart upload must include a `.fms` `file` field",
        ));
    };

    tokio::task::spawn_blocking(move || {
        // Pure session archive discrimination BEFORE touching `target_dir`.
        if inspect_fms_zip_kind(temp_part_guard.path())? == FmsArchiveKind::PureSession {
            let staged_dir = policy.state_tmp_dir().join(STAGED_IMPORTS_SUBDIR);
            fs::create_dir_all(&staged_dir).map_err(|error| {
                ApiError::internal(format!("failed to prepare staged-imports directory: {error}"))
            })?;
            let token = uuid::Uuid::new_v4().simple().to_string();
            let staged_path = staged_dir.join(format!("{token}.fms"));
            fs::rename(temp_part_guard.path(), &staged_path).map_err(|error| {
                ApiError::internal(format!("failed staging session archive for import: {error}"))
            })?;
            temp_part_guard.disarm();
            return Ok(session_archive_requires_import_response(None, Some(token)));
        }

        // Validate staged project archive BEFORE publishing into `target_dir` so corrupt
        // uploads never overwrite or pollute an existing `.fms` file on disk.
        FileProjectRepository::new()
            .open(ProjectSource::Path(temp_part_guard.path().to_path_buf()))
            .map_err(|error| {
                ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "invalid_project_document",
                    format!("uploaded file is not a valid Fullmag project archive: {error}"),
                )
            })?;

        let (final_disk_path, final_name, renamed_from, reported_server_path) =
            if let Some(raw_dir) = target_dir_raw.as_deref() {
                let resolved_dir =
                    policy.resolve_existing_entry(raw_dir, session_dir.as_deref())?;
                if !resolved_dir.canonical.is_dir() {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "path_not_directory",
                        format!(
                            "target_dir '{}' is not a directory",
                            resolved_dir.canonical.display()
                        ),
                    ));
                }
                if !is_dir_writable(&resolved_dir.canonical) {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::FORBIDDEN,
                        "path_read_only",
                        format!(
                            "target_dir '{}' is not writable",
                            resolved_dir.canonical.display()
                        ),
                    ));
                }
                let mut target_part_guard =
                    move_or_stream_copy_part(temp_part_guard.path(), &resolved_dir.canonical)?;
                let (published_path, published_name, renamed) = publish_part_file_with_policy(
                    &resolved_dir.canonical,
                    &mut target_part_guard,
                    &desired_name,
                    conflict_policy,
                )
                .map_err(|mut error| {
                    if error.code.as_deref() == Some("file_exists") {
                        error.code = Some("file_already_exists".to_string());
                    }
                    error
                })?;
                let _ = fs::remove_file(temp_part_guard.path());
                temp_part_guard.disarm();
                let display = published_path.display().to_string();
                (published_path, published_name, renamed, Some(display))
            } else {
                // Detached temporary upload in `<state_root>/tmp/project-uploads/<uuid>/<name>.fms`.
                // Never expose the ephemeral state_root path as `server_path`.
                let temp_final = temp_upload_dir.path().join(&desired_name);
                fs::rename(temp_part_guard.path(), &temp_final).map_err(|error| {
                    ApiError::internal(format!(
                        "failed finalizing temporary project upload: {error}"
                    ))
                })?;
                temp_part_guard.disarm();
                (temp_final, desired_name, None, None)
            };

        let project = if should_open {
            Some(open_server_project_blocking(
                &final_disk_path,
                reported_server_path.clone(),
                None,
                include_archive_base64,
                max_upload_bytes,
                &workspace_root,
                reported_server_path.as_ref().map(|_| db_path.as_path()),
            )?)
        } else {
            None
        };

        let workspace_item_id = project
            .as_ref()
            .and_then(|doc| doc.workspace_item_id.clone())
            .or_else(|| {
                reported_server_path.as_ref().and_then(|_| {
                    let (ws, _) = Workspace::open(&db_path).ok()?;
                    if ws.read_only_reason().is_some() {
                        return None;
                    }
                    let described = describe(&final_disk_path, ItemKind::Project);
                    store_observed(&ws, &described, Actor::Web, true)
                        .ok()
                        .map(|r| r.item_id.to_string())
                })
            });

        if reported_server_path.is_none() {
            temp_upload_dir.disarm();
        }
        Ok((
            StatusCode::CREATED,
            Json(ServerProjectUploadResponse {
                server_path: reported_server_path,
                name: final_name,
                size_bytes,
                sha256,
                renamed_from,
                workspace_item_id,
                project,
            }),
        )
            .into_response())
    })
    .await
    .map_err(|error| ApiError::internal(format!("upload project task failed: {error}")))?
}

/// `GET /v2/persistence/projects/download?path=<abs>` (or `?workspace_item_id=<id>`)
#[utoipa::path(
    get,
    path = "/v2/persistence/projects/download",
    params(ServerProjectDownloadQuery),
    responses(
        (status = 200, description = "Streaming .fms project archive download", content_type = "application/octet-stream"),
        (status = 400, description = "Invalid selector or non-.fms file"),
        (status = 403, description = "Requested project path lies outside DataRootPolicy"),
        (status = 404, description = "Project file or workspace item not found"),
    ),
    tag = "persistence"
)]
pub async fn download_project_server(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ServerProjectDownloadQuery>,
) -> Result<Response, ApiError> {
    let policy = state.data_root_policy.clone();
    let db_path = workspace_db_path(&state)?;
    let session_dir = active_session_dir_for_state(&state, None).await;

    let canonical = tokio::task::spawn_blocking(move || {
        let (canonical, _) = resolve_project_path_or_item(
            &policy,
            &db_path,
            query.path.as_deref(),
            query.workspace_item_id.as_deref(),
            session_dir.as_deref(),
        )?;
        ensure_fms_extension(&canonical)?;
        Ok::<PathBuf, ApiError>(canonical)
    })
    .await
    .map_err(|error| ApiError::internal(format!("download project task failed: {error}")))??;

    let download_name = canonical
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("project.fms")
        .to_string();
    stream_existing_file_response(canonical, &download_name)
}

/// `POST /v2/persistence/imports/upload`
///
/// Dedicated streaming `multipart/form-data` upload for large (`>96 MiB`) session `.fms`
/// archives (O(1) RAM). Stages the validated archive in `<state_root>/tmp/staged-imports/<token>.fms`,
/// runs ADR 0038 `preflight_fms_staged`, and returns `{ staged_import_token, inspection }`.
#[utoipa::path(
    post,
    path = "/v2/persistence/imports/upload",
    responses(
        (status = 200, description = "Session .fms archive staged and preflight-inspected", body = StagedSessionImportUploadResponse),
        (status = 400, description = "Invalid multipart payload or failed ADR 0038 .fms preflight"),
        (status = 413, description = "Uploaded archive exceeds max_upload_bytes"),
    ),
    tag = "persistence"
)]
pub async fn upload_session_import(
    State(state): State<Arc<AppState>>,
    mut multipart: Multipart,
) -> Result<Json<StagedSessionImportUploadResponse>, ApiError> {
    let policy = state.data_root_policy.clone();
    let max_upload_bytes = state.server_config.max_upload_bytes;

    let staged_dir = policy.state_tmp_dir().join(STAGED_IMPORTS_SUBDIR);
    fs::create_dir_all(&staged_dir).map_err(|error| {
        ApiError::internal(format!(
            "failed to prepare staged-imports directory: {error}"
        ))
    })?;

    let mut staged_file: Option<(PartFileGuard, String, u64, String)> = None;
    let mut total_received: u64 = 0;

    while let Some(field) = multipart.next_field().await.map_err(|error| {
        ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_multipart_payload",
            format!("failed reading multipart upload: {error}"),
        )
    })? {
        if field.name() != Some("file") {
            continue;
        }
        if staged_file.is_some() {
            return Err(ApiError::bad_request(
                "imports/upload accepts exactly one `file` field",
            ));
        }
        let raw_name = field
            .file_name()
            .map(str::to_string)
            .unwrap_or_else(|| "session-import.fms".to_string());
        let leaf_name = Path::new(&raw_name)
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or("session-import.fms")
            .to_string();
        validate_single_segment_name(OsStr::new(&leaf_name))?;
        ensure_fms_extension(Path::new(&leaf_name))?;

        let (guard, size_bytes, sha256) = stream_field_to_part(
            &staged_dir,
            field,
            max_upload_bytes,
            &mut total_received,
        )
        .await?;
        staged_file = Some((guard, leaf_name, size_bytes, sha256));
    }

    let Some((mut part_guard, name, size_bytes, sha256)) = staged_file else {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "file_required",
            "multipart upload must include a `.fms` `file` field",
        ));
    };

    let response = tokio::task::spawn_blocking(move || {
        let preflight_root = policy.state_tmp_dir().join(IMPORT_PREFLIGHT_SUBDIR);
        fs::create_dir_all(&preflight_root).map_err(|error| {
            ApiError::internal(format!(
                "failed to prepare import preflight directory: {error}"
            ))
        })?;
        let file = File::open(part_guard.path()).map_err(|error| {
            ApiError::internal(format!("failed opening staged session archive: {error}"))
        })?;
        let staged = preflight_fms_staged(file, &[], &preflight_root).map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_fms_preflight",
                format!("invalid_fms_preflight: {error}"),
            )
        })?;
        let inspection = staged.inspection.clone();
        drop(staged);

        let token = uuid::Uuid::new_v4().simple().to_string();
        let final_path = staged_dir.join(format!("{token}.fms"));
        fs::rename(part_guard.path(), &final_path).map_err(|error| {
            ApiError::internal(format!("failed committing staged session archive: {error}"))
        })?;
        part_guard.disarm();

        Ok::<StagedSessionImportUploadResponse, ApiError>(StagedSessionImportUploadResponse {
            staged_import_token: token,
            name,
            size_bytes,
            sha256,
            inspection,
        })
    })
    .await
    .map_err(|error| ApiError::internal(format!("session import upload task failed: {error}")))??;

    Ok(Json(response))
}
