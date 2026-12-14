//! Low-level symlink-safe path validation, Unix `openat(O_NOFOLLOW)` directory anchors,
//! and Linux `statfs` local-POSIX filesystem checks for [`crate::data_root::DataRootPolicy`].

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};

use axum::http::StatusCode;

use crate::error::ApiError;

const RESERVED_WINDOWS_STEMS: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// An open directory anchor opened with `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC` on Unix,
/// preventing TOCTOU symlink swaps during writes, `mkdir`, and atomic renames.
pub struct AnchoredServerDir {
    #[cfg(unix)]
    pub dir_fd: File,
    pub path: PathBuf,
}

/// Open `root` and traverse `rel_dirs` component-by-component with `O_DIRECTORY | O_NOFOLLOW`
/// on Unix (optionally creating missing subdirectories with `mkdirat`), closing TOCTOU races.
pub fn open_anchored_dir_nofollow(
    root: &Path,
    rel_dirs: &[&OsStr],
    create_missing: bool,
) -> Result<AnchoredServerDir, ApiError> {
    let canonical_root = fs::canonicalize(root).map_err(|error| {
        ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "path_unreadable",
            format!("anchor directory '{}' unavailable: {error}", root.display()),
        )
    })?;

    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::fs::OpenOptions;
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::OpenOptionsExt;

        let mut dir_fd = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&canonical_root)
            .map_err(|error| map_nofollow_err(error, &canonical_root))?;
        let mut cur_path = canonical_root;

        for component in rel_dirs {
            validate_single_segment_name(component)?;
            let cname = CString::new(component.as_bytes()).map_err(|_| {
                ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "invalid_path",
                    "path component contains NUL byte",
                )
            })?;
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
                            return Err(map_nofollow_err(mk_err, &cur_path.join(component)));
                        }
                    }
                    next_fd = unsafe {
                        libc::openat(
                            dir_fd.as_raw_fd(),
                            cname.as_ptr(),
                            libc::O_RDONLY
                                | libc::O_DIRECTORY
                                | libc::O_NOFOLLOW
                                | libc::O_CLOEXEC,
                        )
                    };
                    if next_fd < 0 {
                        return Err(map_nofollow_err(
                            io::Error::last_os_error(),
                            &cur_path.join(component),
                        ));
                    }
                } else {
                    return Err(map_nofollow_err(err, &cur_path.join(component)));
                }
            }
            dir_fd = unsafe { File::from_raw_fd(next_fd) };
            cur_path.push(component);
        }

        Ok(AnchoredServerDir {
            dir_fd,
            path: cur_path,
        })
    }

    #[cfg(not(unix))]
    {
        let mut cur_path = canonical_root;
        for component in rel_dirs {
            validate_single_segment_name(component)?;
            cur_path.push(component);
            if create_missing && !cur_path.exists() {
                fs::create_dir(&cur_path).map_err(|error| {
                    ApiError::internal(format!(
                        "failed to create directory '{}': {error}",
                        cur_path.display()
                    ))
                })?;
            }
            let meta = fs::symlink_metadata(&cur_path).map_err(|error| {
                ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "path_unreadable",
                    format!("cannot inspect '{}': {error}", cur_path.display()),
                )
            })?;
            if is_symlink_or_reparse(&meta) || !meta.is_dir() {
                return Err(ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "path_outside_data_root",
                    format!(
                        "symlink or non-directory rejected at '{}'",
                        cur_path.display()
                    ),
                ));
            }
        }
        Ok(AnchoredServerDir { path: cur_path })
    }
}

#[cfg(unix)]
fn map_nofollow_err(error: io::Error, path: &Path) -> ApiError {
    if error.raw_os_error() == Some(libc::ELOOP) {
        ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "path_outside_data_root",
            format!("symbolic link rejected at '{}'", path.display()),
        )
    } else if error.kind() == io::ErrorKind::NotFound {
        ApiError::not_found_with_code(
            "file_not_found",
            format!("directory '{}' does not exist", path.display()),
        )
    } else if error.kind() == io::ErrorKind::PermissionDenied
        || error.raw_os_error() == Some(libc::EROFS)
    {
        ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "path_read_only",
            format!(
                "directory '{}' is not writable or readable ({error})",
                path.display()
            ),
        )
    } else {
        ApiError::internal(format!("filesystem error at '{}': {error}", path.display()))
    }
}

/// Validate a single file or directory name (no separators, no `.`/`..`, no control chars,
/// no Windows reserved device names, no trailing spaces/dots).
pub fn validate_single_segment_name(segment: &OsStr) -> Result<(), ApiError> {
    let Some(text) = segment.to_str() else {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_path",
            "path segment must be valid UTF-8",
        ));
    };
    if text.is_empty()
        || text == "."
        || text == ".."
        || text.contains('/')
        || text.contains('\\')
        || text.contains('\0')
        || text.chars().any(char::is_control)
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_path",
            format!("invalid path segment '{text}'"),
        ));
    }
    if text.ends_with(' ') || text.ends_with('.') {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_path",
            format!("path segment '{text}' must not end with a space or dot"),
        ));
    }
    let stem = text.split('.').next().unwrap_or(text).to_ascii_uppercase();
    if RESERVED_WINDOWS_STEMS.contains(&stem.as_str()) {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_path",
            format!("path segment '{text}' uses a reserved device name"),
        ));
    }
    Ok(())
}

pub fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// Check whether `path` (or its nearest existing ancestor) resides on a local POSIX filesystem
/// supported by `SessionStore` and SQLite WAL, delegating directly to
/// `fullmag_session::writer::classify_local_filesystem`.
pub fn is_supported_local_posix_fs(path: &Path) -> bool {
    fullmag_session::writer::classify_local_filesystem(path).is_ok()
}

pub(crate) fn pick_node_local_state_dir() -> PathBuf {
    if let Some(slurm_tmp) = std::env::var_os("SLURM_TMPDIR").filter(|v| !v.is_empty()) {
        let candidate = PathBuf::from(slurm_tmp).join("fullmag-state");
        if is_supported_local_posix_fs(&candidate) {
            return candidate;
        }
    }
    #[cfg(unix)]
    {
        let uid = unsafe { libc::getuid() };
        PathBuf::from(format!("/tmp/fullmag-state-{uid}"))
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join("fullmag-state")
    }
}

pub(crate) fn is_unsuitable_system_cwd(path: &Path) -> bool {
    #[cfg(unix)]
    {
        if path == Path::new("/") {
            return true;
        }
        for prefix in [
            "/opt/fullmag",
            "/usr",
            "/etc",
            "/var",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/proc",
            "/sys",
            "/dev",
            "/boot",
        ] {
            if path == Path::new(prefix) || path.starts_with(prefix) {
                return true;
            }
        }
        false
    }
    #[cfg(not(unix))]
    {
        path.parent().is_none()
    }
}

pub(crate) fn validate_and_prepare_root_dir(
    candidate: &Path,
    env_name: &str,
    create_if_missing: bool,
) -> Result<PathBuf, String> {
    if !candidate.is_absolute() {
        return Err(format!(
            "{env_name}='{}' must be an absolute path",
            candidate.display()
        ));
    }
    if candidate
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(format!(
            "{env_name}='{}' must not contain '..'",
            candidate.display()
        ));
    }
    if !candidate.exists() {
        if create_if_missing {
            fs::create_dir_all(candidate).map_err(|error| {
                format!(
                    "failed to create {env_name} directory '{}': {error}",
                    candidate.display()
                )
            })?;
        } else {
            return Err(format!(
                "{env_name} directory '{}' does not exist",
                candidate.display()
            ));
        }
    }
    let canonical = fs::canonicalize(candidate).map_err(|error| {
        format!(
            "failed to resolve {env_name} '{}': {error}",
            candidate.display()
        )
    })?;
    if !canonical.is_dir() {
        return Err(format!(
            "{env_name}='{}' must be a directory",
            canonical.display()
        ));
    }
    Ok(canonical)
}

pub(crate) fn parse_raw_server_path(raw: &str) -> Result<PathBuf, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_path",
            "path must not be empty",
        ));
    }
    if trimmed.contains('\0') || trimmed.chars().any(char::is_control) {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_path",
            "path contains control characters",
        ));
    }
    let path = PathBuf::from(trimmed);
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "path_traversal_rejected",
            "path must not contain '..' traversal segments",
        ));
    }
    if !path.is_absolute() {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_path",
            format!("path must be absolute: '{trimmed}'"),
        ));
    }
    Ok(path)
}

pub(crate) fn lexical_resolve_against_existing_ancestor(
    candidate: &Path,
) -> Result<PathBuf, ApiError> {
    let mut ancestor = candidate;
    let mut tail: Vec<OsString> = Vec::new();
    while !ancestor.exists() {
        let Some(name) = ancestor.file_name() else {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_path",
                format!("path '{}' has no existing ancestor", candidate.display()),
            ));
        };
        validate_single_segment_name(name)?;
        tail.push(name.to_os_string());
        let Some(parent) = ancestor.parent() else {
            break;
        };
        ancestor = parent;
    }
    tail.reverse();
    let mut resolved = fs::canonicalize(ancestor).map_err(|error| {
        ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_path",
            format!("cannot resolve ancestor '{}': {error}", ancestor.display()),
        )
    })?;
    for seg in tail {
        resolved.push(seg);
    }
    Ok(resolved)
}

pub(crate) fn nearest_existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut cursor = Some(path);
    while let Some(p) = cursor {
        if p.exists() {
            return Some(p.to_path_buf());
        }
        cursor = p.parent();
    }
    None
}

pub(crate) fn nearest_existing_canonical_ancestor(path: &Path) -> Option<PathBuf> {
    nearest_existing_ancestor(path).and_then(|p| fs::canonicalize(p).ok())
}

pub(crate) fn is_dir_writable(dir: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let Ok(cpath) = CString::new(dir.as_os_str().as_bytes()) else {
            return false;
        };
        unsafe { libc::access(cpath.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
    }
    #[cfg(not(unix))]
    {
        fs::metadata(dir)
            .map(|m| m.is_dir() && !m.permissions().readonly())
            .unwrap_or(false)
    }
}
