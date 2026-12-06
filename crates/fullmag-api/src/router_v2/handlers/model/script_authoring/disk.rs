//! Safe atomic script saving (UTF-8 without BOM, CRLF/LF preservation,
//! timestamped `script-backups/` snapshots) and lightweight 1.5s stat-poll
//! external-editor `disk_changed` watcher (ADR 0091 / Review Focus #3 & #4).

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;

use crate::error::ApiError;
use crate::schemas::realtime::{RealtimeResourceChange, RealtimeResourceName};
use crate::types::AppState;

/// Polling cadence for the lightweight active-script `stat` watcher.
pub(crate) const ACTIVE_SCRIPT_STAT_POLL_INTERVAL: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineEndingStyle {
    Lf,
    Crlf,
}

impl LineEndingStyle {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "lf",
            Self::Crlf => "crlf",
        }
    }
}

/// Detect dominant line ending in raw file bytes (`\r\n` -> `Crlf`, otherwise `Lf`).
pub(crate) fn detect_line_ending_bytes(bytes: &[u8]) -> LineEndingStyle {
    if bytes.windows(2).any(|pair| pair == b"\r\n") {
        LineEndingStyle::Crlf
    } else {
        LineEndingStyle::Lf
    }
}

/// Encode `source` as UTF-8 **without** BOM, normalizing line endings to `target_style`
/// so CRLF files stay CRLF and LF files stay LF (Review Focus #3).
pub(crate) fn encode_utf8_no_bom_preserving_line_ending(
    source: &str,
    target_style: LineEndingStyle,
) -> Vec<u8> {
    let without_bom = source.strip_prefix('\u{feff}').unwrap_or(source);
    let normalized = match target_style {
        LineEndingStyle::Lf => without_bom.replace("\r\n", "\n"),
        LineEndingStyle::Crlf => {
            let lf_only = without_bom.replace("\r\n", "\n");
            lf_only.replace('\n', "\r\n")
        }
    };
    normalized.into_bytes()
}

/// Write a timestamped backup copy of `existing_bytes` under
/// `<workspace_root>/script-backups/<stem>.<unix_ms>.<sha8>.py.bak` before overwriting,
/// anchored via dirfd/`O_NOFOLLOW` on Unix so directory swaps cannot escape `workspace_root`.
pub(crate) fn create_timestamped_script_backup(
    workspace_root: &Path,
    target_path: &Path,
    existing_bytes: &[u8],
) -> Result<PathBuf, ApiError> {
    let backups_dir = workspace_root.join("script-backups");
    let stem = target_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("script");
    let sanitized_stem: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let sha = crate::script::sha256_hex(existing_bytes);
    let backup_name = format!("{sanitized_stem}.{now_ms}.{}.py.bak", &sha[..8]);
    let backup_path = backups_dir.join(&backup_name);
    let anchored = open_anchored_directory(workspace_root, &[OsStr::new("script-backups")], true)?;
    write_file_atomically_in_dir(&anchored, OsStr::new(&backup_name), existing_bytes)?;
    Ok(backup_path)
}

/// Verified directory anchor closing directory-swap TOCTOU races between containment
/// checks, existing-file read, temp-file creation, and atomic rename.
pub(crate) struct AnchoredDir {
    #[cfg(unix)]
    dir_fd: File,
    path: PathBuf,
}

#[cfg(unix)]
fn c_path_component(part: &OsStr) -> Result<std::ffi::CString, ApiError> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = part.as_bytes();
    if bytes.is_empty() || bytes.contains(&b'/') || bytes == b"." || bytes == b".." {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "script_path_read_only_in_container",
            "invalid path component for anchored script operation",
        ));
    }
    std::ffi::CString::new(bytes).map_err(|_| {
        ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "script_path_read_only_in_container",
            "script path component contains NUL byte",
        )
    })
}

#[cfg(unix)]
fn map_anchored_open_err(error: io::Error, context: &str) -> ApiError {
    if error.raw_os_error() == Some(libc::ELOOP)
        || error.raw_os_error() == Some(libc::ENOTDIR)
        || error.kind() == io::ErrorKind::PermissionDenied
    {
        ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "script_path_read_only_in_container",
            format!("{context}: symlink or non-directory component rejected ({error})"),
        )
    } else {
        ApiError::internal(format!("{context}: {error}"))
    }
}

/// Open `root` and traverse `rel_dirs` component-by-component using `openat(..., O_NOFOLLOW | O_DIRECTORY)`
/// (creating missing subdirectories via `mkdirat` when `create_missing == true`).
pub(crate) fn open_anchored_directory(
    root: &Path,
    rel_dirs: &[&OsStr],
    create_missing: bool,
) -> Result<AnchoredDir, ApiError> {
    if create_missing {
        fs::create_dir_all(root).map_err(|error| {
            ApiError::internal(format!(
                "failed to prepare script anchor root '{}': {error}",
                root.display()
            ))
        })?;
    }
    let canonical_root = fs::canonicalize(root).map_err(|error| {
        ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "script_path_read_only_in_container",
            format!("script anchor root '{}' unavailable: {error}", root.display()),
        )
    })?;

    #[cfg(unix)]
    {
        use std::fs::OpenOptions;
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::fs::OpenOptionsExt;

        let mut dir_fd = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&canonical_root)
            .map_err(|error| map_anchored_open_err(error, "failed to open anchor root directory"))?;
        let mut cur_path = canonical_root;

        for component in rel_dirs {
            let cname = c_path_component(component)?;
            let mut next_fd = unsafe {
                libc::openat(
                    dir_fd.as_raw_fd(),
                    cname.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if next_fd < 0 {
                let err = io::Error::last_os_error();
                if create_missing && err.kind() == io::ErrorKind::NotFound {
                    let mk = unsafe { libc::mkdirat(dir_fd.as_raw_fd(), cname.as_ptr(), 0o755) };
                    if mk < 0 {
                        let mk_err = io::Error::last_os_error();
                        if mk_err.kind() != io::ErrorKind::AlreadyExists {
                            return Err(map_anchored_open_err(
                                mk_err,
                                "failed to create anchored script directory",
                            ));
                        }
                    }
                    next_fd = unsafe {
                        libc::openat(
                            dir_fd.as_raw_fd(),
                            cname.as_ptr(),
                            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                        )
                    };
                    if next_fd < 0 {
                        return Err(map_anchored_open_err(
                            io::Error::last_os_error(),
                            "failed to re-open created anchored script directory",
                        ));
                    }
                } else {
                    return Err(map_anchored_open_err(
                        err,
                        "failed to traverse anchored script directory",
                    ));
                }
            }
            dir_fd = unsafe { File::from_raw_fd(next_fd) };
            cur_path.push(component);
        }
        Ok(AnchoredDir {
            dir_fd,
            path: cur_path,
        })
    }

    #[cfg(not(unix))]
    {
        let mut cur_path = canonical_root;
        for component in rel_dirs {
            if *component == OsStr::new(".") || *component == OsStr::new("..") {
                return Err(ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "script_path_read_only_in_container",
                    "invalid relative directory component",
                ));
            }
            cur_path.push(component);
            if create_missing {
                fs::create_dir_all(&cur_path).map_err(|error| {
                    ApiError::internal(format!(
                        "failed to prepare script target directory '{}': {error}",
                        cur_path.display()
                    ))
                })?;
            }
            let meta = fs::symlink_metadata(&cur_path).map_err(|error| {
                ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "script_path_read_only_in_container",
                    format!("failed to inspect script directory '{}': {error}", cur_path.display()),
                )
            })?;
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "script_path_read_only_in_container",
                    format!("script directory '{}' is a symlink or non-directory", cur_path.display()),
                ));
            }
        }
        Ok(AnchoredDir { path: cur_path })
    }
}

/// Open an anchored parent directory for `target_path` contained inside `anchor_root`,
/// returning `(AnchoredDir, file_name)`.
pub(crate) fn open_anchored_target_parent(
    anchor_root: &Path,
    target_path: &Path,
    create_missing: bool,
) -> Result<(AnchoredDir, std::ffi::OsString), ApiError> {
    let file_name = target_path
        .file_name()
        .filter(|n| !n.is_empty())
        .ok_or_else(|| ApiError::bad_request("script target has no file name"))?
        .to_os_string();
    let parent = target_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| ApiError::bad_request("script target has no parent directory"))?;
    let canonical_anchor = crate::script::comparable_path(anchor_root);
    let comparable_parent = crate::script::comparable_path(parent);
    let rel_parent = comparable_parent
        .strip_prefix(&canonical_anchor)
        .map_err(|_| {
            ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "script_path_read_only_in_container",
                format!(
                    "script target '{}' escapes anchor root '{}'",
                    target_path.display(),
                    anchor_root.display()
                ),
            )
        })?;
    let mut rel_parts: Vec<&OsStr> = Vec::new();
    for component in rel_parent.components() {
        match component {
            Component::Normal(part) => rel_parts.push(part),
            Component::CurDir => {}
            _ => {
                return Err(ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "script_path_read_only_in_container",
                    "script target relative path contains disallowed component",
                ));
            }
        }
    }
    let dir = open_anchored_directory(&canonical_anchor, &rel_parts, create_missing)?;
    Ok((dir, file_name))
}

/// Read an existing regular file strictly relative to `dir` via `openat(..., O_NOFOLLOW)`.
/// Returns `Ok(None)` if absent; rejects symlinks with `403 script_path_read_only_in_container`.
pub(crate) fn read_existing_file_in_dir(
    dir: &AnchoredDir,
    file_name: &OsStr,
) -> Result<Option<Vec<u8>>, ApiError> {
    #[cfg(unix)]
    {
        use std::os::fd::{AsRawFd, FromRawFd};

        let cname = c_path_component(file_name)?;
        let fd = unsafe {
            libc::openat(
                dir.dir_fd.as_raw_fd(),
                cname.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::NotFound {
                return Ok(None);
            }
            return Err(map_anchored_open_err(
                err,
                "failed to open existing script file",
            ));
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        let meta = file.metadata().map_err(|error| {
            ApiError::internal(format!("failed to stat anchored script file: {error}"))
        })?;
        if !meta.is_file() {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "script_path_read_only_in_container",
                "script save target is not a regular file",
            ));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|error| {
            ApiError::internal(format!("failed to read anchored script file: {error}"))
        })?;
        Ok(Some(bytes))
    }

    #[cfg(not(unix))]
    {
        let full = dir.path.join(file_name);
        match fs::symlink_metadata(&full) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(ApiError::internal(format!(
                "failed to inspect existing script '{}': {err}",
                full.display()
            ))),
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::FORBIDDEN,
                        "script_path_read_only_in_container",
                        format!("script target '{}' is a symlink or non-regular file", full.display()),
                    ));
                }
                let bytes = fs::read(&full).map_err(|error| {
                    ApiError::internal(format!(
                        "failed to read existing script '{}': {error}",
                        full.display()
                    ))
                })?;
                Ok(Some(bytes))
            }
        }
    }
}

#[cfg(unix)]
struct AnchoredTempCleanup {
    dir_raw_fd: std::os::fd::RawFd,
    tmp_cname: Option<std::ffi::CString>,
}

#[cfg(unix)]
impl Drop for AnchoredTempCleanup {
    fn drop(&mut self) {
        if let Some(cname) = self.tmp_cname.take() {
            unsafe {
                libc::unlinkat(self.dir_raw_fd, cname.as_ptr(), 0);
            }
        }
    }
}

/// Write `bytes` atomically inside an already-verified [`AnchoredDir`] using
/// `openat(O_CREAT|O_EXCL|O_NOFOLLOW)` + `sync_all()` + `renameat()` + `fsync(dirfd)` on Unix.
pub(crate) fn write_file_atomically_in_dir(
    dir: &AnchoredDir,
    file_name: &OsStr,
    bytes: &[u8],
) -> Result<(), ApiError> {
    let file_name_str = file_name.to_str().unwrap_or("script.py");
    let tmp_name = format!(
        ".{file_name_str}.fullmag-save-{}-{}.tmp",
        std::process::id(),
        crate::uuid_v4_hex()
    );

    #[cfg(unix)]
    {
        use std::os::fd::{AsRawFd, FromRawFd};

        let target_cname = c_path_component(file_name)?;
        let tmp_cname = c_path_component(OsStr::new(&tmp_name))?;
        let dir_raw_fd = dir.dir_fd.as_raw_fd();

        // Reject symlink at target entry before replacing.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let stat_rc = unsafe {
            libc::fstatat(
                dir_raw_fd,
                target_cname.as_ptr(),
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if stat_rc == 0 {
            let mode_type = st.st_mode & libc::S_IFMT;
            if mode_type == libc::S_IFLNK || mode_type != libc::S_IFREG {
                return Err(ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "script_path_read_only_in_container",
                    "script save target is a symlink or non-regular file",
                ));
            }
        } else {
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::NotFound {
                return Err(map_anchored_open_err(err, "failed to stat script target"));
            }
        }

        let tmp_fd = unsafe {
            libc::openat(
                dir_raw_fd,
                tmp_cname.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o644 as libc::c_uint,
            )
        };
        if tmp_fd < 0 {
            return Err(map_anchored_open_err(
                io::Error::last_os_error(),
                "failed to create atomic script temp file",
            ));
        }
        let mut cleanup = AnchoredTempCleanup {
            dir_raw_fd,
            tmp_cname: Some(tmp_cname.clone()),
        };
        {
            let mut file = unsafe { File::from_raw_fd(tmp_fd) };
            file.write_all(bytes).map_err(|error| {
                ApiError::internal(format!("failed to write script temp file: {error}"))
            })?;
            file.sync_all().map_err(|error| {
                ApiError::internal(format!("failed to flush script temp file: {error}"))
            })?;
        }
        let ren_rc = unsafe {
            libc::renameat(
                dir_raw_fd,
                tmp_cname.as_ptr(),
                dir_raw_fd,
                target_cname.as_ptr(),
            )
        };
        if ren_rc < 0 {
            return Err(map_anchored_open_err(
                io::Error::last_os_error(),
                "failed to atomically replace script target",
            ));
        }
        cleanup.tmp_cname = None;
        let _ = unsafe { libc::fsync(dir_raw_fd) };
        let _ = &dir.path;
        Ok(())
    }

    #[cfg(not(unix))]
    {
        let target_path = dir.path.join(file_name);
        if let Ok(meta) = fs::symlink_metadata(&target_path) {
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err(ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "script_path_read_only_in_container",
                    "script save target is a symlink or non-regular file",
                ));
            }
        }
        let tmp_path = dir.path.join(&tmp_name);
        struct TempFileCleanup(Option<PathBuf>);
        impl Drop for TempFileCleanup {
            fn drop(&mut self) {
                if let Some(path) = self.0.take() {
                    let _ = fs::remove_file(path);
                }
            }
        }
        let mut cleanup = TempFileCleanup(Some(tmp_path.clone()));
        {
            let mut file = File::create(&tmp_path).map_err(|error| {
                ApiError::internal(format!(
                    "failed to create atomic temp file '{}': {error}",
                    tmp_path.display()
                ))
            })?;
            file.write_all(bytes).map_err(|error| {
                ApiError::internal(format!(
                    "failed to write script temp file '{}': {error}",
                    tmp_path.display()
                ))
            })?;
            file.sync_all().map_err(|error| {
                ApiError::internal(format!(
                    "failed to flush script temp file '{}': {error}",
                    tmp_path.display()
                ))
            })?;
        }
        fs::rename(&tmp_path, &target_path).map_err(|error| {
            ApiError::internal(format!(
                "failed to atomically replace '{}': {error}",
                target_path.display()
            ))
        })?;
        cleanup.0 = None;
        Ok(())
    }
}

/// Tracks hashes written by our own `/model/script/save` calls keyed by
/// `(session_id, canonical_path)` so pre-`/apply` saves never self-trigger a
/// false `disk_changed` WS event on the next stat-poll tick.
fn self_saved_hashes() -> &'static Mutex<HashMap<(String, PathBuf), String>> {
    static MAP: OnceLock<Mutex<HashMap<(String, PathBuf), String>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn record_self_saved_script_sha256(session_id: &str, script_path: &Path, sha256: &str) {
    if session_id.is_empty() || script_path.as_os_str().is_empty() {
        return;
    }
    let key = (
        session_id.to_string(),
        crate::script::comparable_path(script_path),
    );
    if let Ok(mut guard) = self_saved_hashes().lock() {
        if guard.len() >= 128 && !guard.contains_key(&key) {
            guard.clear();
        }
        guard.insert(key, sha256.to_string());
    }
}

fn consume_matching_self_saved_sha256(session_id: &str, script_path: &Path, new_sha: &str) -> bool {
    let key = (
        session_id.to_string(),
        crate::script::comparable_path(script_path),
    );
    let Ok(mut guard) = self_saved_hashes().lock() else {
        return false;
    };
    if guard.get(&key).map(String::as_str) == Some(new_sha) {
        guard.remove(&key);
        true
    } else {
        false
    }
}

/// Per-watcher cached `stat` fingerprint for the single active session script.
#[derive(Debug, Default, Clone)]
pub(crate) struct ActiveScriptDiskTracker {
    pub session_id: String,
    pub path: PathBuf,
    pub last_len: Option<u64>,
    pub last_modified: Option<SystemTime>,
    pub last_sha256: Option<String>,
    /// True once the watcher has observed & reported external drift so reverting
    /// the external file back to `applied_disk_sha` emits a drift-cleared invalidation.
    pub reported_external_drift: bool,
}

/// Run a single lightweight stat-first check of the active session's bound `script_path`.
/// Only reads & hashes the file when `(len, modified)` changes; emits a thin WS
/// `RealtimeResourceName::Script` (`resource_id = Some("disk_changed")`) invalidation
/// when external edits alter the file's SHA-256 on disk. Returns `true` if a
/// `disk_changed` invalidation was emitted.
pub(crate) async fn poll_active_script_disk_change_once(
    state: &AppState,
    tracker: &mut ActiveScriptDiskTracker,
) -> bool {
    let observed = {
        let guard = state.current_live_state.read().await;
        let Some(snapshot) = guard.as_ref() else {
            *tracker = ActiveScriptDiskTracker::default();
            return false;
        };
        let path_str = snapshot.session.script_path.trim();
        if path_str.is_empty() {
            *tracker = ActiveScriptDiskTracker::default();
            return false;
        }
        (
            snapshot.session.session_id.clone(),
            snapshot.run.as_ref().map(|r| r.run_id.clone()),
            PathBuf::from(path_str),
            snapshot
                .applied_script
                .as_ref()
                .and_then(|applied| applied.disk_sha256_at_apply.clone()),
        )
    };
    let (session_id, run_id, script_path, applied_disk_sha) = observed;

    // Reset baseline when session or bound file changes.
    let reset_needed = tracker.session_id != session_id || tracker.path != script_path;
    let stat_path = script_path.clone();
    let stat_result = tokio::task::spawn_blocking(move || {
        let meta = fs::metadata(&stat_path).ok()?;
        if !meta.is_file() {
            return None;
        }
        Some((meta.len(), meta.modified().ok()))
    })
    .await
    .ok()
    .flatten();

    let Some((len, modified)) = stat_result else {
        // File vanished after previously existing -> notify once.
        let previously_tracked = !reset_needed && tracker.last_sha256.is_some();
        tracker.session_id = session_id.clone();
        tracker.path = script_path;
        tracker.last_len = None;
        tracker.last_modified = None;
        tracker.last_sha256 = None;
        if previously_tracked {
            tracker.reported_external_drift = true;
            return emit_disk_changed_invalidation(state, session_id, run_id).await;
        }
        return false;
    };

    if !reset_needed && tracker.last_len == Some(len) && tracker.last_modified == modified {
        return false;
    }

    let hash_path = script_path.clone();
    let new_sha = tokio::task::spawn_blocking(move || {
        crate::script::stream_sha256_regular_file(&hash_path).ok()
    })
    .await
    .ok()
    .flatten();

    let Some(new_sha) = new_sha else {
        return false;
    };

    let prev_sha = if reset_needed {
        tracker.reported_external_drift = false;
        None
    } else {
        tracker.last_sha256.clone()
    };

    tracker.session_id = session_id.clone();
    tracker.path = script_path;
    tracker.last_len = Some(len);
    tracker.last_modified = modified;
    tracker.last_sha256 = Some(new_sha.clone());

    if reset_needed {
        // First observation establishes baseline; only trigger immediately if
        // `applied_script.disk_sha256_at_apply` already disagrees with disk.
        if let Some(expected) = applied_disk_sha {
            if expected != new_sha {
                tracker.reported_external_drift = true;
                return emit_disk_changed_invalidation(state, session_id, run_id).await;
            }
        }
        return false;
    }

    if prev_sha.as_deref() == Some(new_sha.as_str()) {
        return false;
    }
    if consume_matching_self_saved_sha256(&session_id, &tracker.path, &new_sha) {
        // Change was written by our own `/save`; already emitted Script invalidation.
        tracker.reported_external_drift = false;
        return false;
    }
    if applied_disk_sha.as_deref() == Some(new_sha.as_str()) {
        // If disk was previously in external drift and reverted back to `applied_disk_sha`,
        // emit thin WS `Script` invalidation so the UI conflict banner clears automatically!
        if tracker.reported_external_drift {
            tracker.reported_external_drift = false;
            return emit_disk_changed_invalidation(state, session_id, run_id).await;
        }
        return false;
    }

    tracker.reported_external_drift = true;
    emit_disk_changed_invalidation(state, session_id, run_id).await
}

async fn emit_disk_changed_invalidation(
    state: &AppState,
    session_id: String,
    run_id: Option<String>,
) -> bool {
    let next_revision = {
        let mut guard = state.current_live_state.write().await;
        let Some(snapshot) = guard.as_mut() else {
            return false;
        };
        if snapshot.session.session_id != session_id {
            return false;
        }
        snapshot.script_revision = snapshot.script_revision.saturating_add(1).max(1);
        snapshot.state_version = snapshot.state_version.wrapping_add(1);
        snapshot.script_revision
    };
    crate::publish_current_live_realtime_resource_changes(
        state,
        session_id,
        run_id,
        vec![RealtimeResourceChange {
            resource: RealtimeResourceName::Script,
            revision: next_revision,
            resource_id: Some("disk_changed".to_string()),
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/model/script".to_string()),
        }],
        false,
        0,
    )
    .await
    .is_ok()
}

/// Spawn the background 1.5s stat-poll watcher across active sessions' bound scripts.
pub(crate) fn spawn_active_script_disk_watcher(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(ACTIVE_SCRIPT_STAT_POLL_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut trackers: HashMap<u64, ActiveScriptDiskTracker> = HashMap::new();
        loop {
            interval.tick().await;
            let live_entries = state.all_live_sessions();
            if live_entries.is_empty() {
                let bound_ctx_id = state.bound_session.context_id;
                trackers.retain(|ctx_id, _| *ctx_id == bound_ctx_id);
                let tracker = trackers.entry(bound_ctx_id).or_default();
                let _ = poll_active_script_disk_change_once(state.as_ref(), tracker).await;
            } else {
                let active_ctx_ids: std::collections::HashSet<u64> =
                    live_entries.iter().map(|(_, ctx)| ctx.context_id).collect();
                trackers.retain(|ctx_id, _| active_ctx_ids.contains(ctx_id));
                for (_, ctx) in live_entries {
                    let ctx_id = ctx.context_id;
                    let session_state = state.with_live_session(ctx);
                    let tracker = trackers.entry(ctx_id).or_default();
                    let _ =
                        poll_active_script_disk_change_once(session_state.as_ref(), tracker).await;
                }
            }
        }
    });
}
