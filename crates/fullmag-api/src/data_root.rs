//! Server data-root jail (`DataRootPolicy`), anchored symlink-safe path resolution,
//! and HPC/PCSS Split Local State vs Shared `data_root` startup helpers.

mod path_ops;

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use axum::http::StatusCode;
use fullmag_workspace::{Actor, ItemKind, Workspace, WorkspaceRoot};
use fullmag_workspace_inspect::scanner::{scan_roots, ScanOptions};

use crate::error::ApiError;
use crate::server_mode::{ServerDeploymentMode, ServerRuntimeConfig};

pub use path_ops::{
    is_supported_local_posix_fs, is_symlink_or_reparse, open_anchored_dir_nofollow,
    validate_single_segment_name, AnchoredServerDir,
};
pub(crate) use path_ops::is_dir_writable;
use path_ops::{
    is_unsuitable_system_cwd, lexical_resolve_against_existing_ancestor,
    nearest_existing_canonical_ancestor, parse_raw_server_path, pick_node_local_state_dir,
    validate_and_prepare_root_dir,
};

pub const DATA_ROOT_ENV: &str = "FULLMAG_DATA_ROOT";
pub const EXTRA_DATA_ROOTS_ENV: &str = "FULLMAG_EXTRA_DATA_ROOTS";
pub const SESSION_FILES_ROOT_ENV: &str = "FULLMAG_SESSION_FILES_ROOT";
pub const STATE_ROOT_ENV: &str = "FULLMAG_STATE_ROOT";
pub const STATE_DIR_ENV: &str = "FULLMAG_STATE_DIR";
pub const WORKSPACE_STATE_DIR_ENV: &str = "FULLMAG_WORKSPACE_STATE_DIR";
pub const PROJECT_STORAGE_ROOT_ENV: &str = "FULLMAG_PROJECT_STORAGE_ROOT";

#[derive(Clone, Debug)]
pub struct DataRootEntry {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
    pub writable: bool,
}

#[derive(Clone, Debug)]
pub struct ResolvedServerPath {
    pub canonical: PathBuf,
    pub root_id: String,
    pub relative_to_root: PathBuf,
}

#[derive(Clone, Debug)]
pub struct ResolvedNewTarget {
    pub parent_canonical: PathBuf,
    pub leaf_relative: PathBuf,
    pub full_target: PathBuf,
    pub root_id: String,
}

#[derive(Clone, Debug)]
pub struct DataRootPolicy {
    server_mode: ServerDeploymentMode,
    locked: bool,
    primary_data_root: PathBuf,
    extra_data_roots: Vec<PathBuf>,
    allowed_roots: Vec<DataRootEntry>,
    session_files_root: PathBuf,
    state_root: PathBuf,
    workspace_state_dir: PathBuf,
    explicit_project_storage_root: Option<PathBuf>,
}

impl DataRootPolicy {
    /// Construct and validate `DataRootPolicy` once at server startup.
    ///
    /// Canonical unset `FULLMAG_DATA_ROOT` behavior in remote modes:
    /// defaults to `$PWD`, falling back to `$HOME` only if `$PWD` is `/` or an
    /// unwritable/system directory (e.g. `/opt/fullmag`, `/usr`, `/etc`, `/var`).
    pub fn from_env(
        config: &ServerRuntimeConfig,
        workspace_root: &Path,
    ) -> Result<Self, String> {
        let (state_root, workspace_state_dir) = Self::resolve_hpc_safe_state_dirs(config)?;
        let primary_data_root = resolve_primary_data_root(config.server_mode, workspace_root)?;

        let mut extra_data_roots = Vec::new();
        if let Some(raw_extras) = std::env::var_os(EXTRA_DATA_ROOTS_ENV) {
            for entry in std::env::split_paths(&raw_extras) {
                if entry.as_os_str().is_empty() {
                    continue;
                }
                let canonical = validate_and_prepare_root_dir(&entry, EXTRA_DATA_ROOTS_ENV, false)?;
                if canonical != primary_data_root
                    && !extra_data_roots.iter().any(|existing| existing == &canonical)
                {
                    extra_data_roots.push(canonical);
                }
            }
        }

        let mut allowed_roots = Vec::new();
        allowed_roots.push(DataRootEntry {
            id: "data_root".to_string(),
            label: "Data Root".to_string(),
            writable: is_dir_writable(&primary_data_root),
            path: primary_data_root.clone(),
        });
        for (idx, extra) in extra_data_roots.iter().enumerate() {
            let label = extra
                .file_name()
                .and_then(OsStr::to_str)
                .filter(|name| !name.is_empty())
                .map(|name| name.to_string())
                .unwrap_or_else(|| format!("Extra Root {}", idx + 1));
            allowed_roots.push(DataRootEntry {
                id: format!("extra_{idx}"),
                label,
                writable: is_dir_writable(extra),
                path: extra.clone(),
            });
        }

        let session_files_root = match std::env::var_os(SESSION_FILES_ROOT_ENV)
            .filter(|v| !v.is_empty())
        {
            Some(explicit) => {
                let candidate = PathBuf::from(explicit);
                let canonical =
                    validate_and_prepare_root_dir(&candidate, SESSION_FILES_ROOT_ENV, true)?;
                if config.lock_data_root
                    && !allowed_roots
                        .iter()
                        .any(|root| canonical.starts_with(&root.path))
                {
                    return Err(format!(
                        "{SESSION_FILES_ROOT_ENV}='{}' must lie within FULLMAG_DATA_ROOT or FULLMAG_EXTRA_DATA_ROOTS when browse_root_locked=true",
                        canonical.display()
                    ));
                }
                canonical
            }
            None => {
                let default_dir = if config.server_mode.is_remote()
                    || std::env::var_os(DATA_ROOT_ENV).is_some_and(|v| !v.is_empty())
                {
                    primary_data_root.join(".fullmag-sessions")
                } else {
                    workspace_root.join("sessions")
                };
                if let Err(error) = fs::create_dir_all(&default_dir) {
                    tracing::warn!(
                        "failed to pre-create session_files_root '{}': {error}",
                        default_dir.display()
                    );
                }
                fs::canonicalize(&default_dir).unwrap_or(default_dir)
            }
        };

        if !allowed_roots
            .iter()
            .any(|root| session_files_root.starts_with(&root.path))
        {
            allowed_roots.push(DataRootEntry {
                id: "session_files_root".to_string(),
                label: "Session Files".to_string(),
                writable: is_dir_writable(&session_files_root),
                path: session_files_root.clone(),
            });
        }

        let explicit_project_storage_root = match std::env::var_os(PROJECT_STORAGE_ROOT_ENV)
            .filter(|v| !v.is_empty())
        {
            Some(raw) => {
                let root = PathBuf::from(raw);
                if !root.is_absolute() {
                    return Err(format!(
                        "{PROJECT_STORAGE_ROOT_ENV} must be an absolute path"
                    ));
                }
                let canonical = if root.exists() {
                    fs::canonicalize(&root).map_err(|error| {
                        format!(
                            "failed to canonicalize {PROJECT_STORAGE_ROOT_ENV} '{}': {error}",
                            root.display()
                        )
                    })?
                } else {
                    root
                };
                if config.lock_data_root
                    && !allowed_roots
                        .iter()
                        .any(|entry| canonical.starts_with(&entry.path))
                {
                    return Err(format!(
                        "{PROJECT_STORAGE_ROOT_ENV}='{}' must lie within DataRootPolicy in remote modes",
                        canonical.display()
                    ));
                }
                Some(canonical)
            }
            None => None,
        };

        tracing::info!(
            server_mode = config.server_mode.as_str(),
            locked = config.lock_data_root,
            data_root = %primary_data_root.display(),
            session_files_root = %session_files_root.display(),
            state_root = %state_root.display(),
            workspace_state_dir = %workspace_state_dir.display(),
            "resolved DataRootPolicy"
        );

        Ok(Self {
            server_mode: config.server_mode,
            locked: config.lock_data_root,
            primary_data_root,
            extra_data_roots,
            allowed_roots,
            session_files_root,
            state_root,
            workspace_state_dir,
            explicit_project_storage_root,
        })
    }

    /// Lightweight local default policy for unit tests and embedded construction.
    pub fn local_for_workspace(workspace_root: &Path) -> Self {
        let canonical =
            fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
        let session_files_root = canonical.join("sessions");
        let state_root = fullmag_workspace::state_dir().unwrap_or_else(|_| canonical.clone());
        let allowed_roots = vec![
            DataRootEntry {
                id: "data_root".to_string(),
                label: "Data Root".to_string(),
                path: canonical.clone(),
                writable: true,
            },
            DataRootEntry {
                id: "session_files_root".to_string(),
                label: "Session Files".to_string(),
                path: session_files_root.clone(),
                writable: true,
            },
        ];
        Self {
            server_mode: ServerDeploymentMode::Local,
            locked: false,
            primary_data_root: canonical,
            extra_data_roots: Vec::new(),
            allowed_roots,
            session_files_root,
            state_root: state_root.clone(),
            workspace_state_dir: state_root,
            explicit_project_storage_root: None,
        }
    }

    #[cfg(test)]
    pub fn locked_for_test(workspace_root: &Path) -> Self {
        let mut policy = Self::local_for_workspace(workspace_root);
        policy.locked = true;
        policy
    }

    pub fn server_mode(&self) -> ServerDeploymentMode {
        self.server_mode
    }

    pub fn is_locked(&self) -> bool {
        self.locked
    }

    pub fn primary_data_root(&self) -> &Path {
        &self.primary_data_root
    }

    pub fn extra_data_roots(&self) -> &[PathBuf] {
        &self.extra_data_roots
    }

    pub fn allowed_roots(&self) -> &[DataRootEntry] {
        &self.allowed_roots
    }

    pub fn session_files_root(&self) -> &Path {
        &self.session_files_root
    }

    pub fn state_root(&self) -> &Path {
        &self.state_root
    }

    pub fn workspace_state_dir(&self) -> &Path {
        &self.workspace_state_dir
    }

    pub fn state_tmp_dir(&self) -> PathBuf {
        self.state_root.join("tmp")
    }

    /// Persistent default `output_parent` for simulation outputs.
    /// In remote modes this is always `<data_root>/results` (never ephemeral `$SLURM_TMPDIR`).
    pub fn default_output_parent(&self) -> PathBuf {
        if let Some(root) = &self.explicit_project_storage_root {
            return root.join("runs").join("projects");
        }
        if self.server_mode.is_remote() || self.locked {
            self.primary_data_root.join("results")
        } else {
            fullmag_workspace::state_dir()
                .unwrap_or_else(|_| self.state_root.clone())
                .join("projects")
        }
    }

    /// Fast node-local scratch `temp_parent` default in remote modes (`<state_root>/tmp`).
    pub fn default_temp_parent(&self) -> Option<PathBuf> {
        if self.server_mode.is_remote() {
            Some(self.state_tmp_dir())
        } else {
            None
        }
    }

    /// Auto-detect local POSIX filesystem directories for `SessionStore` and `workspace.db`
    /// so shared HPC filesystems (Lustre, NFS, GPFS, BeeGFS, CephFS, FUSE) never break
    /// `SessionStore` durability checks or SQLite WAL locks.
    pub fn resolve_hpc_safe_state_dirs(
        config: &ServerRuntimeConfig,
    ) -> Result<(PathBuf, PathBuf), String> {
        let explicit_state = std::env::var_os(STATE_ROOT_ENV)
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os(STATE_DIR_ENV).filter(|v| !v.is_empty()))
            .map(PathBuf::from);
        let explicit_workspace = std::env::var_os(WORKSPACE_STATE_DIR_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);

        let default_state = fullmag_workspace::state_dir()
            .unwrap_or_else(|_| std::env::temp_dir().join("fullmag-state"));

        let chosen_state = if let Some(explicit) = explicit_state {
            explicit
        } else if config.server_mode.is_remote() && !is_supported_local_posix_fs(&default_state) {
            let local_fallback = pick_node_local_state_dir();
            tracing::warn!(
                original_state_dir = %default_state.display(),
                local_fallback = %local_fallback.display(),
                "default state_dir sits on a non-local/HPC filesystem; routing SessionStore and workspace.db to node-local POSIX scratch"
            );
            local_fallback
        } else {
            default_state
        };

        let chosen_workspace = explicit_workspace.unwrap_or_else(|| chosen_state.clone());

        fs::create_dir_all(&chosen_state).map_err(|error| {
            format!(
                "failed to prepare local state_root '{}': {error}",
                chosen_state.display()
            )
        })?;
        fs::create_dir_all(&chosen_workspace).map_err(|error| {
            format!(
                "failed to prepare local workspace_state_dir '{}': {error}",
                chosen_workspace.display()
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&chosen_state, fs::Permissions::from_mode(0o700));
            let _ = fs::set_permissions(&chosen_workspace, fs::Permissions::from_mode(0o700));
        }

        if config.server_mode.is_remote()
            && std::env::var_os(STATE_ROOT_ENV).is_none_or(|v| v.is_empty())
        {
            // SAFETY: called during single-threaded startup before worker tasks spawn.
            unsafe {
                std::env::set_var(STATE_ROOT_ENV, &chosen_state);
            }
        }
        if std::env::var_os(STATE_DIR_ENV).is_none_or(|v| v.is_empty()) {
            // SAFETY: called during single-threaded startup before worker tasks spawn.
            unsafe {
                std::env::set_var(STATE_DIR_ENV, &chosen_state);
            }
        }
        if std::env::var_os(WORKSPACE_STATE_DIR_ENV).is_none_or(|v| v.is_empty()) {
            unsafe {
                std::env::set_var(WORKSPACE_STATE_DIR_ENV, &chosen_workspace);
            }
        }

        let canonical_state = fs::canonicalize(&chosen_state).unwrap_or(chosen_state);
        let canonical_workspace = fs::canonicalize(&chosen_workspace).unwrap_or(chosen_workspace);
        Ok((canonical_state, canonical_workspace))
    }

    /// Seed `workspace.db` with `data_root` + `extra_data_roots` and run a non-blocking
    /// initial scan at startup so ephemeral `$SLURM_TMPDIR` nodes immediately populate
    /// "Recent Projects & Results" from the shared HPC `data_root`.
    pub fn seed_workspace_roots_and_scan_async(&self) {
        if !self.server_mode.is_remote() {
            return;
        }
        let mut seed_paths = vec![self.primary_data_root.clone()];
        seed_paths.extend(self.extra_data_roots.iter().cloned());
        tokio::task::spawn_blocking(move || {
            let Ok((workspace, _)) = Workspace::open_default() else {
                tracing::warn!("startup workspace seeding skipped: unable to open workspace.db");
                return;
            };
            if workspace.read_only_reason().is_some() {
                return;
            }
            let mut roots = workspace.roots().unwrap_or_default();
            let mut changed = false;
            for path in seed_paths {
                let path_str = path.to_string_lossy().into_owned();
                if !roots.iter().any(|existing| existing.path == path_str) {
                    roots.push(WorkspaceRoot {
                        path: path_str,
                        kinds: vec![ItemKind::Project, ItemKind::Script, ItemKind::Result],
                        recursive: true,
                        enabled: true,
                    });
                    changed = true;
                }
            }
            if changed {
                if let Err(error) = workspace.set_roots(&roots) {
                    tracing::warn!("failed to seed workspace.db roots: {error}");
                    return;
                }
            }
            let report = scan_roots(&workspace, &roots, &ScanOptions::default(), Actor::Web);
            tracing::info!(
                scanned = report.scanned,
                added = report.added,
                updated = report.updated,
                "completed initial remote data_root workspace scan"
            );
        });
    }

    /// Check whether `canonical` is a protected root that must never be deleted or renamed.
    pub fn is_protected_root(&self, canonical: &Path) -> bool {
        if canonical == self.state_root
            || self.state_root.starts_with(canonical)
            || canonical == self.workspace_state_dir
            || self.workspace_state_dir.starts_with(canonical)
        {
            return true;
        }
        self.allowed_roots
            .iter()
            .any(|root| canonical == root.path || root.path.starts_with(canonical))
    }

    /// Check whether `canonical` is exactly a jail boundary root (so `parent_path` must be `None`).
    pub fn is_jail_root(&self, canonical: &Path) -> bool {
        self.allowed_roots.iter().any(|root| root.path == canonical)
    }

    /// Fast predicate checking whether a stored path (e.g. from `workspace.db`) lies inside the
    /// allowed data roots (or optional active `session_dir`).
    pub fn is_path_within_policy(&self, path: &Path, session_dir: Option<&Path>) -> bool {
        if !self.locked {
            return true;
        }
        let check_path = match fs::canonicalize(path) {
            Ok(canonical) => canonical,
            Err(_) => {
                if !path.is_absolute()
                    || path.components().any(|c| matches!(c, Component::ParentDir))
                {
                    return false;
                }
                match nearest_existing_canonical_ancestor(path) {
                    Some(ancestor) => ancestor,
                    None => return false,
                }
            }
        };
        self.match_allowed_root(&check_path, session_dir).is_some()
    }

    /// Resolve an existing file or directory path, rejecting traversal, broken symlinks,
    /// and (when locked) any symlink or path escaping `DataRootPolicy` + optional `session_dir`.
    pub fn resolve_existing_entry(
        &self,
        raw_path: &str,
        extra_session_dir: Option<&Path>,
    ) -> Result<ResolvedServerPath, ApiError> {
        let candidate = parse_raw_server_path(raw_path)?;
        check_prefix_symlinks_existing(&candidate, self, extra_session_dir)?;

        let canonical = fs::canonicalize(&candidate).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => ApiError::not_found_with_code(
                "file_not_found",
                format!("path does not exist: '{}'", candidate.display()),
            ),
            io::ErrorKind::PermissionDenied => ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "path_unreadable",
                format!("path is not readable: '{}' ({error})", candidate.display()),
            ),
            _ => ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_path",
                format!("failed to resolve path '{}': {error}", candidate.display()),
            ),
        })?;

        self.wrap_canonical_path(canonical, extra_session_dir)
    }

    /// Resolve a target path for write/create operations (`mkdir`, `save`, `upload`, `save-as`).
    /// Rejects symlinks/reparse points on every component inside policy roots, Windows reserved
    /// names, and any target outside `DataRootPolicy` when locked.
    pub fn resolve_new_target(
        &self,
        raw_path: &str,
        extra_session_dir: Option<&Path>,
    ) -> Result<ResolvedNewTarget, ApiError> {
        let candidate = parse_raw_server_path(raw_path)?;

        let mut ancestor = candidate.as_path();
        let mut tail_components: Vec<OsString> = Vec::new();
        loop {
            match fs::symlink_metadata(ancestor) {
                Ok(meta) => {
                    if is_symlink_or_reparse(&meta) {
                        return Err(ApiError::with_status_and_code(
                            StatusCode::FORBIDDEN,
                            "path_outside_data_root",
                            format!(
                                "symbolic link or reparse point is rejected for write target '{}'",
                                ancestor.display()
                            ),
                        ));
                    }
                    if !tail_components.is_empty() && !meta.is_dir() {
                        return Err(ApiError::with_status_and_code(
                            StatusCode::BAD_REQUEST,
                            "path_not_directory",
                            format!("parent path '{}' is not a directory", ancestor.display()),
                        ));
                    }
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let Some(name) = ancestor.file_name() else {
                        return Err(ApiError::with_status_and_code(
                            StatusCode::BAD_REQUEST,
                            "invalid_path",
                            format!("path '{}' has no existing root ancestor", candidate.display()),
                        ));
                    };
                    validate_single_segment_name(name)?;
                    tail_components.push(name.to_os_string());
                    let Some(parent) = ancestor.parent() else {
                        return Err(ApiError::with_status_and_code(
                            StatusCode::BAD_REQUEST,
                            "invalid_path",
                            format!(
                                "path '{}' has no existing parent directory",
                                candidate.display()
                            ),
                        ));
                    };
                    ancestor = parent;
                }
                Err(error) => {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::FORBIDDEN,
                        "path_unreadable",
                        format!(
                            "cannot inspect target ancestor '{}': {error}",
                            ancestor.display()
                        ),
                    ));
                }
            }
        }
        tail_components.reverse();

        reject_any_symlink_in_existing_prefix(ancestor, self, extra_session_dir)?;

        let canonical_ancestor = fs::canonicalize(ancestor).map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_path",
                format!(
                    "cannot canonicalize ancestor '{}': {error}",
                    ancestor.display()
                ),
            )
        })?;

        let (parent_canonical, leaf_relative, full_target) = if tail_components.is_empty() {
            let leaf = canonical_ancestor.file_name().ok_or_else(|| {
                ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "protected_root",
                    "cannot target filesystem root",
                )
            })?;
            validate_single_segment_name(leaf)?;
            let parent = canonical_ancestor.parent().ok_or_else(|| {
                ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "protected_root",
                    "cannot target filesystem root",
                )
            })?;
            (
                parent.to_path_buf(),
                PathBuf::from(leaf),
                canonical_ancestor.clone(),
            )
        } else {
            let mut leaf_relative = PathBuf::new();
            let mut full_target = canonical_ancestor.clone();
            for seg in &tail_components {
                leaf_relative.push(seg);
                full_target.push(seg);
            }
            (canonical_ancestor, leaf_relative, full_target)
        };

        let root_id = match self.match_allowed_root(&full_target, extra_session_dir) {
            Some((id, _)) => id,
            None if self.locked => {
                return Err(ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "path_outside_data_root",
                    format!(
                        "target path '{}' lies outside the server data_root policy",
                        full_target.display()
                    ),
                ));
            }
            None => "host".to_string(),
        };

        if self.locked && self.match_allowed_root(&parent_canonical, extra_session_dir).is_none() {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "path_outside_data_root",
                format!(
                    "parent directory '{}' lies outside the server data_root policy",
                    parent_canonical.display()
                ),
            ));
        }

        Ok(ResolvedNewTarget {
            parent_canonical,
            leaf_relative,
            full_target,
            root_id,
        })
    }

    /// Validate `output_parent` for simulation outputs (must lie inside `DataRootPolicy`
    /// or active `session_dir` when locked).
    pub fn validate_output_parent(
        &self,
        raw_path: &str,
        extra_session_dir: Option<&Path>,
    ) -> Result<PathBuf, ApiError> {
        let resolved = self.resolve_new_target(raw_path, extra_session_dir)?;
        Ok(resolved.full_target)
    }

    /// Validate `temp_parent` for simulation scratch: in locked remote modes allowed ONLY
    /// under `<state_root>/tmp` OR inside `DataRootPolicy`.
    pub fn validate_temp_parent(&self, raw_path: &str) -> Result<PathBuf, ApiError> {
        let candidate = parse_raw_server_path(raw_path)?;
        if !self.locked {
            return Ok(candidate);
        }

        let state_tmp = self.state_tmp_dir();
        let _ = fs::create_dir_all(&state_tmp);
        let canonical_state_tmp = fs::canonicalize(&state_tmp).unwrap_or(state_tmp);

        let normalized = lexical_resolve_against_existing_ancestor(&candidate)?;
        if normalized.starts_with(&canonical_state_tmp) {
            return Ok(normalized);
        }

        let resolved = self.resolve_new_target(raw_path, None)?;
        Ok(resolved.full_target)
    }

    /// Resolve a relative path strictly inside `anchor_root` (used by `/v2/sessions/current/files/*`).
    /// Rejects symlinks/reparse points on every component and Windows reserved names.
    pub fn resolve_relative_in_dir(anchor_root: &Path, rel_path: &str) -> Result<PathBuf, ApiError> {
        let trimmed = rel_path.trim();
        if trimmed.is_empty() || trimmed == "." {
            return fs::canonicalize(anchor_root).map_err(|error| {
                ApiError::internal(format!(
                    "session directory '{}' is unavailable: {error}",
                    anchor_root.display()
                ))
            });
        }
        fullmag_session::repository_path::validate_relative_path(trimmed).map_err(|error| {
            ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "invalid_relative_path",
                format!("invalid relative session path '{trimmed}': {error}"),
            )
        })?;
        let canonical_root = fs::canonicalize(anchor_root).map_err(|error| {
            ApiError::internal(format!(
                "session directory '{}' is unavailable: {error}",
                anchor_root.display()
            ))
        })?;
        let mut cursor = canonical_root.clone();
        for segment in trimmed.split('/') {
            validate_single_segment_name(OsStr::new(segment))?;
            cursor.push(segment);
            match fs::symlink_metadata(&cursor) {
                Ok(meta) => {
                    if is_symlink_or_reparse(&meta) {
                        return Err(ApiError::with_status_and_code(
                            StatusCode::FORBIDDEN,
                            "path_outside_data_root",
                            format!("symbolic link rejected inside session directory: '{trimmed}'"),
                        ));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::FORBIDDEN,
                        "path_unreadable",
                        format!("cannot inspect '{}': {error}", cursor.display()),
                    ));
                }
            }
        }
        if !cursor.starts_with(&canonical_root) {
            return Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "path_outside_data_root",
                "resolved path escaped session directory",
            ));
        }
        Ok(cursor)
    }

    fn match_allowed_root(
        &self,
        canonical: &Path,
        extra_session_dir: Option<&Path>,
    ) -> Option<(String, PathBuf)> {
        if let Some(session_dir) = extra_session_dir {
            let canonical_session =
                fs::canonicalize(session_dir).unwrap_or_else(|_| session_dir.to_path_buf());
            if canonical.starts_with(&canonical_session) {
                return Some(("current_session".to_string(), canonical_session));
            }
        }
        for entry in &self.allowed_roots {
            if canonical.starts_with(&entry.path) {
                return Some((entry.id.clone(), entry.path.clone()));
            }
        }
        None
    }

    fn wrap_canonical_path(
        &self,
        canonical: PathBuf,
        extra_session_dir: Option<&Path>,
    ) -> Result<ResolvedServerPath, ApiError> {
        match self.match_allowed_root(&canonical, extra_session_dir) {
            Some((root_id, root_path)) => {
                let relative_to_root = canonical
                    .strip_prefix(&root_path)
                    .unwrap_or(Path::new(""))
                    .to_path_buf();
                Ok(ResolvedServerPath {
                    canonical,
                    root_id,
                    relative_to_root,
                })
            }
            None if self.locked => Err(ApiError::with_status_and_code(
                StatusCode::FORBIDDEN,
                "path_outside_data_root",
                format!(
                    "path '{}' lies outside the server data_root policy",
                    canonical.display()
                ),
            )),
            None => Ok(ResolvedServerPath {
                relative_to_root: canonical.clone(),
                canonical,
                root_id: "host".to_string(),
            }),
        }
    }
}

fn resolve_primary_data_root(
    mode: ServerDeploymentMode,
    workspace_root: &Path,
) -> Result<PathBuf, String> {
    if let Some(explicit) = std::env::var_os(DATA_ROOT_ENV).filter(|v| !v.is_empty()) {
        let candidate = PathBuf::from(explicit);
        return validate_and_prepare_root_dir(&candidate, DATA_ROOT_ENV, true);
    }

    let home_dir = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);

    if mode.is_remote() {
        if let Ok(cwd) = std::env::current_dir() {
            let canonical_cwd = fs::canonicalize(&cwd).unwrap_or(cwd);
            if !is_unsuitable_system_cwd(&canonical_cwd) && is_dir_writable(&canonical_cwd) {
                return Ok(canonical_cwd);
            }
            tracing::info!(
                cwd = %canonical_cwd.display(),
                "current working directory is a system or non-writable directory; falling back to HOME for data_root"
            );
        }
        if let Some(home) = home_dir.filter(|p| p.is_dir()) {
            return Ok(fs::canonicalize(&home).unwrap_or(home));
        }
        return Ok(fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf()));
    }

    if let Some(home) = home_dir.filter(|p| p.is_dir()) {
        return Ok(fs::canonicalize(&home).unwrap_or(home));
    }
    if let Ok(cwd) = std::env::current_dir() {
        return Ok(fs::canonicalize(&cwd).unwrap_or(cwd));
    }
    Ok(fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf()))
}

fn check_prefix_symlinks_existing(
    candidate: &Path,
    policy: &DataRootPolicy,
    extra_session_dir: Option<&Path>,
) -> Result<(), ApiError> {
    let mut prefix = PathBuf::new();
    for component in candidate.components() {
        prefix.push(component.as_os_str());
        match fs::symlink_metadata(&prefix) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) {
                    let target = fs::canonicalize(&prefix).map_err(|_| {
                        ApiError::with_status_and_code(
                            StatusCode::BAD_REQUEST,
                            "broken_symlink",
                            format!("path contains a broken symlink at '{}'", prefix.display()),
                        )
                    })?;
                    if policy.locked
                        && policy.match_allowed_root(&target, extra_session_dir).is_none()
                    {
                        return Err(ApiError::with_status_and_code(
                            StatusCode::FORBIDDEN,
                            "path_outside_data_root",
                            format!(
                                "symlink at '{}' points outside server data_root",
                                prefix.display()
                            ),
                        ));
                    }
                }
            }
            Err(_) => break,
        }
    }
    Ok(())
}

fn reject_any_symlink_in_existing_prefix(
    existing: &Path,
    policy: &DataRootPolicy,
    extra_session_dir: Option<&Path>,
) -> Result<(), ApiError> {
    let mut prefix = PathBuf::new();
    for component in existing.components() {
        prefix.push(component.as_os_str());
        if let Ok(meta) = fs::symlink_metadata(&prefix) {
            if is_symlink_or_reparse(&meta) {
                let inside_policy_root = prefix
                    .parent()
                    .and_then(|parent| fs::canonicalize(parent).ok())
                    .is_some_and(|parent_canonical| {
                        policy
                            .match_allowed_root(&parent_canonical, extra_session_dir)
                            .is_some()
                    });
                if prefix == existing || inside_policy_root {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::FORBIDDEN,
                        "path_outside_data_root",
                        format!("symbolic link rejected at '{}'", prefix.display()),
                    ));
                }
            }
        }
    }
    Ok(())
}
