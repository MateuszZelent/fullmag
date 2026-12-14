//! Dedicated per-session working directory layout (`<session_dir>`), safe purge,
//! and startup cleanup of stale upload/staging artifacts.
//!
//! Every live session (scratch, script-started, CLI-attached, or imported `.fms`) owns
//! an isolated `<session_files_root>/<session_folder_key>/` directory that is ALWAYS
//! distinct from any user source script directory, guaranteeing `?purge_files=true`
//! can never delete user scripts or project trees.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use axum::http::StatusCode;

use crate::data_root::DataRootPolicy;
use crate::error::ApiError;
use crate::router_v2::handlers::fs::remove_dir_tree_nofollow;
use crate::types::SessionStateResponse;

pub const INTERNAL_SESSION_META_DIR: &str = ".fullmag";
pub const STALE_TEMP_UPLOAD_TTL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Debug)]
pub struct SessionDirectoryLayout {
    pub session_dir: PathBuf,
    pub internal_dir: PathBuf,
    pub artifact_dir: PathBuf,
    pub exports_dir: PathBuf,
    pub default_scene_script: PathBuf,
}

/// Allocate (or re-open) the isolated `<session_files_root>/<session_folder_key>/`
/// directory layout for `session_id`, creating `.fullmag/artifacts` and `.fullmag/exports`.
pub fn ensure_session_dir_for_policy(
    policy: &DataRootPolicy,
    session_id: &str,
) -> Result<SessionDirectoryLayout, ApiError> {
    let root = policy.session_files_root();
    fs::create_dir_all(root).map_err(|error| {
        ApiError::internal(format!(
            "failed to prepare session_files_root '{}': {error}",
            root.display()
        ))
    })?;
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let key = crate::script::session_folder_key(session_id);
    let session_dir = canonical_root.join(&key);
    let internal_dir = session_dir.join(INTERNAL_SESSION_META_DIR);
    let artifact_dir = internal_dir.join("artifacts");
    let exports_dir = internal_dir.join("exports");

    fs::create_dir_all(&artifact_dir).map_err(|error| {
        ApiError::internal(format!(
            "failed to create session artifact directory '{}': {error}",
            artifact_dir.display()
        ))
    })?;
    fs::create_dir_all(&exports_dir).map_err(|error| {
        ApiError::internal(format!(
            "failed to create session exports directory '{}': {error}",
            exports_dir.display()
        ))
    })?;

    let canonical_session = fs::canonicalize(&session_dir).unwrap_or(session_dir);
    if !canonical_session.starts_with(&canonical_root) {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "path_outside_data_root",
            "allocated session_dir escaped session_files_root",
        ));
    }

    Ok(SessionDirectoryLayout {
        internal_dir: canonical_session.join(INTERNAL_SESSION_META_DIR),
        artifact_dir: canonical_session
            .join(INTERNAL_SESSION_META_DIR)
            .join("artifacts"),
        exports_dir: canonical_session
            .join(INTERNAL_SESSION_META_DIR)
            .join("exports"),
        default_scene_script: canonical_session
            .join(INTERNAL_SESSION_META_DIR)
            .join("scene_document.py"),
        session_dir: canonical_session,
    })
}

/// Ensure any `SessionStateResponse` has a dedicated `session_dir` under `session_files_root`
/// and a non-empty `artifact_dir` (defaulting empty `artifact_dir` to `<session_dir>/.fullmag/artifacts`).
pub fn ensure_snapshot_has_session_dir(
    policy: &DataRootPolicy,
    snapshot: &mut SessionStateResponse,
) -> Result<SessionDirectoryLayout, ApiError> {
    let layout = ensure_session_dir_for_policy(policy, &snapshot.session.session_id)?;
    snapshot.session.session_dir = layout.session_dir.display().to_string();
    if snapshot.session.artifact_dir.trim().is_empty() {
        snapshot.session.artifact_dir = layout.artifact_dir.display().to_string();
    }
    Ok(layout)
}

/// Return `true` if a relative path inside `<session_dir>` targets or descends into the
/// hidden internal `.fullmag` directory.
pub fn is_internal_session_rel_path(rel_path: &str) -> bool {
    rel_path
        .split(['/', '\\'])
        .any(|segment| segment == INTERNAL_SESSION_META_DIR)
}

/// Safely purge ONLY the dedicated `<session_files_root>/<session_folder_key>/` directory
/// for `session_id` when `DELETE /v2/sessions/{id}?purge_files=true` is explicitly requested.
/// Never deletes a user script directory or anything outside `session_files_root`.
pub fn purge_session_dir_safely(
    policy: &DataRootPolicy,
    session_id: &str,
    recorded_session_dir: Option<&str>,
) -> Result<bool, ApiError> {
    let root = policy.session_files_root();
    if !root.exists() {
        return Ok(false);
    }
    let canonical_root = fs::canonicalize(root).map_err(|error| {
        ApiError::internal(format!(
            "cannot resolve session_files_root '{}': {error}",
            root.display()
        ))
    })?;
    let expected_dir = canonical_root.join(crate::script::session_folder_key(session_id));
    if !expected_dir.exists() {
        return Ok(false);
    }
    let canonical_target = fs::canonicalize(&expected_dir).map_err(|error| {
        ApiError::internal(format!(
            "cannot resolve session_dir '{}': {error}",
            expected_dir.display()
        ))
    })?;
    if canonical_target == canonical_root || !canonical_target.starts_with(&canonical_root) {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "protected_root",
            "refusing to purge directory outside session_files_root",
        ));
    }
    if let Some(recorded) = recorded_session_dir.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(canonical_recorded) = fs::canonicalize(recorded) {
            if canonical_recorded != canonical_target {
                tracing::warn!(
                    session_id,
                    recorded = %canonical_recorded.display(),
                    expected = %canonical_target.display(),
                    "recorded session_dir differs from managed session_files_root slot; purging ONLY the managed slot"
                );
            }
        }
    }
    remove_dir_tree_nofollow(&canonical_target)?;
    Ok(true)
}

/// Remove orphaned `.fullmag-upload-*.part` files and expired temporary upload/staged-import
/// artifacts on API startup.
pub fn cleanup_stale_upload_artifacts(policy: &DataRootPolicy) {
    let session_root = policy.session_files_root().to_path_buf();
    let state_tmp = policy.state_tmp_dir();
    tokio::task::spawn_blocking(move || {
        cleanup_part_files_shallow(&session_root, 2);
        let now = SystemTime::now();
        for sub in ["project-uploads", "staged-imports"] {
            cleanup_expired_entries(&state_tmp.join(sub), now, STALE_TEMP_UPLOAD_TTL);
        }
    });
}

fn cleanup_part_files_shallow(dir: &Path, depth: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_file() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.starts_with(".fullmag-upload-") && name.ends_with(".part") {
                    let _ = fs::remove_file(&path);
                }
            }
        } else if meta.is_dir() && depth > 0 {
            cleanup_part_files_shallow(&path, depth - 1);
        }
    }
}

fn cleanup_expired_entries(dir: &Path, now: SystemTime, ttl: Duration) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let expired = meta
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= ttl);
        if !expired {
            continue;
        }
        if meta.file_type().is_symlink() || !meta.is_dir() {
            let _ = fs::remove_file(&path);
        } else {
            let _ = remove_dir_tree_nofollow(&path);
        }
    }
}
