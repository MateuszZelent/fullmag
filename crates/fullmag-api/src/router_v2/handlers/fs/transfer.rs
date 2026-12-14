//! Streaming file read, download, recursive no-follow delete, and `axum/multipart`
//! `.part` upload helpers shared by `/v2/fs/*`, `/v2/workspace/items/*`, and `/v2/sessions/current/files/*`.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};

use axum::body::{Body, Bytes};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::Response;
use futures_core::Stream;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

use crate::data_root::{is_symlink_or_reparse, validate_single_segment_name};
use crate::error::ApiError;
use crate::schemas::server_fs::UploadConflictPolicy;
use crate::server_mode::DEFAULT_MAX_TEXT_READ_BYTES;

const STREAM_READ_CHUNK_BYTES: usize = 64 * 1024;
const COMPOUND_EXTENSIONS: [&str; 4] = [
    ".zarr.zip",
    ".field-state.json",
    ".mesh.json",
    ".tar.gz",
];

fn open_regular_file_nofollow(path: &Path) -> Result<(File, fs::Metadata), ApiError> {
    let sym_meta = fs::symlink_metadata(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => ApiError::not_found_with_code(
            "file_not_found",
            format!("file '{}' not found", path.display()),
        ),
        io::ErrorKind::PermissionDenied => ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "path_unreadable",
            format!("file '{}' is not readable", path.display()),
        ),
        _ => ApiError::internal(format!("failed to inspect '{}': {error}", path.display())),
    })?;
    if is_symlink_or_reparse(&sym_meta) {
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
        ApiError::internal(format!("failed to stat '{}': {error}", path.display()))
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

/// Bounded UTF-8 text read (`O_NOFOLLOW`, rejects binary/non-UTF-8 with `415`).
pub(crate) fn read_utf8_file_bounded(
    path: &Path,
    max_bytes: u64,
) -> Result<(String, u64, String, bool), ApiError> {
    let limit = max_bytes.clamp(1, DEFAULT_MAX_TEXT_READ_BYTES);
    let (file, meta) = open_regular_file_nofollow(path)?;
    let size_bytes = meta.len();
    let mut buf = Vec::with_capacity(size_bytes.min(limit) as usize);
    file.take(limit + 1).read_to_end(&mut buf).map_err(|error| {
        ApiError::internal(format!("failed to read '{}': {error}", path.display()))
    })?;
    let truncated = (buf.len() as u64) > limit;
    if truncated {
        buf.truncate(limit as usize);
        if let Err(err) = std::str::from_utf8(&buf) {
            if err.error_len().is_none() {
                buf.truncate(err.valid_up_to());
            }
        }
    }
    if buf.contains(&0) {
        return Err(ApiError::with_status_and_code(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            format!("file '{}' appears to be binary (contains NUL bytes)", path.display()),
        ));
    }
    let content = String::from_utf8(buf).map_err(|_| {
        ApiError::with_status_and_code(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            format!("file '{}' is not valid UTF-8 text", path.display()),
        )
    })?;
    let sha256 = format!("{:x}", Sha256::digest(content.as_bytes()));
    Ok((content, size_bytes, sha256, truncated))
}

struct FileChunkStream(mpsc::Receiver<io::Result<Bytes>>);

impl Stream for FileChunkStream {
    type Item = io::Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

/// Sanitize a file name for ASCII-safe `Content-Disposition: attachment; filename="..."`.
pub(crate) fn sanitize_download_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "download.bin".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Stream an existing regular file (`O_NOFOLLOW`, 64 KiB fixed chunks, `O(1)` memory)
/// with `Content-Disposition: attachment`, `Cache-Control: no-store`, and `Content-Length`.
pub(crate) fn stream_existing_file_response(
    path: PathBuf,
    download_name: &str,
) -> Result<Response, ApiError> {
    let (mut file, meta) = open_regular_file_nofollow(&path)?;
    let size_bytes = meta.len();
    let safe_name = sanitize_download_filename(download_name);

    let (sender, receiver) = mpsc::channel::<io::Result<Bytes>>(4);
    tokio::task::spawn_blocking(move || {
        let mut buf = vec![0u8; STREAM_READ_CHUNK_BYTES];
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = Bytes::copy_from_slice(&buf[..n]);
                    if sender.blocking_send(Ok(chunk)).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let _ = sender.blocking_send(Err(error));
                    break;
                }
            }
        }
    });

    let mut response = Response::new(Body::from_stream(FileChunkStream(receiver)));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{safe_name}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, disp);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(len_val) = HeaderValue::from_str(&size_bytes.to_string()) {
        headers.insert(header::CONTENT_LENGTH, len_val);
    }
    Ok(response)
}

/// RAII cleanup guard deleting an incomplete `.part` upload file on drop unless disarmed.
pub(crate) struct PartFileGuard {
    path: PathBuf,
    armed: bool,
}

impl PartFileGuard {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PartFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(crate) fn split_compound_extension(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    for ext in COMPOUND_EXTENSIONS {
        if lower.ends_with(ext) && name.len() > ext.len() {
            let split_at = name.len() - ext.len();
            return (&name[..split_at], &name[split_at..]);
        }
    }
    if let Some(dot) = name.rfind('.') {
        if dot > 0 {
            return (&name[..dot], &name[dot..]);
        }
    }
    (name, "")
}

pub(crate) fn publish_part_file_with_policy(
    target_dir: &Path,
    part_guard: &mut PartFileGuard,
    desired_name: &str,
    policy: UploadConflictPolicy,
) -> Result<(PathBuf, String, Option<String>), ApiError> {
    validate_single_segment_name(OsStr::new(desired_name))?;
    let target_path = target_dir.join(desired_name);

    match policy {
        UploadConflictPolicy::Fail => match fs::hard_link(part_guard.path(), &target_path) {
            Ok(()) => {
                let _ = fs::remove_file(part_guard.path());
                part_guard.disarm();
                Ok((target_path, desired_name.to_string(), None))
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                Err(ApiError::conflict_with_code(
                    "file_exists",
                    format!("file '{desired_name}' already exists in target directory"),
                ))
            }
            Err(error) => Err(ApiError::internal(format!(
                "failed to publish uploaded file '{}': {error}",
                target_path.display()
            ))),
        },
        UploadConflictPolicy::Overwrite => {
            if let Ok(meta) = fs::symlink_metadata(&target_path) {
                if is_symlink_or_reparse(&meta) {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::FORBIDDEN,
                        "path_outside_data_root",
                        format!(
                            "refusing to overwrite symbolic link '{}'",
                            target_path.display()
                        ),
                    ));
                }
                if meta.is_dir() {
                    return Err(ApiError::conflict_with_code(
                        "target_is_directory",
                        format!("cannot overwrite directory '{desired_name}' with a file"),
                    ));
                }
            }
            fs::rename(part_guard.path(), &target_path).map_err(|error| {
                ApiError::internal(format!(
                    "failed to publish uploaded file '{}': {error}",
                    target_path.display()
                ))
            })?;
            part_guard.disarm();
            Ok((target_path, desired_name.to_string(), None))
        }
        UploadConflictPolicy::AutoRename => {
            if fs::hard_link(part_guard.path(), &target_path).is_ok() {
                let _ = fs::remove_file(part_guard.path());
                part_guard.disarm();
                return Ok((target_path, desired_name.to_string(), None));
            }
            let (stem, ext) = split_compound_extension(desired_name);
            for counter in 1..=9999u32 {
                let candidate_name = format!("{stem}-{counter}{ext}");
                let candidate_path = target_dir.join(&candidate_name);
                match fs::hard_link(part_guard.path(), &candidate_path) {
                    Ok(()) => {
                        let _ = fs::remove_file(part_guard.path());
                        part_guard.disarm();
                        return Ok((
                            candidate_path,
                            candidate_name,
                            Some(desired_name.to_string()),
                        ));
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => {
                        return Err(ApiError::internal(format!(
                            "failed to publish auto-renamed file '{}': {error}",
                            candidate_path.display()
                        )));
                    }
                }
            }
            Err(ApiError::conflict_with_code(
                "file_exists",
                format!("could not allocate unique auto-rename target for '{desired_name}'"),
            ))
        }
    }
}

/// Stream a single `axum::extract::multipart::Field` directly to a `.part` file inside
/// `target_dir` with `O(1)` memory, enforcing `max_upload_bytes` and computing SHA-256.
pub(crate) async fn stream_field_to_part(
    target_dir: &Path,
    mut field: axum::extract::multipart::Field<'_>,
    max_upload_bytes: u64,
    total_received: &mut u64,
) -> Result<(PartFileGuard, u64, String), ApiError> {
    let part_name = format!(".fullmag-upload-{}.part", uuid::Uuid::new_v4());
    let part_path = target_dir.join(&part_name);
    let guard = PartFileGuard::new(part_path.clone());

    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part_path)
        .await
        .map_err(|error| {
            ApiError::with_status_and_code(
                if error.kind() == io::ErrorKind::PermissionDenied {
                    StatusCode::FORBIDDEN
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                },
                "upload_staging_failed",
                format!("failed to create upload staging file: {error}"),
            )
        })?;

    let mut hasher = Sha256::new();
    let mut file_bytes: u64 = 0;

    while let Some(chunk) = field.chunk().await.map_err(|error| {
        ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_multipart_payload",
            format!("failed reading multipart upload chunk: {error}"),
        )
    })? {
        let len = chunk.len() as u64;
        file_bytes = file_bytes.saturating_add(len);
        *total_received = total_received.saturating_add(len);
        if *total_received > max_upload_bytes || file_bytes > max_upload_bytes {
            return Err(ApiError::with_status_and_code(
                StatusCode::PAYLOAD_TOO_LARGE,
                "upload_too_large",
                format!(
                    "uploaded payload exceeds configured max_upload_bytes ({max_upload_bytes} bytes)"
                ),
            ));
        }
        hasher.update(&chunk);
        file.write_all(&chunk).await.map_err(|error| {
            ApiError::internal(format!("failed writing upload chunk to disk: {error}"))
        })?;
    }

    file.sync_all().await.map_err(|error| {
        ApiError::internal(format!("failed syncing uploaded staging file: {error}"))
    })?;
    drop(file);

    let sha256 = format!("{:x}", hasher.finalize());
    Ok((guard, file_bytes, sha256))
}

/// Recursively remove a directory tree without ever following symbolic links or reparse points.
pub(crate) fn remove_dir_tree_nofollow(dir: &Path) -> Result<(), ApiError> {
    let entries = fs::read_dir(dir).map_err(|error| {
        ApiError::internal(format!("failed reading directory '{}': {error}", dir.display()))
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            ApiError::internal(format!("failed iterating directory '{}': {error}", dir.display()))
        })?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|error| {
            ApiError::internal(format!("failed inspecting '{}': {error}", path.display()))
        })?;
        if is_symlink_or_reparse(&meta) || !meta.is_dir() {
            fs::remove_file(&path).map_err(|error| {
                ApiError::internal(format!("failed removing '{}': {error}", path.display()))
            })?;
        } else {
            remove_dir_tree_nofollow(&path)?;
        }
    }
    fs::remove_dir(dir).map_err(|error| {
        ApiError::internal(format!("failed removing directory '{}': {error}", dir.display()))
    })
}
