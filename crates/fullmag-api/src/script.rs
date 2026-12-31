//! Script builder and Python helper invocation.

use crate::error::ApiError;
use crate::resource_limits::BOUNDED_PYTHON_HELPER_LOG_LIMIT;
use crate::types::*;
use fullmag_application::script_source_capture::{
    material_catalog_input, runtime_helper_loads_authored_script, MATERIAL_CATALOG_UNAVAILABLE,
};
use fullmag_authoring::{
    scene_document_problem_projection, scene_document_to_script_builder, SceneDocument, StudyPlan,
    ScriptBuilderState,
};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as ProcessCommand, Output, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const BOUNDED_PYTHON_HELPER_TIMEOUT: Duration =
    Duration::from_secs(crate::resource_limits::PYTHON_HELPER_TIMEOUT_SECONDS);
// Source capture hashes the complete bounded runtime closure before and after
// export and separately revalidates every file; it is not a single DSL render.
const BOUNDED_SOURCE_CAPTURE_TIMEOUT: Duration =
    Duration::from_secs(crate::resource_limits::SOURCE_CAPTURE_TIMEOUT_SECONDS);
/// Code of a bounded helper that hit its deadline and was killed and reaped.
pub(crate) const PYTHON_HELPER_TIMEOUT_CODE: &str = "python_helper_timeout";
/// Code of a cancellable progress helper killed in response to user cancellation.
pub(crate) const PYTHON_HELPER_CANCELLED_CODE: &str = "python_helper_cancelled";
const BOUNDED_PYTHON_HELPER_POLL_INTERVAL: Duration = Duration::from_millis(20);
// A direct applied-script run config realizes the solver's geometry assets
// and serializes the shared-domain mesh with the stage inputs. Keep its file
// output and runtime bounded independently of ordinary authoring helpers.
const BOUNDED_APPLIED_RUN_CONFIG_TIMEOUT: Duration =
    Duration::from_secs(crate::resource_limits::SCENE_PREPARATION_WAIT_SECONDS);
const BOUNDED_APPLIED_RUN_CONFIG_OUTPUT_LIMIT: u64 = 128 * 1024 * 1024;
const STREAMED_PYTHON_HELPER_LINE_LIMIT: usize = 16 * 1024;
const STREAMED_PYTHON_HELPER_STDERR_LIMIT: usize = 128 * 1024;
const STREAMED_PYTHON_HELPER_TRUNCATION_MARKER: &str = "[earlier helper stderr truncated]\n";
const STREAMED_PYTHON_HELPER_STDERR_TAIL_LIMIT: usize =
    STREAMED_PYTHON_HELPER_STDERR_LIMIT - STREAMED_PYTHON_HELPER_TRUNCATION_MARKER.len();
const STREAMED_PYTHON_PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
const PYTHON_PROGRESS_LABEL_LIMIT: usize = 256;
const PYTHON_PROGRESS_MESSAGE_LIMIT: usize = 1024;

pub(crate) fn repo_root() -> PathBuf {
    if let Some(root) = std::env::current_exe().ok().and_then(|executable| {
        fullmag_runtime_control::python_runtime::packaged_windows_root(&executable)
    }) {
        return root;
    }
    if let Some(root) = std::env::var_os("FULLMAG_REPO_ROOT") {
        return PathBuf::from(root);
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crate dir should have parent")
        .parent()
        .expect("workspace root should exist")
        .to_path_buf()
}

/// Resolve the writable per-user state root supplied by the launcher.  A
/// packaged install may live below Program Files, so generated live-workspace
/// files and mesh caches must not be placed next to the read-only binaries.
pub(crate) fn state_root(repo_root: &Path) -> Result<PathBuf, ApiError> {
    if let Some(configured) = fullmag_runtime_control::python_runtime::validated_state_override(
        std::env::var_os("FULLMAG_STATE_ROOT").map(PathBuf::from),
    )
    .map_err(|error| ApiError::internal(error.to_string()))?
    {
        return Ok(configured);
    }
    fullmag_runtime_control::python_runtime::packaged_windows_state_root(repo_root)
        .map(|root| root.unwrap_or_else(|| repo_root.join(".fullmag")))
        .map_err(|error| {
            ApiError::internal(format!(
                "Windows package state directory unavailable: {error}"
            ))
        })
}

pub(crate) const SCRIPT_ORIGIN_USER_FILE: &str = "user_file";
pub(crate) const SCRIPT_ORIGIN_GENERATED: &str = "generated";
pub(crate) const SCRIPT_ORIGIN_NONE: &str = "none";

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
}

/// Compute SHA-256 of `bytes` after stripping an optional leading UTF-8 BOM and
/// normalizing `\r\n` -> `\n`. Used to evaluate `unsaved_to_disk` accurately when
/// saving an LF buffer into a CRLF file (or vice versa) without falsely leaving
/// `unsaved_to_disk = true`.
pub(crate) fn normalized_lf_sha256_hex(bytes: &[u8]) -> String {
    let mut norm = StreamingLfNormalizingHasher::new();
    norm.update(bytes);
    norm.finalize_hex()
}

struct StreamingLfNormalizingHasher {
    hasher: sha2::Sha256,
    bom_checked: bool,
    bom_buf: Vec<u8>,
    pending_cr: bool,
}

impl StreamingLfNormalizingHasher {
    fn new() -> Self {
        use sha2::Digest;
        Self {
            hasher: sha2::Sha256::new(),
            bom_checked: false,
            bom_buf: Vec::with_capacity(3),
            pending_cr: false,
        }
    }

    fn update(&mut self, mut chunk: &[u8]) {
        if !self.bom_checked {
            let need = 3usize.saturating_sub(self.bom_buf.len());
            let take = need.min(chunk.len());
            self.bom_buf.extend_from_slice(&chunk[..take]);
            chunk = &chunk[take..];
            if self.bom_buf.len() == 3 {
                self.bom_checked = true;
                let prefix = std::mem::take(&mut self.bom_buf);
                if prefix.as_slice() != [0xEF, 0xBB, 0xBF] {
                    self.feed_body(&prefix);
                }
            }
        }
        if !chunk.is_empty() {
            self.feed_body(chunk);
        }
    }

    fn feed_body(&mut self, bytes: &[u8]) {
        use sha2::Digest;
        let mut out = Vec::with_capacity(bytes.len() + 1);
        for &b in bytes {
            if self.pending_cr {
                if b == b'\n' {
                    out.push(b'\n');
                    self.pending_cr = false;
                } else if b == b'\r' {
                    out.push(b'\r');
                } else {
                    out.push(b'\r');
                    out.push(b);
                    self.pending_cr = false;
                }
            } else if b == b'\r' {
                self.pending_cr = true;
            } else {
                out.push(b);
            }
        }
        if !out.is_empty() {
            self.hasher.update(&out);
        }
    }

    fn finalize_hex(mut self) -> String {
        use sha2::Digest;
        if !self.bom_checked && !self.bom_buf.is_empty() {
            let prefix = std::mem::take(&mut self.bom_buf);
            self.feed_body(&prefix);
        }
        if self.pending_cr {
            self.hasher.update([b'\r']);
        }
        self.hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    }
}

/// Stream-hash any regular file via a 64 KiB `BufReader` with NO size cap
/// (closes the 64 MiB asset fingerprint gap without buffering files in RAM).
pub(crate) fn stream_sha256_regular_file(path: &Path) -> io::Result<String> {
    let (raw, _) = stream_sha256_and_normalized_lf_regular_file(path)?;
    Ok(raw)
}

/// Stream-hash any regular file once, returning `(raw_sha256, normalized_lf_sha256)`
/// so CRLF-backed files compare consistently against LF `S2_applied` buffers across
/// `GET /model/script`, `/apply`, `/save`, and `/restore`.
pub(crate) fn stream_sha256_and_normalized_lf_regular_file(
    path: &Path,
) -> io::Result<(String, String)> {
    use sha2::{Digest, Sha256};
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is not a regular file",
        ));
    }
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut norm = StreamingLfNormalizingHasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        norm.update(&buf[..n]);
    }
    let raw = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok((raw, norm.finalize_hex()))
}

/// Derive a server-owned opaque binding identifier (`bind-<24-hex>`) from the
/// active session ID and canonicalized script path key. Two distinct files with
/// identical content always map to different binding identifiers, and renderer
/// payloads never pass raw paths back to the server (R2/R3).
pub(crate) fn compute_script_binding_id(
    session_id: &str,
    workspace_root: &Path,
    script_path: &str,
) -> String {
    let trimmed = script_path.trim();
    let canonical_key = if trimmed.is_empty() {
        format!(
            "scratch:{session_id}:{}",
            comparable_path(workspace_root).to_string_lossy()
        )
    } else {
        format!(
            "file:{session_id}:{}",
            comparable_path(Path::new(trimmed)).to_string_lossy()
        )
    };
    let digest = sha256_hex(canonical_key.as_bytes());
    format!("bind-{}", &digest[..24])
}

/// Resolve the server-owned disk save policy for the session's active script
/// (ADR 0091 / R2 / R4).
pub(crate) fn resolve_disk_write_policy(
    workspace_root: &Path,
    script_path: &Path,
    origin: &str,
) -> DiskWritePolicy {
    if origin == SCRIPT_ORIGIN_NONE {
        return DiskWritePolicy::HostDialogRequired;
    }
    if origin == SCRIPT_ORIGIN_GENERATED {
        return DiskWritePolicy::Direct;
    }

    if let Some(output_root) = std::env::var_os("FULLMAG_SCRIPT_OUTPUT_ROOT").map(PathBuf::from) {
        let source_root = std::env::var_os("FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/opt/fullmag/source"));
        let canonical_script = comparable_path(script_path);
        let canonical_source_root = comparable_path(&source_root);
        let canonical_output_root = comparable_path(&output_root);
        if canonical_script.starts_with(&canonical_output_root)
            || canonical_script.starts_with(&canonical_source_root)
        {
            return DiskWritePolicy::ExplicitSaveOnly;
        }
        return DiskWritePolicy::ExportCopyOnly;
    }

    let container_ro_source = Path::new("/opt/fullmag/source");
    if container_ro_source.is_dir() {
        let canonical_script = comparable_path(script_path);
        if canonical_script.starts_with(comparable_path(container_ro_source))
            && !canonical_script.starts_with(comparable_path(workspace_root))
        {
            return DiskWritePolicy::ExportCopyOnly;
        }
    }

    if std::env::var_os("FULLMAG_DESKTOP_HOST_DIALOG_SAVE")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        return DiskWritePolicy::HostDialogRequired;
    }

    DiskWritePolicy::ExplicitSaveOnly
}

pub(crate) fn render_starter_script_for_scene(
    fallback_name: &str,
    scene: Option<&SceneDocument>,
    fallback_backend: &str,
    fallback_device: &str,
    fallback_precision: &str,
) -> String {
    let raw_name = scene
        .map(|scene| scene.scene.name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| fallback_name.trim());
    let name = if raw_name.is_empty() {
        "untitled_study"
    } else {
        raw_name
    };
    let name_lit = serde_json::to_string(name).unwrap_or_else(|_| "\"untitled_study\"".to_string());

    let (backend, device, precision) = scene
        .map(|scene| {
            (
                scene.study.requested_backend.as_str(),
                scene.study.requested_device.as_str(),
                scene.study.requested_precision.as_str(),
            )
        })
        .unwrap_or((fallback_backend, fallback_device, fallback_precision));
    let backend_lit = serde_json::to_string(if backend.trim().is_empty() { "auto" } else { backend })
        .unwrap_or_else(|_| "\"auto\"".to_string());
    let device_lit = serde_json::to_string(if device.trim().is_empty() { "auto" } else { device })
        .unwrap_or_else(|_| "\"auto\"".to_string());
    let precision_lit =
        serde_json::to_string(if precision.trim().is_empty() { "double" } else { precision })
            .unwrap_or_else(|_| "\"double\"".to_string());

    format!(
        "import fullmag as fm\n\n# %% Study\nstudy = fm.study({name_lit})\nstudy.engine({backend_lit})\nstudy.device({device_lit}, precision={precision_lit})\n\n# %% Geometry & Material\n# Add objects and material properties below, or author them in the Inspector.\n"
    )
}

/// Render a clean, valid StudyBuilder starter script for an empty scratch
/// session (`origin: "none"`) when canonical `script_builder/` cannot render
/// an empty/incomplete scene.
pub(crate) fn render_starter_script_source(snapshot: &SessionStateResponse) -> String {
    render_starter_script_for_scene(
        snapshot.session.problem_name.as_str(),
        snapshot.scene_document.as_ref(),
        snapshot.session.requested_backend.as_str(),
        snapshot.session.requested_device.as_str(),
        snapshot.session.requested_precision.as_str(),
    )
}

/// Canonicalize the longest existing ancestor and re-append the missing tail,
/// so a path that does not exist yet still compares against canonical roots
/// (Windows canonical paths carry a `\\?\` prefix).
pub(crate) fn comparable_path(path: &Path) -> PathBuf {
    let mut existing = path;
    let mut tail = Vec::new();
    loop {
        if let Ok(canonical) = fs::canonicalize(existing) {
            return tail
                .iter()
                .rev()
                .fold(canonical, |joined, part| joined.join(part));
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
                tail.push(name.to_os_string());
                existing = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// Classify the session script. A script inside the live workspace or the
/// session store is Fullmag-managed (`generated`); any other file is the
/// user's own (`user_file`) and must never be written by the application.
#[cfg(test)]
pub(crate) fn script_origin(workspace_root: &Path, script_path: &str) -> &'static str {
    script_origin_for_session(workspace_root, None, script_path)
}

pub(crate) fn script_origin_for_session(
    workspace_root: &Path,
    session_dir: Option<&Path>,
    script_path: &str,
) -> &'static str {
    let script_path = script_path.trim();
    if script_path.is_empty() {
        return SCRIPT_ORIGIN_NONE;
    }
    let script = comparable_path(Path::new(script_path));
    let mut managed_roots = vec![comparable_path(workspace_root)];
    if let Some(parent) = workspace_root.parent() {
        managed_roots.push(comparable_path(&parent.join("session-store")));
    }
    if let Some(session_dir) = session_dir.filter(|dir| !dir.as_os_str().is_empty()) {
        managed_roots.push(comparable_path(
            &session_dir.join(crate::session_files::INTERNAL_SESSION_META_DIR),
        ));
    }
    if managed_roots.iter().any(|root| script.starts_with(root)) {
        SCRIPT_ORIGIN_GENERATED
    } else {
        SCRIPT_ORIGIN_USER_FILE
    }
}

fn legacy_sanitize_session_folder(session_id: &str) -> String {
    let sanitized: String = session_id
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "default".to_string()
    } else {
        sanitized
    }
}

/// Collision-free per-session folder key combining a readable sanitized prefix
/// (up to 40 ASCII `[A-Za-z0-9_-]` chars) with a 16-hex-char SHA-256 digest of
/// the full raw `session_id` so distinct IDs (such as `sample.1` vs `sample_1`)
/// never collide.
pub(crate) fn session_folder_key(session_id: &str) -> String {
    let prefix: String = session_id
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let prefix = if prefix.is_empty() {
        "default"
    } else {
        prefix.as_str()
    };
    let digest = sha256_hex(session_id.as_bytes());
    format!("{prefix}-{}", &digest[..16])
}

/// Per-session canonical script path for scratch sessions that have no input script.
/// Isolates concurrent scratch sessions so syncing one never overwrites another.
pub(crate) fn scratch_scene_script_path(workspace_root: &Path, session_id: &str) -> PathBuf {
    workspace_root
        .join("sessions")
        .join(session_folder_key(session_id))
        .join("scene_document.py")
}

/// Managed export copy for a user script scoped per session and keyed by full
/// canonical binding identity:
/// `<workspace_root>/sessions/<session_folder_key>/exports/<stem>-<binding_hash8>.canonical.py`
/// so neither concurrent sessions nor two files sharing a basename ever collide.
pub(crate) fn managed_export_copy_path(
    workspace_root: &Path,
    session_id: &str,
    script_path: &Path,
) -> PathBuf {
    let stem = script_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("script");
    let canonical = comparable_path(script_path);
    let binding_hash = sha256_hex(canonical.to_string_lossy().as_bytes());
    workspace_root
        .join("sessions")
        .join(session_folder_key(session_id))
        .join("exports")
        .join(format!("{stem}-{}.canonical.py", &binding_hash[..8]))
}

pub(crate) fn legacy_managed_export_copy_path(
    workspace_root: &Path,
    session_id: &str,
    script_path: &Path,
) -> PathBuf {
    let stem = script_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("script");
    let canonical = comparable_path(script_path);
    let binding_hash = sha256_hex(canonical.to_string_lossy().as_bytes());
    workspace_root
        .join("sessions")
        .join(legacy_sanitize_session_folder(session_id))
        .join("exports")
        .join(format!("{stem}-{}.canonical.py", &binding_hash[..8]))
}

/// Verify whether a legacy-path managed export copy belongs to this session by
/// requiring an exact match on both `last_synced.path` and on-disk SHA-256.
/// Never blindly reads a legacy lossy folder that could belong to another session.
pub(crate) fn verified_legacy_managed_export_copy_path(
    workspace_root: &Path,
    session_id: &str,
    script_path: &Path,
    last_synced: Option<&SyncedCanonicalScript>,
) -> Option<PathBuf> {
    let synced = last_synced?;
    let legacy = legacy_managed_export_copy_path(workspace_root, session_id, script_path);
    if comparable_path(&synced.path) != comparable_path(&legacy) {
        return None;
    }
    let bytes = fs::read(&legacy).ok()?;
    if fullmag_session::hex_sha256(&bytes) != synced.script_sha256 {
        return None;
    }
    Some(legacy)
}

pub(crate) fn session_script_summary_for_session(
    workspace_root: &Path,
    session_dir: Option<&Path>,
    session_id: &str,
    script_path: &str,
    include_hash: bool,
) -> Option<SessionScriptSummary> {
    let origin = script_origin_for_session(workspace_root, session_dir, script_path);
    if origin == SCRIPT_ORIGIN_NONE {
        return None;
    }
    let script_path = script_path.trim();
    let user_file = origin == SCRIPT_ORIGIN_USER_FILE;
    let sha256 = if include_hash {
        use sha2::{Digest, Sha256};
        fs::read(script_path).ok().map(|bytes| {
            Sha256::digest(&bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        })
    } else {
        None
    };
    Some(SessionScriptSummary {
        origin: origin.to_string(),
        path: script_path.to_string(),
        writable: !user_file,
        managed_copy_path: user_file.then(|| {
            managed_export_copy_path(workspace_root, session_id, Path::new(script_path))
                .display()
                .to_string()
        }),
        sha256,
    })
}

struct TempFileCleanup(Option<PathBuf>);

impl TempFileCleanup {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileCleanup {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

fn overrides_has_key(overrides: &Value, key: &str) -> bool {
    overrides
        .as_object()
        .is_some_and(|map| map.contains_key(key))
}

const SOLVER_CONVENIENCE_TIMESTEP_KEYS: [&str; 4] = ["dt_initial", "dt_min", "dt_max", "max_err"];

fn solver_value_is_active_scalar(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(_) => true,
    }
}

fn merge_json_objects_recursive(
    existing: &mut serde_json::Map<String, Value>,
    patch: &serde_json::Map<String, Value>,
) {
    for (k, v) in patch {
        match (existing.get_mut(k), v) {
            (Some(Value::Object(existing_nested)), Value::Object(patch_nested)) => {
                merge_json_objects_recursive(existing_nested, patch_nested);
            }
            _ => {
                existing.insert(k.clone(), v.clone());
            }
        }
    }
}

fn merge_solver_overrides(
    existing_solver: &mut serde_json::Map<String, Value>,
    patch_solver: &serde_json::Map<String, Value>,
) {
    let patch_has_fixed = solver_value_is_active_scalar(patch_solver.get("fixed_timestep"));
    let patch_has_adaptive_obj = patch_solver
        .get("adaptive_timestep")
        .is_some_and(Value::is_object);
    let patch_has_active_convenience = SOLVER_CONVENIENCE_TIMESTEP_KEYS
        .iter()
        .any(|key| solver_value_is_active_scalar(patch_solver.get(*key)));

    // Clear ONLY competing base timestep keys that were not explicitly provided
    // in `patch_solver` so a valid mode switch (e.g. fixed -> adaptive or
    // adaptive -> fixed) succeeds while an internally conflicting patch still
    // reaches validation and fails closed.
    if patch_has_fixed {
        if !patch_solver.contains_key("adaptive_timestep") {
            existing_solver.remove("adaptive_timestep");
        }
        for key in SOLVER_CONVENIENCE_TIMESTEP_KEYS {
            if !patch_solver.contains_key(key) {
                existing_solver.remove(key);
            }
        }
    }
    if patch_has_adaptive_obj {
        if !patch_solver.contains_key("fixed_timestep") {
            existing_solver.remove("fixed_timestep");
        }
        for key in SOLVER_CONVENIENCE_TIMESTEP_KEYS {
            if !patch_solver.contains_key(key) {
                existing_solver.remove(key);
            }
        }
    }
    if patch_has_active_convenience {
        if !patch_solver.contains_key("fixed_timestep") {
            existing_solver.remove("fixed_timestep");
        }
        if !patch_solver.contains_key("adaptive_timestep") {
            existing_solver.remove("adaptive_timestep");
        }
    }

    for (nested_key, nested_val) in patch_solver {
        if nested_key == "adaptive_timestep" {
            match (existing_solver.get_mut("adaptive_timestep"), nested_val) {
                (Some(Value::Object(existing_adapt)), Value::Object(patch_adapt)) => {
                    if patch_adapt
                        .get("tolerance_mode")
                        .and_then(Value::as_str)
                        == Some("max_error")
                    {
                        for adv_key in [
                            "rtol",
                            "safety",
                            "growth_limit",
                            "shrink_limit",
                            "max_spin_rotation",
                            "norm_tolerance",
                        ] {
                            if !patch_adapt.contains_key(adv_key) {
                                existing_adapt.remove(adv_key);
                            }
                        }
                    }
                    merge_json_objects_recursive(existing_adapt, patch_adapt);
                }
                _ => {
                    existing_solver.insert(nested_key.clone(), nested_val.clone());
                }
            }
            continue;
        }
        match (existing_solver.get_mut(nested_key), nested_val) {
            (Some(Value::Object(existing_nested)), Value::Object(patch_nested)) => {
                merge_json_objects_recursive(existing_nested, patch_nested);
            }
            _ => {
                existing_solver.insert(nested_key.clone(), nested_val.clone());
            }
        }
    }
}

fn validate_explicit_script_overrides(explicit: &Value) -> Result<(), ApiError> {
    let explicit_map = explicit.as_object().ok_or_else(|| {
        ApiError::bad_request("explicit script overrides must be a JSON object")
    })?;
    if let Some(solver_value) = explicit_map.get("solver") {
        if !solver_value.is_object() {
            return Err(ApiError::with_status_and_code(
                axum::http::StatusCode::BAD_REQUEST,
                "invalid_script_override",
                "explicit script override 'solver' must be a JSON object and cannot be null",
            ));
        }
    }
    Ok(())
}

fn merge_explicit_overrides_onto_scene_overrides(
    mut base: Value,
    explicit: &Value,
) -> Result<Value, ApiError> {
    validate_explicit_script_overrides(explicit)?;
    const ATOMIC_OBJECT_OVERRIDE_KEYS: &[&str] = &[
        "pbc",
        "thermal_noise",
        "dynamics",
        "thermodynamics",
        "external_field",
        "initial_state",
        "output_storage",
        "table_autosave",
        "study_pipeline",
        "excitation_analysis",
        "compute_resources",
        "execution_profile",
        "shared_domain_mesh_source",
        "fem_domain_mesh",
        "universe",
        "scene_object_notes",
    ];
    let explicit_map = explicit.as_object().ok_or_else(|| {
        ApiError::bad_request("explicit script overrides must be a JSON object")
    })?;
    let base_map = base.as_object_mut().ok_or_else(|| {
        ApiError::internal("scene document rewrite overrides must be a JSON object")
    })?;
    let explicit_has_solver = explicit_map.contains_key("solver");
    let explicit_has_stages = explicit_map.contains_key("stages");
    let pre_merge_solver = if explicit_has_solver && !explicit_has_stages {
        base_map.get("solver").cloned()
    } else {
        None
    };
    for (key, value) in explicit_map {
        if ATOMIC_OBJECT_OVERRIDE_KEYS.contains(&key.as_str()) {
            base_map.insert(key.clone(), value.clone());
            continue;
        }
        if key == "solver" {
            let Some(patch_solver) = value.as_object() else {
                return Err(ApiError::with_status_and_code(
                    axum::http::StatusCode::BAD_REQUEST,
                    "invalid_script_override",
                    "explicit script override 'solver' must be a JSON object and cannot be null",
                ));
            };
            if let Some(Value::Object(existing_solver)) = base_map.get_mut(key) {
                merge_solver_overrides(existing_solver, patch_solver);
                continue;
            }
            base_map.insert(key.clone(), value.clone());
            continue;
        }
        match (base_map.get_mut(key), value) {
            (Some(Value::Object(existing_obj)), Value::Object(patch_obj)) => {
                for (nested_key, nested_val) in patch_obj {
                    existing_obj.insert(nested_key.clone(), nested_val.clone());
                }
            }
            _ => {
                base_map.insert(key.clone(), value.clone());
            }
        }
    }
    if let (Some(Value::Object(old_solver)), Some(Value::Array(stages))) =
        (pre_merge_solver.as_ref(), base_map.get_mut("stages"))
    {
        for stage in stages.iter_mut() {
            let Some(stage_obj) = stage.as_object_mut() else {
                continue;
            };
            let is_run = stage_obj
                .get("kind")
                .and_then(Value::as_str)
                .is_some_and(|kind| kind.eq_ignore_ascii_case("run"));
            if !is_run {
                continue;
            }
            if override_stage_matches_solver(stage_obj, old_solver) {
                for key in [
                    "integrator",
                    "fixed_timestep",
                    "adaptive_timestep",
                    "dt_initial",
                    "dt_min",
                    "dt_max",
                    "max_err",
                ] {
                    stage_obj.remove(key);
                }
            }
        }
    }
    Ok(base)
}

fn override_opt_f64(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn override_stage_matches_solver(
    stage_obj: &serde_json::Map<String, Value>,
    solver_obj: &serde_json::Map<String, Value>,
) -> bool {
    let stage_int = stage_obj
        .get("integrator")
        .and_then(Value::as_str)
        .unwrap_or("");
    let solver_int = solver_obj
        .get("integrator")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !normalize_solver_integrator(stage_int)
        .eq_ignore_ascii_case(normalize_solver_integrator(solver_int))
    {
        return false;
    }
    if !approx_opt_f64_eq(
        override_opt_f64(stage_obj.get("fixed_timestep")),
        override_opt_f64(solver_obj.get("fixed_timestep")),
        false,
    ) {
        return false;
    }
    match (
        stage_obj.get("adaptive_timestep").and_then(Value::as_object),
        solver_obj.get("adaptive_timestep").and_then(Value::as_object),
    ) {
        (Some(sa), Some(ga)) => {
            let s_mode = sa
                .get("tolerance_mode")
                .and_then(Value::as_str)
                .unwrap_or("advanced")
                .trim();
            let g_mode = ga
                .get("tolerance_mode")
                .and_then(Value::as_str)
                .unwrap_or("advanced")
                .trim();
            if s_mode != g_mode {
                return false;
            }
            [
                "atol",
                "rtol",
                "dt_initial",
                "dt_min",
                "dt_max",
                "safety",
                "growth_limit",
                "shrink_limit",
                "max_spin_rotation",
                "norm_tolerance",
            ]
            .iter()
            .all(|key| {
                approx_opt_f64_eq(
                    override_opt_f64(sa.get(*key)),
                    override_opt_f64(ga.get(*key)),
                    false,
                )
            })
        }
        (Some(sa), None) => {
            let Some(g_max_err) = override_opt_f64(solver_obj.get("max_err")) else {
                return false;
            };
            let s_mode = sa
                .get("tolerance_mode")
                .and_then(Value::as_str)
                .unwrap_or("advanced")
                .trim();
            let s_dt_min = override_opt_f64(sa.get("dt_min"));
            let g_dt_min = override_opt_f64(solver_obj.get("dt_min"));
            let dt_min_ok = match g_dt_min {
                None => s_dt_min.is_none() || approx_opt_f64_eq(s_dt_min, Some(1e-15), false),
                Some(g) => approx_opt_f64_eq(s_dt_min, Some(g), false),
            };
            s_mode == "max_error"
                && approx_opt_f64_eq(override_opt_f64(sa.get("atol")), Some(g_max_err), false)
                && approx_opt_f64_eq(override_opt_f64(sa.get("rtol")), None, true)
                && approx_opt_f64_eq(
                    override_opt_f64(sa.get("dt_initial")),
                    override_opt_f64(solver_obj.get("dt_initial")),
                    false,
                )
                && dt_min_ok
                && approx_opt_f64_eq(
                    override_opt_f64(sa.get("dt_max")),
                    override_opt_f64(solver_obj.get("dt_max")),
                    false,
                )
        }
        (None, None) => override_opt_f64(solver_obj.get("max_err")).is_none(),
        (None, Some(_)) => false,
    }
}

fn approx_opt_f64_eq(a: Option<f64>, b: Option<f64>, treat_zero_as_none: bool) -> bool {
    let normalize = |value: Option<f64>| {
        if treat_zero_as_none && value.is_some_and(|v| v == 0.0) {
            None
        } else {
            value
        }
    };
    match (normalize(a), normalize(b)) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            if !x.is_finite() || !y.is_finite() {
                false
            } else if x == y {
                true
            } else {
                let scale = x.abs().max(y.abs()).max(1e-30);
                (x - y).abs() <= 1e-9 * scale
            }
        }
        _ => false,
    }
}

fn approx_opt_vec3_eq(a: Option<[f64; 3]>, b: Option<[f64; 3]>) -> bool {
    let normalize = |value: Option<[f64; 3]>| match value {
        Some([x, y, z]) if x == 0.0 && y == 0.0 && z == 0.0 => None,
        other => other,
    };
    match (normalize(a), normalize(b)) {
        (None, None) => true,
        (Some(lhs), Some(rhs)) => lhs
            .iter()
            .zip(rhs.iter())
            .all(|(x, y)| approx_opt_f64_eq(Some(*x), Some(*y), false)),
        _ => false,
    }
}

fn solver_text_value_preserved(before: &str, after: &str) -> bool {
    let b = before.trim();
    let a = after.trim();
    if b == a {
        return true;
    }
    match (b.parse::<f64>(), a.parse::<f64>()) {
        (Ok(lhs), Ok(rhs)) if lhs.is_finite() && rhs.is_finite() => {
            if lhs == rhs {
                true
            } else {
                let scale = lhs.abs().max(rhs.abs()).max(1e-30);
                (lhs - rhs).abs() <= 1e-9 * scale
            }
        }
        _ => false,
    }
}

fn stage_f64_text(value: &fullmag_authoring::SceneStageF64) -> Option<String> {
    match value {
        fullmag_authoring::SceneStageF64::Number(v) => Some(v.to_string()),
        fullmag_authoring::SceneStageF64::LegacyText(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
    }
}

fn json_scalar_as_text(value: &Value) -> Option<String> {
    match value {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        _ => None,
    }
}

fn normalize_solver_integrator(value: &str) -> &str {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        "auto"
    } else {
        trimmed
    }
}

fn verify_non_overridden_solver_preserved(
    before: &fullmag_authoring::ScriptBuilderSolverState,
    after: &fullmag_authoring::ScriptBuilderSolverState,
    has_relax_stage: bool,
    explicit_overrides: &Value,
) -> Result<(), ApiError> {
    let explicit_solver_value = explicit_overrides
        .as_object()
        .and_then(|map| map.get("solver"));
    if let Some(val) = explicit_solver_value {
        if !val.is_object() {
            return Err(ApiError::with_status_and_code(
                axum::http::StatusCode::BAD_REQUEST,
                "invalid_script_override",
                "explicit script override 'solver' must be a JSON object and cannot be null",
            ));
        }
    }
    let explicit_solver = explicit_solver_value.and_then(Value::as_object);
    let solver_key_present = |key: &str| explicit_solver.is_some_and(|map| map.contains_key(key));

    let switched_to_fixed = explicit_solver
        .is_some_and(|map| solver_value_is_active_scalar(map.get("fixed_timestep")));
    let switched_to_adaptive = explicit_solver
        .is_some_and(|map| map.get("adaptive_timestep").is_some_and(Value::is_object));
    let cleared_adaptive = explicit_solver
        .is_some_and(|map| map.get("adaptive_timestep").is_some_and(Value::is_null));
    let switched_to_convenience = explicit_solver.is_some_and(|map| {
        SOLVER_CONVENIENCE_TIMESTEP_KEYS
            .iter()
            .any(|key| solver_value_is_active_scalar(map.get(*key)))
    });

    if let Some(req_integrator) = explicit_solver
        .and_then(|map| map.get("integrator"))
        .and_then(Value::as_str)
    {
        if !normalize_solver_integrator(req_integrator)
            .eq_ignore_ascii_case(normalize_solver_integrator(&after.integrator))
        {
            return Err(ApiError::conflict_with_code(
                "sync_override_reverted_scene_field",
                format!(
                    "partial script sync did not apply requested study.solver.integrator ('{req_integrator}' -> '{}')",
                    after.integrator
                ),
            ));
        }
    } else if !solver_key_present("integrator")
        && !normalize_solver_integrator(&before.integrator)
            .eq_ignore_ascii_case(normalize_solver_integrator(&after.integrator))
    {
        return Err(ApiError::conflict_with_code(
            "sync_override_reverted_scene_field",
            format!(
                "partial script sync reverted committed study.solver.integrator ('{}' -> '{}')",
                before.integrator, after.integrator
            ),
        ));
    }

    if !solver_key_present("demag_interval_s")
        && !solver_text_value_preserved(&before.demag_interval_s, &after.demag_interval_s)
    {
        return Err(ApiError::conflict_with_code(
            "sync_override_reverted_scene_field",
            format!(
                "partial script sync reverted committed study.solver.demag_interval_s ('{}' -> '{}')",
                before.demag_interval_s, after.demag_interval_s
            ),
        ));
    }

    if !solver_key_present("gamma")
        && !solver_text_value_preserved(&before.gamma, &after.gamma)
    {
        return Err(ApiError::conflict_with_code(
            "sync_override_reverted_scene_field",
            format!(
                "partial script sync reverted committed study.solver.gamma ('{}' -> '{}')",
                before.gamma, after.gamma
            ),
        ));
    }

    if switched_to_fixed {
        if let Some(req_dt) = explicit_solver
            .and_then(|map| map.get("fixed_timestep"))
            .and_then(json_scalar_as_text)
        {
            if !solver_text_value_preserved(&req_dt, &after.fixed_timestep)
                || after.adaptive_timestep.is_some()
            {
                return Err(ApiError::conflict_with_code(
                    "sync_override_reverted_scene_field",
                    format!(
                        "partial script sync did not apply requested study.solver.fixed_timestep ('{req_dt}' -> '{}')",
                        after.fixed_timestep
                    ),
                ));
            }
        }
    } else if !switched_to_adaptive
        && !switched_to_convenience
        && !solver_key_present("fixed_timestep")
        && !solver_text_value_preserved(&before.fixed_timestep, &after.fixed_timestep)
    {
        return Err(ApiError::conflict_with_code(
            "sync_override_reverted_scene_field",
            format!(
                "partial script sync reverted committed study.solver.fixed_timestep ('{}' -> '{}')",
                before.fixed_timestep, after.fixed_timestep
            ),
        ));
    }

    if !switched_to_fixed && !switched_to_adaptive {
        let before_was_max_error_obj = before
            .adaptive_timestep
            .as_ref()
            .is_some_and(|adapt| adapt.tolerance_mode.trim() == "max_error");
        for (field, b_val, a_val) in [
            ("dt_initial", &before.dt_initial, &after.dt_initial),
            ("dt_min", &before.dt_min, &after.dt_min),
            ("dt_max", &before.dt_max, &after.dt_max),
            ("max_err", &before.max_err, &after.max_err),
        ] {
            if let Some(req_val) = explicit_solver
                .and_then(|map| map.get(field))
                .and_then(json_scalar_as_text)
            {
                if !solver_text_value_preserved(&req_val, a_val) {
                    return Err(ApiError::conflict_with_code(
                        "sync_override_reverted_scene_field",
                        format!(
                            "partial script sync did not apply requested study.solver.{field} ('{req_val}' -> '{a_val}')"
                        ),
                    ));
                }
            } else if !solver_key_present(field)
                && !(before_was_max_error_obj && after.adaptive_timestep.is_none())
                && !solver_text_value_preserved(b_val, a_val)
            {
                return Err(ApiError::conflict_with_code(
                    "sync_override_reverted_scene_field",
                    format!(
                        "partial script sync reverted committed study.solver.{field} ('{b_val}' -> '{a_val}')"
                    ),
                ));
            }
        }
    }

    if !switched_to_fixed && !switched_to_convenience && !cleared_adaptive {
        let explicit_adapt = explicit_solver
            .and_then(|map| map.get("adaptive_timestep"))
            .and_then(Value::as_object);
        let adapt_key_present =
            |key: &str| explicit_adapt.is_some_and(|map| map.contains_key(key));
        let explicit_requested_max_error = explicit_adapt
            .and_then(|map| map.get("tolerance_mode"))
            .and_then(Value::as_str)
            == Some("max_error");
        let switched_to_max_error = explicit_requested_max_error
            || (!adapt_key_present("tolerance_mode")
                && before
                    .adaptive_timestep
                    .as_ref()
                    .is_some_and(|b| b.tolerance_mode.trim() == "max_error"));
        match (
            before.adaptive_timestep.as_ref(),
            after.adaptive_timestep.as_ref(),
        ) {
            (Some(b_adapt), Some(a_adapt)) => {
                if switched_to_max_error && a_adapt.tolerance_mode.trim() != "max_error" {
                    return Err(ApiError::conflict_with_code(
                        "sync_override_reverted_scene_field",
                        format!(
                            "partial script sync reverted requested study.solver.adaptive_timestep.tolerance_mode ('max_error' -> '{}')",
                            a_adapt.tolerance_mode
                        ),
                    ));
                }
                if let Some(req_mode) = explicit_adapt
                    .and_then(|map| map.get("tolerance_mode"))
                    .and_then(Value::as_str)
                {
                    if a_adapt.tolerance_mode.trim() != req_mode.trim() {
                        return Err(ApiError::conflict_with_code(
                            "sync_override_reverted_scene_field",
                            format!(
                                "partial script sync did not apply requested study.solver.adaptive_timestep.tolerance_mode ('{req_mode}' -> '{}')",
                                a_adapt.tolerance_mode
                            ),
                        ));
                    }
                } else if !adapt_key_present("tolerance_mode")
                    && b_adapt.tolerance_mode.trim() != a_adapt.tolerance_mode.trim()
                {
                    return Err(ApiError::conflict_with_code(
                        "sync_override_reverted_scene_field",
                        format!(
                            "partial script sync reverted committed study.solver.adaptive_timestep.tolerance_mode ('{}' -> '{}')",
                            b_adapt.tolerance_mode, a_adapt.tolerance_mode
                        ),
                    ));
                }
                let adapt_fields: [(&str, &str, &str, bool); 10] = [
                    ("atol", &b_adapt.atol, &a_adapt.atol, false),
                    ("rtol", &b_adapt.rtol, &a_adapt.rtol, true),
                    ("dt_initial", &b_adapt.dt_initial, &a_adapt.dt_initial, false),
                    ("dt_min", &b_adapt.dt_min, &a_adapt.dt_min, false),
                    ("dt_max", &b_adapt.dt_max, &a_adapt.dt_max, false),
                    ("safety", &b_adapt.safety, &a_adapt.safety, true),
                    ("growth_limit", &b_adapt.growth_limit, &a_adapt.growth_limit, true),
                    ("shrink_limit", &b_adapt.shrink_limit, &a_adapt.shrink_limit, true),
                    (
                        "max_spin_rotation",
                        &b_adapt.max_spin_rotation,
                        &a_adapt.max_spin_rotation,
                        true,
                    ),
                    (
                        "norm_tolerance",
                        &b_adapt.norm_tolerance,
                        &a_adapt.norm_tolerance,
                        true,
                    ),
                ];
                for (field, b_val, a_val, advanced_only) in adapt_fields {
                    if switched_to_max_error && advanced_only {
                        continue;
                    }
                    if let Some(req_val) = explicit_adapt
                        .and_then(|map| map.get(field))
                        .and_then(json_scalar_as_text)
                    {
                        if !solver_text_value_preserved(&req_val, a_val) {
                            return Err(ApiError::conflict_with_code(
                                "sync_override_reverted_scene_field",
                                format!(
                                    "partial script sync did not apply requested study.solver.adaptive_timestep.{field} ('{req_val}' -> '{a_val}')"
                                ),
                            ));
                        }
                    } else if !adapt_key_present(field) && !solver_text_value_preserved(b_val, a_val) {
                        return Err(ApiError::conflict_with_code(
                            "sync_override_reverted_scene_field",
                            format!(
                                "partial script sync reverted committed study.solver.adaptive_timestep.{field} ('{b_val}' -> '{a_val}')"
                            ),
                        ));
                    }
                }
            }
            (Some(b_adapt), None) if switched_to_max_error => {
                // Canonical `max_error` lowering writes `max_err=<atol>` (and optional
                // `dt_initial`/`dt_min`/`dt_max`) without an `fm.AdaptiveTimestep(...)`
                // call, so re-export lowers it to top-level `study.solver.max_err` with
                // `adaptive_timestep: None`. Verify that the requested `atol` and all
                // requested/preserved `dt_*` controls were faithfully applied!
                let expected_max_err = explicit_adapt
                    .and_then(|map| map.get("atol").or_else(|| map.get("max_err")))
                    .and_then(json_scalar_as_text)
                    .unwrap_or_else(|| b_adapt.atol.clone());
                if !solver_text_value_preserved(&expected_max_err, &after.max_err) {
                    return Err(ApiError::conflict_with_code(
                        "sync_override_reverted_scene_field",
                        format!(
                            "partial script sync max_error lowering did not preserve requested max_err ('{expected_max_err}' -> '{}')",
                            after.max_err
                        ),
                    ));
                }
                for (field, b_val, a_val) in [
                    ("dt_initial", &b_adapt.dt_initial, &after.dt_initial),
                    ("dt_min", &b_adapt.dt_min, &after.dt_min),
                    ("dt_max", &b_adapt.dt_max, &after.dt_max),
                ] {
                    if let Some(req_val) = explicit_adapt
                        .and_then(|map| map.get(field))
                        .and_then(json_scalar_as_text)
                    {
                        if !solver_text_value_preserved(&req_val, a_val) {
                            return Err(ApiError::conflict_with_code(
                                "sync_override_reverted_scene_field",
                                format!(
                                    "partial script sync max_error lowering did not apply requested study.solver.adaptive_timestep.{field} ('{req_val}' -> '{a_val}')"
                                ),
                            ));
                        }
                        continue;
                    }
                    if adapt_key_present(field) {
                        continue;
                    }
                    if field == "dt_min"
                        && b_val.trim().is_empty()
                        && solver_text_value_preserved("1e-15", a_val)
                    {
                        continue;
                    }
                    if !solver_text_value_preserved(b_val, a_val) {
                        return Err(ApiError::conflict_with_code(
                            "sync_override_reverted_scene_field",
                            format!(
                                "partial script sync max_error lowering reverted committed study.solver.adaptive_timestep.{field} ('{b_val}' -> '{a_val}')"
                            ),
                        ));
                    }
                }
            }
            (Some(_), None) => {
                return Err(ApiError::conflict_with_code(
                    "sync_override_reverted_scene_field",
                    "partial script sync dropped committed study.solver.adaptive_timestep",
                ));
            }
            (None, None) if switched_to_max_error => {
                if let Some(expected_max_err) = explicit_adapt
                    .and_then(|map| map.get("atol").or_else(|| map.get("max_err")))
                    .and_then(json_scalar_as_text)
                {
                    if !solver_text_value_preserved(&expected_max_err, &after.max_err) {
                        return Err(ApiError::conflict_with_code(
                            "sync_override_reverted_scene_field",
                            format!(
                                "partial script sync max_error lowering did not preserve requested max_err ('{expected_max_err}' -> '{}')",
                                after.max_err
                            ),
                        ));
                    }
                }
            }
            (None, Some(a_adapt)) if explicit_adapt.is_some() => {
                if switched_to_max_error && a_adapt.tolerance_mode.trim() != "max_error" {
                    return Err(ApiError::conflict_with_code(
                        "sync_override_reverted_scene_field",
                        format!(
                            "partial script sync reverted requested study.solver.adaptive_timestep.tolerance_mode ('max_error' -> '{}')",
                            a_adapt.tolerance_mode
                        ),
                    ));
                }
                for (field, a_val) in [
                    ("atol", &a_adapt.atol),
                    ("rtol", &a_adapt.rtol),
                    ("dt_initial", &a_adapt.dt_initial),
                    ("dt_min", &a_adapt.dt_min),
                    ("dt_max", &a_adapt.dt_max),
                ] {
                    if let Some(req_val) = explicit_adapt
                        .and_then(|map| map.get(field))
                        .and_then(json_scalar_as_text)
                    {
                        if !solver_text_value_preserved(&req_val, a_val) {
                            return Err(ApiError::conflict_with_code(
                                "sync_override_reverted_scene_field",
                                format!(
                                    "partial script sync did not apply requested study.solver.adaptive_timestep.{field} ('{req_val}' -> '{a_val}')"
                                ),
                            ));
                        }
                    }
                }
            }
            (None, Some(_)) if explicit_adapt.is_none() => {
                return Err(ApiError::conflict_with_code(
                    "sync_override_reverted_scene_field",
                    "partial script sync unexpectedly introduced study.solver.adaptive_timestep",
                ));
            }
            _ => {}
        }
    }

    if has_relax_stage {
        let explicit_relax_val = explicit_solver.and_then(|map| {
            map.get("relax").or_else(|| map.get("relaxation"))
        });
        if !matches!(explicit_relax_val, Some(Value::Null)) {
            let explicit_relax = explicit_relax_val.and_then(Value::as_object);
            let relax_key_present =
                |key: &str| explicit_relax.is_some_and(|map| map.contains_key(key));
            for (field, b_val, a_val) in [
                ("algorithm", &before.relax_algorithm, &after.relax_algorithm),
                (
                    "torque_tolerance",
                    &before.torque_tolerance,
                    &after.torque_tolerance,
                ),
                (
                    "energy_tolerance",
                    &before.energy_tolerance,
                    &after.energy_tolerance,
                ),
                ("max_steps", &before.max_relax_steps, &after.max_relax_steps),
            ] {
                if !relax_key_present(field) && !solver_text_value_preserved(b_val, a_val) {
                    return Err(ApiError::conflict_with_code(
                        "sync_override_reverted_scene_field",
                        format!(
                            "partial script sync reverted committed study.solver.relax.{field} ('{b_val}' -> '{a_val}')"
                        ),
                    ));
                }
            }
        }
    }

    Ok(())
}

/// Fail-closed verification that a partial `POST /model/syncs` with explicit
/// `overrides` did not silently revert committed live scene edits on domains
/// that were NOT included in `explicit_overrides`.
fn verify_non_overridden_scene_fields_preserved(
    existing: &SceneDocument,
    lowered: &SceneDocument,
    explicit_overrides: &Value,
) -> Result<(), ApiError> {
    if !overrides_has_key(explicit_overrides, "geometries")
        && !overrides_has_key(explicit_overrides, "materials")
        && !overrides_has_key(explicit_overrides, "material_assets")
    {
        for existing_mat in &existing.materials {
            let Some(lowered_mat) = lowered.materials.iter().find(|m| m.id == existing_mat.id)
            else {
                return Err(ApiError::conflict_with_code(
                    "sync_override_reverted_scene_field",
                    format!(
                        "partial script sync dropped committed material '{}'",
                        existing_mat.id
                    ),
                ));
            };
            let ep = &existing_mat.properties;
            let lp = &lowered_mat.properties;
            let checks: [(&str, Option<f64>, Option<f64>, bool); 10] = [
                ("Ms", ep.ms, lp.ms, false),
                ("Aex", ep.aex, lp.aex, false),
                ("alpha", ep.alpha, lp.alpha, false),
                ("Dind", ep.dind, lp.dind, true),
                ("Dbulk", ep.dbulk, lp.dbulk, true),
                ("Ku1", ep.ku1, lp.ku1, true),
                ("Ku2", ep.ku2, lp.ku2, true),
                ("Kc1", ep.kc1, lp.kc1, true),
                ("Kc2", ep.kc2, lp.kc2, true),
                ("Kc3", ep.kc3, lp.kc3, true),
            ];
            for (field, before, after, zero_eq_none) in checks {
                if !approx_opt_f64_eq(before, after, zero_eq_none) {
                    return Err(ApiError::conflict_with_code(
                        "sync_override_reverted_scene_field",
                        format!(
                            "partial script sync reverted committed material '{}' field '{}' ({:?} -> {:?})",
                            existing_mat.id, field, before, after
                        ),
                    ));
                }
            }
        }
    }

    if !overrides_has_key(explicit_overrides, "pbc") {
        let existing_pbc = existing.study.pbc.as_ref().and_then(|v| v.as_ref());
        let lowered_pbc = lowered.study.pbc.as_ref().and_then(|v| v.as_ref());
        if existing_pbc != lowered_pbc {
            return Err(ApiError::conflict_with_code(
                "sync_override_reverted_scene_field",
                "partial script sync reverted committed study.pbc",
            ));
        }
    }

    if !overrides_has_key(explicit_overrides, "exchange_enabled")
        && existing.study.exchange_enabled != lowered.study.exchange_enabled
    {
        return Err(ApiError::conflict_with_code(
            "sync_override_reverted_scene_field",
            "partial script sync reverted committed study.exchange_enabled",
        ));
    }

    if !overrides_has_key(explicit_overrides, "demag_enabled")
        && existing.study.demag_enabled != lowered.study.demag_enabled
    {
        return Err(ApiError::conflict_with_code(
            "sync_override_reverted_scene_field",
            "partial script sync reverted committed study.demag_enabled",
        ));
    }

    if !overrides_has_key(explicit_overrides, "external_field")
        && !approx_opt_vec3_eq(existing.study.external_field, lowered.study.external_field)
    {
        return Err(ApiError::conflict_with_code(
            "sync_override_reverted_scene_field",
            "partial script sync reverted committed study.external_field",
        ));
    }

    if !overrides_has_key(explicit_overrides, "thermal_noise") {
        let existing_thermal = existing.study.thermal_noise.as_ref().and_then(|v| v.as_ref());
        let lowered_thermal = lowered.study.thermal_noise.as_ref().and_then(|v| v.as_ref());
        if existing_thermal != lowered_thermal {
            return Err(ApiError::conflict_with_code(
                "sync_override_reverted_scene_field",
                "partial script sync reverted committed study.thermal_noise",
            ));
        }
    }

    if !overrides_has_key(explicit_overrides, "dynamics") {
        let existing_dynamics = existing.study.dynamics.as_ref().and_then(|v| v.as_ref());
        let lowered_dynamics = lowered.study.dynamics.as_ref().and_then(|v| v.as_ref());
        if existing_dynamics != lowered_dynamics {
            return Err(ApiError::conflict_with_code(
                "sync_override_reverted_scene_field",
                "partial script sync reverted committed study.dynamics",
            ));
        }
    }

    if !overrides_has_key(explicit_overrides, "thermodynamics") {
        let existing_thermo = existing.study.thermodynamics.as_ref().and_then(|v| v.as_ref());
        let lowered_thermo = lowered.study.thermodynamics.as_ref().and_then(|v| v.as_ref());
        if existing_thermo != lowered_thermo {
            return Err(ApiError::conflict_with_code(
                "sync_override_reverted_scene_field",
                "partial script sync reverted committed study.thermodynamics",
            ));
        }
    }

    if !overrides_has_key(explicit_overrides, "geometries")
        && !overrides_has_key(explicit_overrides, "objects")
        && !overrides_has_key(explicit_overrides, "scene_object_notes")
    {
        for existing_obj in &existing.objects {
            if let Some(lowered_obj) = lowered.objects.iter().find(|o| o.id == existing_obj.id) {
                if lowered_obj.notes != existing_obj.notes {
                    return Err(ApiError::conflict_with_code(
                        "sync_override_reverted_scene_field",
                        format!(
                            "partial script sync reverted committed notes on object '{}'",
                            existing_obj.id
                        ),
                    ));
                }
            }
        }
    }

    let has_relax_stage = existing
        .study
        .stages
        .iter()
        .any(|stage| stage.kind.eq_ignore_ascii_case("relax"));
    verify_non_overridden_solver_preserved(
        &existing.study.solver,
        &lowered.study.solver,
        has_relax_stage,
        explicit_overrides,
    )?;
    verify_non_overridden_stages_preserved(existing, lowered, explicit_overrides)?;

    Ok(())
}

fn stable_stage_key(stage: &fullmag_authoring::SceneStudyStageState) -> Option<&str> {
    for key in ["id", "stage_id", "name"] {
        if let Some(val) = stage
            .extra
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(val);
        }
    }
    None
}

pub(crate) fn stage_matches_global_solver(
    stage: &fullmag_authoring::SceneStudyStageState,
    solver: &fullmag_authoring::ScriptBuilderSolverState,
) -> bool {
    if !normalize_solver_integrator(&stage.integrator)
        .eq_ignore_ascii_case(normalize_solver_integrator(&solver.integrator))
    {
        return false;
    }
    let stage_dt = stage_f64_text(&stage.fixed_timestep).unwrap_or_default();
    if !solver_text_value_preserved(&stage_dt, &solver.fixed_timestep) {
        return false;
    }
    match (
        stage.adaptive_timestep.as_ref(),
        solver.adaptive_timestep.as_ref(),
    ) {
        (Some(sa), Some(ga)) => {
            sa.tolerance_mode.trim() == ga.tolerance_mode.trim()
                && solver_text_value_preserved(
                    &stage_f64_text(&sa.atol).unwrap_or_default(),
                    &ga.atol,
                )
                && solver_text_value_preserved(
                    &stage_f64_text(&sa.rtol).unwrap_or_default(),
                    &ga.rtol,
                )
                && solver_text_value_preserved(
                    &stage_f64_text(&sa.dt_initial).unwrap_or_default(),
                    &ga.dt_initial,
                )
                && solver_text_value_preserved(
                    &stage_f64_text(&sa.dt_min).unwrap_or_default(),
                    &ga.dt_min,
                )
                && solver_text_value_preserved(
                    &stage_f64_text(&sa.dt_max).unwrap_or_default(),
                    &ga.dt_max,
                )
                && solver_text_value_preserved(
                    &stage_f64_text(&sa.safety).unwrap_or_default(),
                    &ga.safety,
                )
                && solver_text_value_preserved(
                    &stage_f64_text(&sa.growth_limit).unwrap_or_default(),
                    &ga.growth_limit,
                )
                && solver_text_value_preserved(
                    &stage_f64_text(&sa.shrink_limit).unwrap_or_default(),
                    &ga.shrink_limit,
                )
                && solver_text_value_preserved(
                    &stage_f64_text(&sa.max_spin_rotation).unwrap_or_default(),
                    &ga.max_spin_rotation,
                )
                && solver_text_value_preserved(
                    &stage_f64_text(&sa.norm_tolerance).unwrap_or_default(),
                    &ga.norm_tolerance,
                )
        }
        (Some(sa), None) if !solver.max_err.trim().is_empty() => {
            let s_rtol = stage_f64_text(&sa.rtol).unwrap_or_default();
            let s_dt_min = stage_f64_text(&sa.dt_min).unwrap_or_default();
            let dt_min_ok = if solver.dt_min.trim().is_empty() {
                s_dt_min.trim().is_empty() || solver_text_value_preserved(&s_dt_min, "1e-15")
            } else {
                solver_text_value_preserved(&s_dt_min, &solver.dt_min)
            };
            sa.tolerance_mode.trim() == "max_error"
                && solver_text_value_preserved(
                    &stage_f64_text(&sa.atol).unwrap_or_default(),
                    &solver.max_err,
                )
                && (s_rtol.trim().is_empty() || solver_text_value_preserved(&s_rtol, "0"))
                && solver_text_value_preserved(
                    &stage_f64_text(&sa.dt_initial).unwrap_or_default(),
                    &solver.dt_initial,
                )
                && dt_min_ok
                && solver_text_value_preserved(
                    &stage_f64_text(&sa.dt_max).unwrap_or_default(),
                    &solver.dt_max,
                )
        }
        (None, None) => solver.max_err.trim().is_empty(),
        _ => false,
    }
}

pub(crate) fn sync_inheriting_stage_from_global_solver(
    stage: &mut fullmag_authoring::SceneStudyStageState,
    solver: &fullmag_authoring::ScriptBuilderSolverState,
) {
    let text_to_stage_f64 = |raw: &str| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            fullmag_authoring::SceneStageF64::default()
        } else if let Ok(v) = trimmed.parse::<f64>() {
            fullmag_authoring::SceneStageF64::Number(v)
        } else {
            fullmag_authoring::SceneStageF64::LegacyText(trimmed.to_string())
        }
    };
    stage.integrator = solver.integrator.clone();
    stage.fixed_timestep = text_to_stage_f64(&solver.fixed_timestep);
    stage.adaptive_timestep = if let Some(ga) = solver.adaptive_timestep.as_ref() {
        Some(fullmag_authoring::SceneStageAdaptiveTimestepState {
            tolerance_mode: ga.tolerance_mode.clone(),
            atol: text_to_stage_f64(&ga.atol),
            rtol: text_to_stage_f64(&ga.rtol),
            dt_initial: text_to_stage_f64(&ga.dt_initial),
            dt_min: text_to_stage_f64(&ga.dt_min),
            dt_max: text_to_stage_f64(&ga.dt_max),
            safety: text_to_stage_f64(&ga.safety),
            growth_limit: text_to_stage_f64(&ga.growth_limit),
            shrink_limit: text_to_stage_f64(&ga.shrink_limit),
            max_spin_rotation: text_to_stage_f64(&ga.max_spin_rotation),
            norm_tolerance: text_to_stage_f64(&ga.norm_tolerance),
        })
    } else if !solver.max_err.trim().is_empty() {
        Some(fullmag_authoring::SceneStageAdaptiveTimestepState {
            tolerance_mode: "max_error".to_string(),
            atol: text_to_stage_f64(&solver.max_err),
            rtol: fullmag_authoring::SceneStageF64::Number(0.0),
            dt_initial: text_to_stage_f64(&solver.dt_initial),
            dt_min: if solver.dt_min.trim().is_empty() {
                fullmag_authoring::SceneStageF64::Number(1e-15)
            } else {
                text_to_stage_f64(&solver.dt_min)
            },
            dt_max: text_to_stage_f64(&solver.dt_max),
            safety: fullmag_authoring::SceneStageF64::Number(0.9),
            growth_limit: fullmag_authoring::SceneStageF64::Number(2.0),
            shrink_limit: fullmag_authoring::SceneStageF64::Number(0.2),
            max_spin_rotation: fullmag_authoring::SceneStageF64::default(),
            norm_tolerance: fullmag_authoring::SceneStageF64::default(),
        })
    } else {
        None
    };
}

fn verify_non_overridden_stages_preserved(
    existing: &SceneDocument,
    lowered: &SceneDocument,
    explicit_overrides: &Value,
) -> Result<(), ApiError> {
    if overrides_has_key(explicit_overrides, "stages")
        || overrides_has_key(explicit_overrides, "study_pipeline")
        || existing.study.stages.is_empty()
    {
        return Ok(());
    }
    let explicit_solver = explicit_overrides
        .as_object()
        .and_then(|map| map.get("solver"))
        .and_then(Value::as_object);
    let is_revision_only_sync = explicit_overrides
        .as_object()
        .is_none_or(|map| map.is_empty());
    let switched_to_fixed = explicit_solver
        .is_some_and(|map| solver_value_is_active_scalar(map.get("fixed_timestep")));

    for (idx, before_stage) in existing.study.stages.iter().enumerate() {
        let after_stage = if let Some(stage_key) = stable_stage_key(before_stage) {
            let mut matches = lowered
                .study
                .stages
                .iter()
                .filter(|candidate| stable_stage_key(candidate) == Some(stage_key));
            let first = matches.next();
            if matches.next().is_none() {
                first
            } else {
                lowered.study.stages.get(idx)
            }
        } else {
            lowered
                .study
                .stages
                .get(idx)
                .filter(|candidate| candidate.kind.eq_ignore_ascii_case(&before_stage.kind))
        };
        let Some(after_stage) = after_stage else {
            return Err(ApiError::conflict_with_code(
                "sync_override_reverted_scene_field",
                format!(
                    "partial script sync dropped committed study.stages[{idx}] ('{}')",
                    before_stage.kind
                ),
            ));
        };

        let is_run_stage = before_stage.kind.eq_ignore_ascii_case("run");
        if explicit_solver.is_some()
            && is_run_stage
            && stage_matches_global_solver(before_stage, &existing.study.solver)
        {
            // Inheriting `add_run` stage MUST reflect the updated global solver
            // instead of reverting or staying pinned to the stale pre-sync solver.
            if !stage_matches_global_solver(after_stage, &lowered.study.solver) {
                return Err(ApiError::conflict_with_code(
                    "sync_override_reverted_scene_field",
                    format!(
                        "partial script sync inheriting study.stages[{idx}] did not follow updated global study.solver"
                    ),
                ));
            }
            continue;
        }
        if is_revision_only_sync
            && is_run_stage
            && stage_matches_global_solver(before_stage, &existing.study.solver)
            && stage_matches_global_solver(after_stage, &lowered.study.solver)
        {
            // On revision-only Inspector sync (no explicit overrides), an
            // inheriting `add_run` stage matching the already-verified
            // `lowered.study.solver` is expected and valid.
            continue;
        }

        // Non-inheriting stages (explicit stage-local `add_run` overrides and
        // `add_relax` stages) and stages under unrelated overrides MUST keep
        // their committed integrator, fixed_timestep, and adaptive_timestep
        // verbatim even when global `study.solver` changes.
        if !before_stage.integrator.trim().is_empty() {
            let effective_after = if after_stage.integrator.trim().is_empty() {
                lowered.study.solver.integrator.as_str()
            } else {
                after_stage.integrator.as_str()
            };
            if !normalize_solver_integrator(&before_stage.integrator)
                .eq_ignore_ascii_case(normalize_solver_integrator(effective_after))
            {
                return Err(ApiError::conflict_with_code(
                    "sync_override_reverted_scene_field",
                    format!(
                        "partial script sync reverted committed study.stages[{idx}].integrator ('{}' -> '{}')",
                        before_stage.integrator, effective_after
                    ),
                ));
            }
        }

        if let Some(before_dt) = stage_f64_text(&before_stage.fixed_timestep) {
            let effective_after_dt = stage_f64_text(&after_stage.fixed_timestep).or_else(|| {
                (!lowered.study.solver.fixed_timestep.trim().is_empty())
                    .then(|| lowered.study.solver.fixed_timestep.clone())
            });
            if !effective_after_dt
                .as_deref()
                .is_some_and(|after_dt| solver_text_value_preserved(&before_dt, after_dt))
            {
                return Err(ApiError::conflict_with_code(
                    "sync_override_reverted_scene_field",
                    format!(
                        "partial script sync reverted committed study.stages[{idx}].fixed_timestep ('{before_dt}' -> '{}')",
                        effective_after_dt.as_deref().unwrap_or("")
                    ),
                ));
            }
        } else if existing.study.solver.fixed_timestep.trim().is_empty() && !switched_to_fixed {
            if let Some(unexpected_dt) = stage_f64_text(&after_stage.fixed_timestep) {
                return Err(ApiError::conflict_with_code(
                    "sync_override_reverted_scene_field",
                    format!(
                        "partial script sync unexpectedly introduced study.stages[{idx}].fixed_timestep ('{unexpected_dt}')"
                    ),
                ));
            }
        }

        if let Some(before_adapt) = before_stage.adaptive_timestep.as_ref() {
            let stage_adapt_fields = |a: &fullmag_authoring::SceneStageAdaptiveTimestepState| {
                [
                    ("tolerance_mode", a.tolerance_mode.clone()),
                    ("atol", stage_f64_text(&a.atol).unwrap_or_default()),
                    ("rtol", stage_f64_text(&a.rtol).unwrap_or_default()),
                    (
                        "dt_initial",
                        stage_f64_text(&a.dt_initial).unwrap_or_default(),
                    ),
                    ("dt_min", stage_f64_text(&a.dt_min).unwrap_or_default()),
                    ("dt_max", stage_f64_text(&a.dt_max).unwrap_or_default()),
                    ("safety", stage_f64_text(&a.safety).unwrap_or_default()),
                    (
                        "growth_limit",
                        stage_f64_text(&a.growth_limit).unwrap_or_default(),
                    ),
                    (
                        "shrink_limit",
                        stage_f64_text(&a.shrink_limit).unwrap_or_default(),
                    ),
                    (
                        "max_spin_rotation",
                        stage_f64_text(&a.max_spin_rotation).unwrap_or_default(),
                    ),
                    (
                        "norm_tolerance",
                        stage_f64_text(&a.norm_tolerance).unwrap_or_default(),
                    ),
                ]
            };
            let before_fields = stage_adapt_fields(before_adapt);
            let after_fields = after_stage
                .adaptive_timestep
                .as_ref()
                .map(stage_adapt_fields)
                .or_else(|| {
                    lowered.study.solver.adaptive_timestep.as_ref().map(|a| {
                        [
                            ("tolerance_mode", a.tolerance_mode.clone()),
                            ("atol", a.atol.clone()),
                            ("rtol", a.rtol.clone()),
                            ("dt_initial", a.dt_initial.clone()),
                            ("dt_min", a.dt_min.clone()),
                            ("dt_max", a.dt_max.clone()),
                            ("safety", a.safety.clone()),
                            ("growth_limit", a.growth_limit.clone()),
                            ("shrink_limit", a.shrink_limit.clone()),
                            ("max_spin_rotation", a.max_spin_rotation.clone()),
                            ("norm_tolerance", a.norm_tolerance.clone()),
                        ]
                    })
                });
            let Some(after_fields) = after_fields else {
                return Err(ApiError::conflict_with_code(
                    "sync_override_reverted_scene_field",
                    format!(
                        "partial script sync dropped committed study.stages[{idx}].adaptive_timestep"
                    ),
                ));
            };
            for ((field, b_val), (_, a_val)) in before_fields.iter().zip(after_fields.iter()) {
                if !b_val.trim().is_empty() && !solver_text_value_preserved(b_val, a_val) {
                    return Err(ApiError::conflict_with_code(
                        "sync_override_reverted_scene_field",
                        format!(
                            "partial script sync reverted committed study.stages[{idx}].adaptive_timestep.{field} ('{b_val}' -> '{a_val}')"
                        ),
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Preserve non-physics authoring metadata (`scene.id`, `editor`, `analysis`,
/// un-overridden `compute_resources`, per-object `notes`/`locked`/`tags`) and
/// unambiguous `material.id` / `magnetization_asset.id` identities from
/// `existing` onto a freshly lowered `SceneDocument` produced by
/// `POST /model/syncs` with explicit `overrides`.
fn preserve_existing_scene_identities_for_sync(
    existing: &SceneDocument,
    lowered: &mut SceneDocument,
    overrides: &Value,
) {
    if !existing.scene.id.trim().is_empty() {
        lowered.scene.id = existing.scene.id.clone();
    }
    if lowered.scene.name.trim().is_empty() && !existing.scene.name.trim().is_empty() {
        lowered.scene.name = existing.scene.name.clone();
    }
    lowered.editor = existing.editor.clone();
    lowered.analysis = existing.analysis.clone();
    let compute_resources_overridden = overrides_has_key(overrides, "compute_resources");
    if !compute_resources_overridden && lowered.study.compute_resources.is_none() {
        let mut inherited = existing.study.compute_resources.clone();
        if lowered.study.requested_device.eq_ignore_ascii_case("cpu") {
            if let Some(resources) = inherited.as_mut() {
                resources.gpu = None;
            }
        }
        lowered.study.compute_resources = inherited;
    }

    // Build stable `id` lookup first and unambiguous `name` lookup as fallback.
    let existing_by_id: std::collections::HashMap<&str, &fullmag_authoring::SceneObject> =
        existing
            .objects
            .iter()
            .map(|obj| (obj.id.as_str(), obj))
            .collect();
    let mut existing_by_name: std::collections::HashMap<&str, Option<&fullmag_authoring::SceneObject>> =
        std::collections::HashMap::new();
    for obj in &existing.objects {
        existing_by_name
            .entry(obj.name.as_str())
            .and_modify(|slot| *slot = None)
            .or_insert(Some(obj));
    }
    let mut lowered_name_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for obj in &lowered.objects {
        *lowered_name_counts.entry(obj.name.clone()).or_insert(0) += 1;
    }

    let notes_overridden = overrides_has_key(overrides, "scene_object_notes");

    // Collect unambiguous `material.id` / `magnetization_asset.id` renames
    // (`new_id -> old_id`) and preserve per-object authoring metadata.
    let mut mat_renames: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut mag_renames: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for new_obj in &mut lowered.objects {
        let old_obj = existing_by_id.get(new_obj.id.as_str()).copied().or_else(|| {
            if lowered_name_counts.get(new_obj.name.as_str()) == Some(&1) {
                existing_by_name
                    .get(new_obj.name.as_str())
                    .copied()
                    .flatten()
            } else {
                None
            }
        });
        let Some(old_obj) = old_obj else {
            continue;
        };
        if !notes_overridden && new_obj.notes.is_none() && old_obj.notes.is_some() {
            new_obj.notes = old_obj.notes.clone();
        }
        new_obj.locked = old_obj.locked;
        if new_obj.tags.is_empty() && !old_obj.tags.is_empty() {
            new_obj.tags = old_obj.tags.clone();
        }
        if new_obj.visualization_hint.is_empty() && !old_obj.visualization_hint.is_empty() {
            new_obj.visualization_hint = old_obj.visualization_hint.clone();
        }
        if !old_obj.material_ref.trim().is_empty()
            && !new_obj.material_ref.trim().is_empty()
            && old_obj.material_ref != new_obj.material_ref
            && !lowered
                .materials
                .iter()
                .any(|mat| mat.id == old_obj.material_ref)
        {
            mat_renames
                .entry(new_obj.material_ref.clone())
                .or_insert_with(|| old_obj.material_ref.clone());
        }
        if let (Some(old_mag), Some(new_mag)) = (
            old_obj.magnetization_ref.as_deref(),
            new_obj.magnetization_ref.as_deref(),
        ) {
            if !old_mag.trim().is_empty()
                && !new_mag.trim().is_empty()
                && old_mag != new_mag
                && !lowered
                    .magnetization_assets
                    .iter()
                    .any(|asset| asset.id == old_mag)
            {
                mag_renames
                    .entry(new_mag.to_string())
                    .or_insert_with(|| old_mag.to_string());
            }
        }
    }

    // Apply only 1-to-1 non-colliding renames.
    let mut used_mat_targets = std::collections::HashSet::new();
    mat_renames.retain(|_, target| used_mat_targets.insert(target.clone()));
    if !mat_renames.is_empty() {
        for mat in &mut lowered.materials {
            if let Some(target) = mat_renames.get(&mat.id) {
                mat.id = target.clone();
            }
        }
        for obj in &mut lowered.objects {
            if let Some(target) = mat_renames.get(&obj.material_ref) {
                obj.material_ref = target.clone();
            }
        }
    }

    let mut used_mag_targets = std::collections::HashSet::new();
    mag_renames.retain(|_, target| used_mag_targets.insert(target.clone()));
    if !mag_renames.is_empty() {
        for asset in &mut lowered.magnetization_assets {
            if let Some(target) = mag_renames.get(&asset.id) {
                asset.id = target.clone();
            }
        }
        for obj in &mut lowered.objects {
            if let Some(ref mut mag_ref) = obj.magnetization_ref {
                if let Some(target) = mag_renames.get(mag_ref.as_str()) {
                    *mag_ref = target.clone();
                }
            }
            for region_override in obj.region_overrides.values_mut() {
                if let Some(ref mut mag_ref) = region_override.magnetization_ref {
                    if let Some(target) = mag_renames.get(mag_ref.as_str()) {
                        *mag_ref = target.clone();
                    }
                }
            }
        }
    }
}

pub(crate) async fn sync_current_live_script_with_request(
    state: &Arc<AppState>,
    req: ScriptSyncRequest,
) -> Result<ScriptSyncResponse, ApiError> {
    sync_current_live_script_with_request_inner(state, req, None).await
}

pub(crate) async fn sync_current_live_script_with_request_under_transition_lock(
    state: &Arc<AppState>,
    req: ScriptSyncRequest,
    transition: &tokio::sync::MutexGuard<'_, ()>,
) -> Result<ScriptSyncResponse, ApiError> {
    sync_current_live_script_with_request_inner(state, req, Some(transition)).await
}

async fn sync_current_live_script_with_request_inner(
    state: &Arc<AppState>,
    req: ScriptSyncRequest,
    existing_transition: Option<&tokio::sync::MutexGuard<'_, ()>>,
) -> Result<ScriptSyncResponse, ApiError> {
    let workspace_root = state.current_workspace_root.clone();
    let request_context = crate::capture_current_live_read_context(state).await?;
    let (session_id, session_dir, script_path, scene_document, has_input_script, origin) = {
        let current = state.current_live_state.read().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        let session_id = snapshot.session.session_id.clone();
        let session_dir = crate::router_v2::handlers::fs::snapshot_session_dir(snapshot);
        let explicit_session_dir = crate::router_v2::handlers::fs::explicit_session_dir(snapshot);
        let authored_script_path = snapshot.session.script_path.trim();
        let has_input_script = !authored_script_path.is_empty();
        let script_path = if has_input_script {
            PathBuf::from(authored_script_path)
        } else if let Some(ref dir) = explicit_session_dir {
            dir.join(crate::session_files::INTERNAL_SESSION_META_DIR)
                .join("scene_document.py")
        } else {
            scratch_scene_script_path(&workspace_root, &session_id)
        };
        (
            session_id,
            session_dir,
            script_path,
            snapshot.scene_document.clone(),
            has_input_script,
            script_origin_for_session(
                &workspace_root,
                explicit_session_dir.as_deref(),
                authored_script_path,
            ),
        )
    };

    tracing::debug!(
        "RX <- frontend script sync {}",
        script_path.display()
    );
    let scene_revision = scene_document.as_ref().map(|document| document.revision);
    let expected_scene_sha256 = scene_document
        .as_ref()
        .map(canonical_scene_document_sha256)
        .transpose()?;
    ensure_expected_scene_revision(req.expected_scene_revision, scene_revision)?;
    let user_file = origin == SCRIPT_ORIGIN_USER_FILE;
    let managed_copy =
        user_file.then(|| managed_export_copy_path(&workspace_root, &session_id, &script_path));
    if !has_input_script && req.overrides.is_some() {
        return Err(ApiError::bad_request(
            "explicit script overrides require an existing input script",
        ));
    }
    let final_target_path = managed_copy
        .clone()
        .unwrap_or_else(|| script_path.clone());
    let target_dir = final_target_path
        .parent()
        .ok_or_else(|| ApiError::internal("canonical script target path has no parent directory"))?
        .to_path_buf();
    let temp_target_path = target_dir.join(format!(
        ".{}.fullmag-stage-{}.tmp",
        final_target_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("script.py"),
        uuid_v4_hex()
    ));
    let mut temp_cleanup = TempFileCleanup::new(temp_target_path.clone());

    let render_scene = scene_document.is_some()
        && matches!(origin, SCRIPT_ORIGIN_GENERATED | SCRIPT_ORIGIN_NONE)
        && req.overrides.is_none();
    let mut response = if has_input_script && !render_scene {
        if !script_path.is_file() {
            return Err(ApiError::bad_request(format!(
                "script path does not exist: {}",
                script_path.display()
            )));
        }
        if let Some(explicit_overrides) = req.overrides.as_ref() {
            validate_explicit_script_overrides(explicit_overrides)?;
        }
        let overrides = match (req.overrides.as_ref(), scene_document.as_ref()) {
            (Some(explicit_overrides), Some(existing_scene)) => {
                // Apply explicit partial overrides ON TOP of the current live
                // `SceneDocument` projection so committed live edits (e.g. a
                // prior `PATCH /model/materials/{id}` or object notes edit) are
                // preserved instead of reverted back to the older on-disk script.
                let base_overrides = scene_document_overrides(existing_scene)?;
                Some(merge_explicit_overrides_onto_scene_overrides(
                    base_overrides,
                    explicit_overrides,
                )?)
            }
            (Some(explicit_overrides), None) => Some(explicit_overrides.clone()),
            (None, Some(existing_scene)) => Some(scene_document_overrides(existing_scene)?),
            (None, None) => None,
        };
        let repo_root = state.repo_root.clone();
        let workspace_root = workspace_root.clone();
        let script_path_for_helper = script_path.clone();
        let target_dir_for_helper = target_dir.clone();
        let temp_path_for_helper = temp_target_path.clone();
        run_blocking_script_operation(move || {
            fs::create_dir_all(&target_dir_for_helper).map_err(|error| {
                ApiError::internal(format!(
                    "failed to create canonical script directory '{}': {}",
                    target_dir_for_helper.display(),
                    error
                ))
            })?;
            rewrite_script_via_python_helper_with_policy(
                &repo_root,
                &workspace_root,
                &script_path_for_helper,
                overrides.as_ref(),
                Some(temp_path_for_helper.as_path()),
                PythonHelperOutputPolicy::Bounded {
                    workspace_root: &workspace_root,
                },
            )
        })
        .await?
    } else {
        let scene_document = scene_document.as_ref().ok_or_else(|| {
            ApiError::bad_request(
                "scratch workspace has no SceneDocument to render as a canonical script",
            )
        })?;
        let repo_root = state.repo_root.clone();
        let workspace_root = workspace_root.clone();
        let target_dir_for_helper = target_dir.clone();
        let temp_path_for_helper = temp_target_path.clone();
        let scene_document = scene_document.clone();
        run_blocking_script_operation(move || {
            fs::create_dir_all(&target_dir_for_helper).map_err(|error| {
                ApiError::internal(format!(
                    "failed to create scratch script directory '{}': {}",
                    target_dir_for_helper.display(),
                    error
                ))
            })?;
            render_scene_document_via_python_helper_bounded(
                &repo_root,
                &workspace_root,
                &temp_path_for_helper,
                &scene_document,
            )
        })
        .await?
    };

    let staged_path = temp_target_path.clone();
    let (staged_bytes, staged_text) = run_blocking_script_operation(move || {
        let bytes = std::fs::read(&staged_path).map_err(|error| {
            ApiError::internal(format!(
                "failed to read staged canonical script '{}': {}",
                staged_path.display(),
                error
            ))
        })?;
        let text = String::from_utf8(bytes.clone()).map_err(|error| {
            ApiError::internal(format!(
                "staged canonical script '{}' is not valid UTF-8: {}",
                staged_path.display(),
                error
            ))
        })?;
        Ok((bytes, text))
    })
    .await?;
    let script_sha256 = fullmag_session::hex_sha256(&staged_bytes);
    let source = response.source.take().unwrap_or(staged_text);
    // Lower the rewritten staged script back into a `SceneDocument` BEFORE
    // publishing or certifying it — for BOTH explicit `overrides` AND Inspector
    // revision-only sync (`user_file`, `req.overrides == None`). Never stamp
    // the pre-sync `scene_document`'s SHA-256 onto a rewritten script whose
    // physics/solver diverged or silently reverted committed edits!
    let reconciled_scene_to_commit: Option<SceneDocument> = if has_input_script && !render_scene {
        if let Some(existing_scene) = scene_document.as_ref() {
            let repo_root = state.repo_root.clone();
            let ws_for_export = workspace_root.clone();
            let logical_path = script_path.clone();
            let session_dir_for_export = session_dir.clone();
            let staged_bytes_for_export = staged_bytes.clone();
            let exported = run_blocking_script_operation(move || {
                export_scene_document_from_source_snapshot_with_session_dir(
                    &repo_root,
                    &ws_for_export,
                    &logical_path,
                    &staged_bytes_for_export,
                    session_dir_for_export.as_deref(),
                )
            })
            .await?;
            let empty_overrides = serde_json::json!({});
            let explicit_overrides = req.overrides.as_ref().unwrap_or(&empty_overrides);
            let mut lowered_scene = exported.scene_document;
            preserve_existing_scene_identities_for_sync(
                existing_scene,
                &mut lowered_scene,
                explicit_overrides,
            );
            verify_non_overridden_scene_fields_preserved(
                existing_scene,
                &lowered_scene,
                explicit_overrides,
            )?;
            if req.overrides.is_some() {
                let existing_exec =
                    fullmag_authoring::scene_execution_input_identity(existing_scene).map_err(
                        |error| {
                            ApiError::internal(format!(
                                "failed to hash existing scene execution input: {error}"
                            ))
                        },
                    )?;
                let lowered_exec =
                    fullmag_authoring::scene_execution_input_identity(&lowered_scene).map_err(
                        |error| {
                            ApiError::internal(format!(
                                "failed to hash lowered override scene execution input: {error}"
                            ))
                        },
                    )?;
                let object_metadata_changed =
                    existing_scene.objects.len() != lowered_scene.objects.len()
                        || existing_scene
                            .objects
                            .iter()
                            .zip(lowered_scene.objects.iter())
                            .any(|(before, after)| {
                                before.id != after.id
                                    || before.notes != after.notes
                                    || before.visible != after.visible
                            });
                if existing_exec != lowered_exec || object_metadata_changed {
                    Some(lowered_scene)
                } else {
                    None
                }
            } else {
                // On revision-only Inspector sync, reconcile `scene_document`
                // ONLY if an inheriting `run` stage or canonical solver form
                // actually changed the execution identity.
                let existing_exec =
                    fullmag_authoring::scene_execution_input_identity(existing_scene).map_err(
                        |error| {
                            ApiError::internal(format!(
                                "failed to hash existing scene execution input: {error}"
                            ))
                        },
                    )?;
                let lowered_exec =
                    fullmag_authoring::scene_execution_input_identity(&lowered_scene).map_err(
                        |error| {
                            ApiError::internal(format!(
                                "failed to hash lowered sync scene execution input: {error}"
                            ))
                        },
                    )?;
                if existing_exec != lowered_exec {
                    Some(lowered_scene)
                } else {
                    None
                }
            }
        } else {
            None
        }
    } else {
        None
    };
    let final_script_path_display = managed_copy
        .as_ref()
        .map(|copy| copy.display().to_string())
        .unwrap_or_else(|| final_target_path.display().to_string());
    let prepared_applied = if managed_copy.is_none() {
        let source_sha256 = sha256_hex(source.as_bytes());
        let bindings =
            crate::router_v2::handlers::model::script_authoring::cached_enriched_dsl_schema()
                .ok()
                .map(|cached| {
                    fullmag_script_cst::analyze_script_with_path(
                        &source,
                        Some(&final_script_path_display),
                        None,
                        &cached.schema,
                        None,
                    )
                    .bindings
                })
                .unwrap_or_default();
        Some((source.clone(), source_sha256, bindings))
    } else {
        None
    };

    // Bind the published canonical file, applied_script snapshot, and returned
    // source to the exact `(session_id, scene_revision, scene_sha256)` it was
    // rendered from: hold the session state lock across validation, atomic
    // rename, and state update so a 409 mismatch never corrupts the file or
    // diverges from applied_script.
    let (final_scene_revision, ws_invalidation) = if let Some(reconciled_scene) =
        reconciled_scene_to_commit
    {
        let expected_session_id = session_id.clone();
        let expected_rev = scene_revision;
        let expected_sha = expected_scene_sha256.clone();
        let temp_path_for_rename = temp_target_path.clone();
        let final_path_for_rename = final_target_path.clone();
        let final_path_for_snapshot = final_target_path.clone();
        let workspace_root_for_commit = workspace_root.clone();
        let (committed_scene, ws_invalidation, _scope_header) =
            crate::commit_current_live_scene_document_with_sync_publish(
                state,
                &request_context,
                reconciled_scene,
                Some((final_target_path.clone(), script_sha256)),
                existing_transition,
                move |snapshot, _next_scene| {
                    let session_id_after = snapshot.session.session_id.as_str();
                    let revision_after = snapshot
                        .scene_document
                        .as_ref()
                        .map(|document| document.revision);
                    let scene_sha256_after = snapshot
                        .scene_document
                        .as_ref()
                        .map(canonical_scene_document_sha256)
                        .transpose()?;
                    if session_id_after != expected_session_id
                        || revision_after != expected_rev
                        || scene_sha256_after != expected_sha
                    {
                        return Err(ApiError::conflict_with_code(
                            "scene_revision_mismatch",
                            format!(
                                "scene changed while the canonical script was rendered (session {} -> {}, revision {:?} -> {:?}); export again",
                                expected_session_id, session_id_after, expected_rev, revision_after
                            ),
                        ));
                    }
                    Ok(())
                },
                move |_snapshot, _committed_scene| {
                    fs::rename(&temp_path_for_rename, &final_path_for_rename).map_err(|error| {
                        ApiError::internal(format!(
                            "failed to publish canonical script '{}': {}",
                            final_path_for_rename.display(),
                            error
                        ))
                    })
                },
                move |snapshot, committed_scene| {
                    if !has_input_script && snapshot.session.script_path.trim().is_empty() {
                        snapshot.session.script_path =
                            final_path_for_snapshot.display().to_string();
                    }
                    let (script_binding_id, binding_revision) =
                        snapshot.ensure_script_binding_identity(&workspace_root_for_commit);
                    if let Some((source_for_applied, source_sha256, bindings)) = prepared_applied {
                        let should_refresh_applied = snapshot
                            .applied_script
                            .as_ref()
                            .is_none_or(|applied| {
                                applied.generated_canonical || applied.unpatched_scene_drift
                            });
                        if should_refresh_applied {
                            snapshot.script_revision =
                                snapshot.script_revision.saturating_add(1).max(1);
                            let next_script_rev = snapshot.script_revision;
                            let s_rev = committed_scene.revision;
                            let committed_scene_sha =
                                canonical_scene_document_sha256(committed_scene).ok();
                            let applied = AppliedScriptSnapshot {
                                source: source_for_applied,
                                source_sha256: source_sha256.clone(),
                                disk_sha256_at_apply: Some(source_sha256),
                                scene_revision: s_rev,
                                bindings,
                                runtime_trace: Vec::new(),
                                unpatched_scene_drift: false,
                                dependency_fingerprints: std::collections::BTreeMap::new(),
                                generated_canonical: true,
                                generated_scene_sha256: committed_scene_sha,
                            };
                            snapshot.applied_script = Some(applied.clone());
                            snapshot.record_script_restore_snapshot(PairedScriptRestoreSnapshot {
                                scene_revision: s_rev,
                                script_revision: next_script_rev,
                                scene_document: committed_scene.clone(),
                                applied_script: applied,
                                script_binding_id,
                                binding_revision,
                            });
                            return Some((
                                snapshot.session.session_id.clone(),
                                snapshot.run.as_ref().map(|run| run.run_id.clone()),
                                next_script_rev,
                            ));
                        }
                    }
                    None
                },
            )
            .await?;
        temp_cleanup.disarm();
        (Some(committed_scene.revision), ws_invalidation)
    } else {
        let mut current = state.current_live_state.write().await;
        let snapshot = current.as_mut().ok_or_else(|| {
            ApiError::conflict_with_code(
                "scene_revision_mismatch",
                "live session disappeared while the canonical script was rendered; export again",
            )
        })?;
        let session_id_after = snapshot.session.session_id.as_str();
        let revision_after = snapshot
            .scene_document
            .as_ref()
            .map(|document| document.revision);
        let scene_sha256_after = snapshot
            .scene_document
            .as_ref()
            .map(canonical_scene_document_sha256)
            .transpose()?;
        if session_id_after != session_id
            || revision_after != scene_revision
            || scene_sha256_after != expected_scene_sha256
        {
            return Err(ApiError::conflict_with_code(
                "scene_revision_mismatch",
                format!(
                    "scene changed while the canonical script was rendered (session {} -> {}, revision {:?} -> {:?}); export again",
                    session_id, session_id_after, scene_revision, revision_after
                ),
            ));
        }
        fs::rename(&temp_target_path, &final_target_path).map_err(|error| {
            ApiError::internal(format!(
                "failed to publish canonical script '{}': {}",
                final_target_path.display(),
                error
            ))
        })?;
        temp_cleanup.disarm();
        if !has_input_script && snapshot.session.script_path.trim().is_empty() {
            snapshot.session.script_path = final_target_path.display().to_string();
        }
        let (script_binding_id, binding_revision) =
            snapshot.ensure_script_binding_identity(&workspace_root);
        // Track the synced canonical script's `(path, scene_revision, scene_sha256,
        // script_sha256)` for BOTH plain Sync AND Sync with verified equivalent
        // `overrides` so exports at the synced revision preserve the synced bytes
        // while any later API scene edit is detected by both `GET /model/script`
        // and `.fms` export.
        if let (Some(doc), Some(scene_sha256)) =
            (snapshot.scene_document.as_ref(), scene_sha256_after.as_ref())
        {
            *state.last_synced_canonical_script.write().await = Some(SyncedCanonicalScript {
                path: final_target_path.clone(),
                scene_revision: doc.revision,
                scene_sha256: scene_sha256.clone(),
                script_sha256,
            });
        } else {
            *state.last_synced_canonical_script.write().await = None;
        }
        let ws_invalidation = if let Some((source_for_applied, source_sha256, bindings)) =
            prepared_applied
        {
            let should_refresh_applied = snapshot
                .applied_script
                .as_ref()
                .is_none_or(|applied| applied.generated_canonical || applied.unpatched_scene_drift);
            if should_refresh_applied {
                snapshot.script_revision = snapshot.script_revision.saturating_add(1).max(1);
                let next_script_rev = snapshot.script_revision;
                let s_rev = revision_after.unwrap_or(0);
                let applied = AppliedScriptSnapshot {
                    source: source_for_applied,
                    source_sha256: source_sha256.clone(),
                    disk_sha256_at_apply: Some(source_sha256),
                    scene_revision: s_rev,
                    bindings,
                    runtime_trace: Vec::new(),
                    unpatched_scene_drift: false,
                    dependency_fingerprints: std::collections::BTreeMap::new(),
                    generated_canonical: true,
                    generated_scene_sha256: scene_sha256_after.clone(),
                };
                snapshot.applied_script = Some(applied.clone());
                if let Some(hist_scene) = snapshot.scene_document.clone() {
                    snapshot.record_script_restore_snapshot(PairedScriptRestoreSnapshot {
                        scene_revision: s_rev,
                        script_revision: next_script_rev,
                        scene_document: hist_scene,
                        applied_script: applied,
                        script_binding_id,
                        binding_revision,
                    });
                }
                snapshot.state_version = snapshot.state_version.wrapping_add(1);
                Some((
                    snapshot.session.session_id.clone(),
                    snapshot.run.as_ref().map(|run| run.run_id.clone()),
                    next_script_rev,
                ))
            } else {
                None
            }
        } else {
            None
        };
        (scene_revision, ws_invalidation)
    };

    if let Some(copy) = managed_copy.as_ref() {
        // The helper rendered the staged canonical copy and we atomically published it;
        // the user's script was only read.
        response.script_path = copy.display().to_string();
        response.written_to = "export_copy".to_string();
        response.source_script_modified = false;
        response.managed_copy_path = Some(copy.display().to_string());
    } else {
        response.script_path = final_target_path.display().to_string();
        response.written_to = "script".to_string();
        response.source_script_modified = has_input_script;
    }
    response.source = Some(source);
    response.scene_revision = final_scene_revision;
    // No round-trip comparison runs on this path; never claim one.
    response.fidelity = SCRIPT_SYNC_FIDELITY_NOT_CHECKED.to_string();
    if let Some((session_id, run_id, next_script_rev)) = ws_invalidation {
        let _ = crate::publish_current_live_script_invalidation(
            state,
            session_id,
            run_id,
            next_script_rev,
        )
        .await;
    }
    tracing::debug!(
        "TX -> frontend script sync ok {}",
        response.script_path
    );
    Ok(response)
}

pub(crate) fn canonical_scene_document_sha256(
    doc: &SceneDocument,
) -> Result<String, ApiError> {
    let bytes = serde_json::to_vec(doc).map_err(|error| {
        ApiError::internal(format!(
            "failed to serialize scene document for canonical digest: {error}"
        ))
    })?;
    Ok(fullmag_session::hex_sha256(&bytes))
}

fn ensure_expected_scene_revision(
    expected: Option<u64>,
    current: Option<u64>,
) -> Result<(), ApiError> {
    match expected {
        Some(expected) if current != Some(expected) => Err(ApiError::conflict_with_code(
            "scene_revision_mismatch",
            format!(
                "expected scene revision {expected}, current revision is {}",
                current
                    .map(|revision| revision.to_string())
                    .unwrap_or_else(|| "unavailable".to_string())
            ),
        )),
        _ => Ok(()),
    }
}

/// Resolve the canonical script path for a session using the same rule as
/// `GET /model/script`: for `user_file` sessions, prefer the per-session
/// collision-free managed export copy when present; only fall back to a legacy
/// folder copy when verified by matching `last_synced` path and digest;
/// otherwise fall back to `script_path`.
#[cfg(test)]
pub(crate) fn resolve_canonical_script_path_with_verified_sync(
    workspace_root: &Path,
    session_id: &str,
    script_path: &Path,
    last_synced: Option<&SyncedCanonicalScript>,
) -> (PathBuf, &'static str, Option<PathBuf>, bool) {
    resolve_canonical_script_path_for_session_with_verified_sync(
        workspace_root,
        None,
        session_id,
        script_path,
        last_synced,
    )
}

pub(crate) fn resolve_canonical_script_path_for_session_with_verified_sync(
    workspace_root: &Path,
    session_dir: Option<&Path>,
    session_id: &str,
    script_path: &Path,
    last_synced: Option<&SyncedCanonicalScript>,
) -> (PathBuf, &'static str, Option<PathBuf>, bool) {
    let origin =
        script_origin_for_session(workspace_root, session_dir, &script_path.to_string_lossy());
    if origin == SCRIPT_ORIGIN_USER_FILE {
        let copy = managed_export_copy_path(workspace_root, session_id, script_path);
        if copy.is_file() {
            return (copy.clone(), origin, Some(copy), true);
        }
        if let Some(legacy) = verified_legacy_managed_export_copy_path(
            workspace_root,
            session_id,
            script_path,
            last_synced,
        ) {
            return (legacy.clone(), origin, Some(legacy), true);
        }
        return (script_path.to_path_buf(), origin, None, false);
    }
    (script_path.to_path_buf(), origin, None, true)
}

#[cfg(test)]
pub(crate) fn resolve_canonical_script_path(
    workspace_root: &Path,
    session_id: &str,
    script_path: &Path,
) -> (PathBuf, &'static str, Option<PathBuf>, bool) {
    resolve_canonical_script_path_with_verified_sync(workspace_root, session_id, script_path, None)
}

async fn render_canonical_scene_source_text(
    repo_root: PathBuf,
    workspace_root: PathBuf,
    doc: SceneDocument,
) -> Result<String, ApiError> {
    run_blocking_script_operation(move || {
        let generated = render_accepted_scene_source_bounded(&repo_root, &workspace_root, &doc)?;
        let text = std::fs::read_to_string(&generated.path).map_err(|error| {
            ApiError::internal(format!(
                "failed to read rendered canonical scene script '{}': {error}",
                generated.path.display()
            ))
        })?;
        if text.trim().is_empty() {
            return Err(ApiError::unprocessable_with_code(
                "accepted_ui_source_missing",
                "canonical UI export did not produce executable source",
            ));
        }
        Ok(text)
    })
    .await
}

pub(crate) async fn get_current_live_script_source(
    state: &Arc<AppState>,
) -> Result<ScriptSourceResponse, ApiError> {
    get_current_live_script_source_inner(state, true).await
}

fn get_current_live_script_source_inner(
    state: &Arc<AppState>,
    allow_scene_retry: bool,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<ScriptSourceResponse, ApiError>> + Send + '_>,
> {
    Box::pin(async move {
    let workspace_root = state.current_workspace_root.clone();

    // Inspect active session snapshot (and ensure binding identity is initialized).
    enum LoadPlan {
        Applied {
            session_id: String,
            applied: AppliedScriptSnapshot,
            script_path: PathBuf,
            script_revision: u64,
            scene_revision: Option<u64>,
            scene_document: Option<SceneDocument>,
            script_binding_id: String,
            binding_revision: u64,
            origin: &'static str,
        },
        LazyScratch {
            session_id: String,
            run_id: Option<String>,
            scene_document: Option<SceneDocument>,
            starter_fallback: String,
        },
        DiskFile {
            session_id: String,
            script_path: PathBuf,
            script_revision: u64,
            scene_revision: Option<u64>,
            scene_document: Option<SceneDocument>,
            script_binding_id: String,
            binding_revision: u64,
            origin: &'static str,
        },
    }

    let plan = {
        let mut current = state.current_live_state.write().await;
        let snapshot = current
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        let trimmed_path = snapshot.session.script_path.trim().to_string();
        let explicit_session_dir = crate::router_v2::handlers::fs::explicit_session_dir(snapshot);
        let origin = script_origin_for_session(
            &workspace_root,
            explicit_session_dir.as_deref(),
            &trimmed_path,
        );

        if let Some(applied) = snapshot.applied_script.clone() {
            let (script_binding_id, binding_revision) =
                snapshot.ensure_script_binding_identity(&workspace_root);
            let scene_revision = if snapshot.scene_document.is_some() || applied.scene_revision > 0
            {
                Some(applied.scene_revision)
            } else {
                None
            };
            LoadPlan::Applied {
                session_id: snapshot.session.session_id.clone(),
                applied,
                script_path: PathBuf::from(&trimmed_path),
                script_revision: snapshot.script_revision,
                scene_revision,
                scene_document: snapshot.scene_document.clone(),
                script_binding_id,
                binding_revision,
                origin,
            }
        } else if origin == SCRIPT_ORIGIN_NONE {
            LoadPlan::LazyScratch {
                session_id: snapshot.session.session_id.clone(),
                run_id: snapshot.run.as_ref().map(|run| run.run_id.clone()),
                scene_document: snapshot.scene_document.clone(),
                starter_fallback: render_starter_script_source(snapshot),
            }
        } else {
            let (script_binding_id, binding_revision) =
                snapshot.ensure_script_binding_identity(&workspace_root);
            LoadPlan::DiskFile {
                session_id: snapshot.session.session_id.clone(),
                script_path: PathBuf::from(&trimmed_path),
                script_revision: snapshot.script_revision,
                scene_revision: snapshot.scene_document.as_ref().map(|scene| scene.revision),
                scene_document: snapshot.scene_document.clone(),
                script_binding_id,
                binding_revision,
                origin,
            }
        }
    };

    let cached_schema =
        crate::router_v2::handlers::model::script_authoring::cached_enriched_dsl_schema()?;

    match plan {
        LoadPlan::Applied {
            session_id,
            applied,
            script_path,
            script_revision,
            scene_revision,
            scene_document,
            script_binding_id,
            binding_revision,
            origin,
        } => {
            let last_synced = state.last_synced_canonical_script.read().await.clone();
            let managed_copy_path = if origin == SCRIPT_ORIGIN_USER_FILE {
                let copy = managed_export_copy_path(&workspace_root, &session_id, &script_path);
                if copy.is_file() {
                    Some(copy.display().to_string())
                } else {
                    verified_legacy_managed_export_copy_path(
                        &workspace_root,
                        &session_id,
                        &script_path,
                        last_synced.as_ref(),
                    )
                    .map(|legacy| legacy.display().to_string())
                }
            } else {
                None
            };
            const MAX_DISK_SOURCE_READ_BYTES: u64 = crate::resource_limits::DISK_SCRIPT_IMPORT_MAX_BYTES;
            let disk_path = script_path.clone();
            let disk_sha_at_apply = applied.disk_sha256_at_apply.clone();
            let (disk_sha256, disk_normalized_sha256, disk_drift, disk_source) =
                run_blocking_script_operation(move || {
                    use sha2::{Digest, Sha256};
                    if disk_path.as_os_str().is_empty() {
                        let drift = disk_sha_at_apply.is_some();
                        return Ok((None, None, drift, None));
                    }
                    let mut file = match File::open(&disk_path) {
                        Ok(file) => file,
                        Err(error)
                            if error.kind() == io::ErrorKind::NotFound || disk_path.is_dir() =>
                        {
                            let drift = disk_sha_at_apply.is_some();
                            return Ok((None, None, drift, None));
                        }
                        Err(error) => {
                            return Err(ApiError::internal(format!(
                                "failed to open current live script '{}': {error}",
                                disk_path.display()
                            )));
                        }
                    };
                    let Ok(meta) = file.metadata() else {
                        let drift = disk_sha_at_apply.is_some();
                        return Ok((None, None, drift, None));
                    };
                    if !meta.is_file() {
                        let drift = disk_sha_at_apply.is_some();
                        return Ok((None, None, drift, None));
                    }
                    let stream_hash_rest = |file: &mut File,
                                            mut hasher: Sha256,
                                            mut norm: StreamingLfNormalizingHasher|
                     -> Result<(String, String), ApiError> {
                        let mut buf = [0u8; 16 * 1024];
                        loop {
                            let n = file.read(&mut buf).map_err(|error| {
                                ApiError::internal(format!(
                                    "failed to hash current live script '{}': {error}",
                                    disk_path.display()
                                ))
                            })?;
                            if n == 0 {
                                break;
                            }
                            hasher.update(&buf[..n]);
                            norm.update(&buf[..n]);
                        }
                        let raw_sha = hasher
                            .finalize()
                            .iter()
                            .map(|byte| format!("{byte:02x}"))
                            .collect::<String>();
                        Ok((raw_sha, norm.finalize_hex()))
                    };
                    if meta.len() > MAX_DISK_SOURCE_READ_BYTES {
                        // Stream-hash oversized files on the already-open handle without
                        // allocating an 8 MiB buffer; omit `disk_source`.
                        let (sha, norm_sha) = stream_hash_rest(
                            &mut file,
                            Sha256::new(),
                            StreamingLfNormalizingHasher::new(),
                        )?;
                        let drift = disk_sha_at_apply
                            .as_deref()
                            .is_some_and(|at_apply| at_apply != sha.as_str());
                        return Ok((Some(sha), Some(norm_sha), drift, None));
                    }
                    // Bounded read on the same handle closes the metadata/read TOCTOU window
                    // if the file grows past 8 MiB mid-read.
                    let mut limited = Vec::new();
                    file.by_ref()
                        .take(MAX_DISK_SOURCE_READ_BYTES + 1)
                        .read_to_end(&mut limited)
                        .map_err(|error| {
                            ApiError::internal(format!(
                                "failed to read current live script '{}': {error}",
                                disk_path.display()
                            ))
                        })?;
                    if (limited.len() as u64) > MAX_DISK_SOURCE_READ_BYTES {
                        let mut hasher = Sha256::new();
                        hasher.update(&limited);
                        let mut norm = StreamingLfNormalizingHasher::new();
                        norm.update(&limited);
                        drop(limited);
                        let (sha, norm_sha) = stream_hash_rest(&mut file, hasher, norm)?;
                        let drift = disk_sha_at_apply
                            .as_deref()
                            .is_some_and(|at_apply| at_apply != sha.as_str());
                        return Ok((Some(sha), Some(norm_sha), drift, None));
                    }
                    let sha = sha256_hex(&limited);
                    let norm_sha = normalized_lf_sha256_hex(&limited);
                    let drift = disk_sha_at_apply
                        .as_deref()
                        .is_some_and(|at_apply| at_apply != sha.as_str());
                    let disk_source = if drift {
                        String::from_utf8(limited).ok()
                    } else {
                        None
                    };
                    Ok((Some(sha), Some(norm_sha), drift, disk_source))
                })
                .await?;

            let mut effective_source = applied.source;
            let mut effective_source_sha256 = applied.source_sha256;
            let mut effective_bindings = applied.bindings;
            let mut effective_canonical = origin != SCRIPT_ORIGIN_USER_FILE;
            let mut effective_scene_revision = scene_revision;
            let mut effective_unpatched_scene_drift = applied.unpatched_scene_drift;
            let mut effective_script_revision = script_revision;
            let mut effective_script_binding_id = script_binding_id;
            let mut effective_binding_revision = binding_revision;
            let mut refreshed_ws_notify: Option<(String, Option<String>, u64)> = None;

            // For Fullmag-generated canonical snapshots (`generated_canonical == true`)
            // backed by a synced canonical script (e.g. imported `.fms` after
            // `POST /model/syncs` or a synced generated scratch script), refresh
            // `snapshot.applied_script` atomically when the scene advances past
            // `applied` so `GET /model/script`, subsequent `/model/script/patch`
            // commits, and `.fms` export all agree on the same revision & hash.
            // Manually authored user-applied scripts (`generated_canonical == false`),
            // `user_file` scripts, and unsynced `LazyScratch` starter scripts
            // (`last_synced == None`, where the Code Editor relies on
            // `applied.scene_revision` to detect `SCENE_AHEAD` drift) are preserved
            // strictly untouched.
            if applied.generated_canonical && origin == SCRIPT_ORIGIN_GENERATED {
                if let (Some(doc), Some(synced)) = (scene_document.as_ref(), last_synced.as_ref()) {
                    let current_scene_sha256 = canonical_scene_document_sha256(doc)?;
                    let synced_matches_scene = (script_path.as_os_str().is_empty()
                        || comparable_path(&synced.path) == comparable_path(&script_path))
                        && synced.scene_revision == doc.revision
                        && synced.scene_sha256 == current_scene_sha256
                        && synced.script_sha256 == effective_source_sha256;
                    let applied_matches_scene = applied.scene_revision == doc.revision
                        && !applied.unpatched_scene_drift
                        && match applied.generated_scene_sha256.as_deref() {
                            Some(sha) => sha == current_scene_sha256.as_str(),
                            None => synced_matches_scene,
                        };
                    if !applied_matches_scene {
                        let expected_script_revision = script_revision;
                        let prev_applied_sha = effective_source_sha256.clone();
                        let prev_disk_sha_at_apply = applied.disk_sha256_at_apply.clone();
                        match render_canonical_scene_source_text(
                            state.repo_root.clone(),
                            workspace_root.clone(),
                            doc.clone(),
                        )
                        .await
                        {
                            Ok(rendered_source) => {
                                let script_display = script_path.display().to_string();
                                let analysis = fullmag_script_cst::analyze_script_with_path(
                                    &rendered_source,
                                    Some(&script_display),
                                    None,
                                    &cached_schema.schema,
                                    None,
                                );
                                let rendered_sha = sha256_hex(rendered_source.as_bytes());
                                let rendered_bindings = analysis.bindings;

                                #[cfg(test)]
                                {
                                    let hook = state
                                        .before_generated_script_refresh_commit_hook
                                        .lock()
                                        .await
                                        .take();
                                    if let Some(hook) = hook {
                                        hook.entered.notify_one();
                                        hook.resume.notified().await;
                                    }
                                }

                                // Commit refreshed `S2_applied` atomically ONLY if the
                                // session, scene revision/hash, script_revision, and
                                // prior generated `applied_script` (including
                                // `disk_sha256_at_apply`) still match — never clobbering
                                // a concurrent manual `/apply`, `/save`, or scene edit.
                                let commit_outcome = {
                                    let mut current = state.current_live_state.write().await;
                                    let Some(snapshot) = current.as_mut() else {
                                        return Err(ApiError::not_found(
                                            "no active local live workspace",
                                        ));
                                    };
                                    let current_scene_matches =
                                        snapshot.session.session_id == session_id
                                            && snapshot.scene_document.as_ref().is_some_and(
                                                |live_doc| {
                                                    live_doc.revision == doc.revision
                                                        && canonical_scene_document_sha256(live_doc)
                                                            .is_ok_and(|sha| {
                                                                sha == current_scene_sha256
                                                            })
                                                },
                                            );
                                    let current_applied_matches =
                                        snapshot.script_revision == expected_script_revision
                                            && snapshot.applied_script.as_ref().is_some_and(
                                                |curr| {
                                                    curr.generated_canonical
                                                        && curr.source_sha256 == prev_applied_sha
                                                        && curr.disk_sha256_at_apply
                                                            == prev_disk_sha_at_apply
                                                },
                                            );
                                    if current_scene_matches && current_applied_matches {
                                        snapshot.script_revision =
                                            snapshot.script_revision.saturating_add(1).max(1);
                                        let next_script_rev = snapshot.script_revision;
                                        let (cur_binding_id, cur_binding_rev) = snapshot
                                            .ensure_script_binding_identity(&workspace_root);
                                        let refreshed_applied = AppliedScriptSnapshot {
                                            source: rendered_source.clone(),
                                            source_sha256: rendered_sha.clone(),
                                            disk_sha256_at_apply: prev_disk_sha_at_apply,
                                            scene_revision: doc.revision,
                                            bindings: rendered_bindings.clone(),
                                            runtime_trace: Vec::new(),
                                            unpatched_scene_drift: false,
                                            dependency_fingerprints:
                                                std::collections::BTreeMap::new(),
                                            generated_canonical: true,
                                            generated_scene_sha256: Some(
                                                current_scene_sha256.clone(),
                                            ),
                                        };
                                        snapshot.applied_script = Some(refreshed_applied.clone());
                                        snapshot.record_scene_history(doc.clone());
                                        snapshot.record_script_restore_snapshot(
                                            PairedScriptRestoreSnapshot {
                                                scene_revision: doc.revision,
                                                script_revision: next_script_rev,
                                                scene_document: doc.clone(),
                                                applied_script: refreshed_applied,
                                                script_binding_id: cur_binding_id.clone(),
                                                binding_revision: cur_binding_rev,
                                            },
                                        );
                                        snapshot.state_version =
                                            snapshot.state_version.wrapping_add(1);
                                        Some((
                                            next_script_rev,
                                            cur_binding_id,
                                            cur_binding_rev,
                                            snapshot.run.as_ref().map(|r| r.run_id.clone()),
                                        ))
                                    } else {
                                        None
                                    }
                                };

                                if let Some((
                                    next_script_rev,
                                    cur_binding_id,
                                    cur_binding_rev,
                                    run_id,
                                )) = commit_outcome
                                {
                                    effective_source_sha256 = rendered_sha;
                                    effective_source = rendered_source;
                                    effective_bindings = rendered_bindings;
                                    effective_canonical = true;
                                    effective_scene_revision = Some(doc.revision);
                                    effective_unpatched_scene_drift = false;
                                    effective_script_revision = next_script_rev;
                                    effective_script_binding_id = cur_binding_id;
                                    effective_binding_revision = cur_binding_rev;
                                    refreshed_ws_notify =
                                        Some((session_id.clone(), run_id, next_script_rev));
                                } else if allow_scene_retry {
                                    return get_current_live_script_source_inner(state, false).await;
                                } else {
                                    return Err(ApiError::conflict(
                                        "scene or script changed while refreshing canonical script",
                                    ));
                                }
                            }
                            Err(_) => {
                                effective_canonical = false;
                                effective_scene_revision = Some(applied.scene_revision);
                                effective_unpatched_scene_drift = true;
                            }
                        }
                    }
                }
            }
            if let Some((sid, rid, rev)) = refreshed_ws_notify {
                let _ = crate::publish_current_live_script_invalidation(state, sid, rid, rev).await;
            }

            let disk_write_policy = resolve_disk_write_policy(&workspace_root, &script_path, origin);
            let effective_normalized_sha = normalized_lf_sha256_hex(effective_source.as_bytes());
            let unsaved_to_disk = disk_sha256.as_deref() != Some(effective_source_sha256.as_str())
                && disk_normalized_sha256.as_deref() != Some(effective_normalized_sha.as_str());

            Ok(ScriptSourceResponse {
                script_path: script_path.display().to_string(),
                bytes: effective_source.len(),
                source: effective_source,
                origin: origin.to_string(),
                managed_copy_path,
                canonical: effective_canonical,
                script_revision: effective_script_revision,
                scene_revision: effective_scene_revision,
                script_binding_id: effective_script_binding_id,
                binding_revision: effective_binding_revision,
                source_sha256: effective_source_sha256,
                disk_sha256,
                disk_source,
                disk_write_policy,
                unsaved_to_disk,
                disk_drift,
                bindings: effective_bindings,
                unpatched_scene_drift: effective_unpatched_scene_drift,
            })
        }
        LoadPlan::LazyScratch {
            session_id,
            run_id,
            scene_document,
            starter_fallback,
        } => {
            let starter_path = workspace_root.join("scene_document.py");
            let repo_root = state.repo_root.clone();
            let ws_for_render = workspace_root.clone();
            let path_for_render = starter_path.clone();
            let scene_for_render = scene_document.clone();
            let (source, written_to_disk) = run_blocking_script_operation(move || {
                // Restrict the empty starter template strictly to genuinely empty
                // scratch scenes (zero objects and empty physics modules). If a
                // non-empty scratch scene fails to render, fail closed with an explicit
                // error instead of stamping an empty template as `S2_applied`!
                if let Some(scene) = scene_for_render
                    .as_ref()
                    .filter(|s| !scene_is_genuinely_empty(s))
                {
                    let rendered = try_render_scene_document_for_persistence(
                        &repo_root,
                        &ws_for_render,
                        &path_for_render,
                        scene,
                    )
                    .map_err(|error| {
                        ApiError::unprocessable_with_code(
                            "script_render_failed",
                            format!("failed to render non-empty scratch scene to Python script: {}", error.message),
                        )
                    })?
                    .ok_or_else(|| {
                        ApiError::unprocessable_with_code(
                            "script_render_failed",
                            "non-empty scratch scene could not be rendered to a canonical Python script",
                        )
                    })?;
                    let rendered_src = rendered
                        .source
                        .or_else(|| std::fs::read_to_string(&path_for_render).ok())
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(|| {
                            ApiError::unprocessable_with_code(
                                "script_render_failed",
                                "non-empty scratch scene produced empty Python script output",
                            )
                        })?;
                    return Ok((rendered_src, path_for_render.is_file()));
                }
                let wrote = std::fs::create_dir_all(&ws_for_render)
                    .and_then(|()| std::fs::write(&path_for_render, starter_fallback.as_bytes()))
                    .is_ok();
                Ok((starter_fallback, wrote))
            })
            .await?;

            let script_display = starter_path.display().to_string();
            let source_sha256 = sha256_hex(source.as_bytes());
            let disk_sha256 = written_to_disk.then(|| source_sha256.clone());
            let analysis = fullmag_script_cst::analyze_script_with_path(
                &source,
                Some(&script_display),
                None,
                &cached_schema.schema,
                None,
            );
            let bindings = analysis.bindings;
            let scene_revision = scene_document.as_ref().map(|scene| scene.revision);

            let (script_revision, script_binding_id, binding_revision, should_notify) = {
                let mut current = state.current_live_state.write().await;
                let snapshot = current
                    .as_mut()
                    .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
                if snapshot.session.session_id != session_id {
                    return Err(ApiError::conflict(
                        "session changed while generating starter script",
                    ));
                }
                let current_scene_rev = snapshot.scene_document.as_ref().map(|s| s.revision);
                if current_scene_rev != scene_revision {
                    drop(current);
                    if allow_scene_retry {
                        return get_current_live_script_source_inner(state, false).await;
                    }
                    return Err(ApiError::conflict(
                        "scene changed while generating starter script",
                    ));
                }
                if snapshot.session.script_path.trim().is_empty() {
                    snapshot.session.script_path = script_display.clone();
                }
                let (script_binding_id, binding_revision) =
                    snapshot.ensure_script_binding_identity(&workspace_root);
                let mut bumped = false;
                if snapshot.applied_script.is_none() {
                    snapshot.script_revision = snapshot.script_revision.saturating_add(1).max(1);
                    let rev = snapshot.script_revision;
                    let s_rev = snapshot
                        .scene_document
                        .as_ref()
                        .map(|s| s.revision)
                        .unwrap_or(0);
                    let applied = AppliedScriptSnapshot {
                        source: source.clone(),
                        source_sha256: source_sha256.clone(),
                        disk_sha256_at_apply: disk_sha256.clone(),
                        scene_revision: s_rev,
                        bindings: bindings.clone(),
                        runtime_trace: Vec::new(),
                        unpatched_scene_drift: false,
                        dependency_fingerprints: std::collections::BTreeMap::new(),
                        generated_canonical: true,
                        generated_scene_sha256: None,
                    };
                    snapshot.applied_script = Some(applied.clone());
                    let hist_scene = snapshot
                        .scene_document
                        .clone()
                        .or_else(|| scene_document.clone())
                        .unwrap_or_default();
                    snapshot.record_script_restore_snapshot(PairedScriptRestoreSnapshot {
                        scene_revision: s_rev,
                        script_revision: rev,
                        scene_document: hist_scene,
                        applied_script: applied,
                        script_binding_id: script_binding_id.clone(),
                        binding_revision,
                    });
                    bumped = true;
                }
                (
                    snapshot.script_revision,
                    script_binding_id,
                    binding_revision,
                    bumped,
                )
            };

            if should_notify {
                let _ = crate::publish_current_live_script_invalidation(
                    state,
                    session_id,
                    run_id,
                    script_revision,
                )
                .await;
            }

            let disk_write_policy = if written_to_disk {
                DiskWritePolicy::Direct
            } else {
                DiskWritePolicy::HostDialogRequired
            };

            Ok(ScriptSourceResponse {
                script_path: script_display,
                bytes: source.len(),
                source,
                origin: SCRIPT_ORIGIN_GENERATED.to_string(),
                managed_copy_path: None,
                canonical: true,
                script_revision,
                scene_revision,
                script_binding_id,
                binding_revision,
                source_sha256,
                disk_sha256: disk_sha256.clone(),
                disk_source: None,
                disk_write_policy,
                unsaved_to_disk: disk_sha256.is_none(),
                disk_drift: false,
                bindings,
                unpatched_scene_drift: false,
            })
        }
        LoadPlan::DiskFile {
            session_id,
            script_path,
            script_revision,
            scene_revision,
            scene_document,
            script_binding_id,
            binding_revision,
            origin,
        } => {
            let last_synced = state.last_synced_canonical_script.read().await.clone();
            let original_script_path = script_path.clone();
            let mut managed_copy_path = None;
            // Bind initial read of a `user_file` strictly to the user's original
            // script bytes (ADR 0091), never silently swapping to a managed export
            // copy that could lose user comments/loops or collide across basenames.
            let (read_path, canonical) = if origin == SCRIPT_ORIGIN_USER_FILE {
                let copy = managed_export_copy_path(&workspace_root, &session_id, &script_path);
                if copy.is_file() {
                    managed_copy_path = Some(copy.display().to_string());
                } else if let Some(legacy) = verified_legacy_managed_export_copy_path(
                    &workspace_root,
                    &session_id,
                    &script_path,
                    last_synced.as_ref(),
                ) {
                    managed_copy_path = Some(legacy.display().to_string());
                }
                (script_path, false)
            } else {
                (script_path, true)
            };

            if !read_path.is_file() {
                return Err(ApiError::bad_request(format!(
                    "script path does not exist: {}",
                    read_path.display()
                )));
            }

            let script_display = read_path.display().to_string();
            let source_path = read_path.clone();
            let disk_path = original_script_path.clone();
            let (disk_file_source, disk_sha256, disk_normalized_sha256) =
                run_blocking_script_operation(move || {
                    let source = std::fs::read_to_string(&source_path).map_err(|error| {
                        ApiError::internal(format!(
                            "failed to read current live script '{}': {}",
                            source_path.display(),
                            error
                        ))
                    })?;
                    let (disk_sha256, disk_normalized_sha256) = if disk_path == source_path {
                        (
                            Some(sha256_hex(source.as_bytes())),
                            Some(normalized_lf_sha256_hex(source.as_bytes())),
                        )
                    } else if disk_path.is_file() {
                        match stream_sha256_and_normalized_lf_regular_file(&disk_path) {
                            Ok((raw, norm)) => (Some(raw), Some(norm)),
                            Err(_) => (None, None),
                        }
                    } else {
                        (None, None)
                    };
                    Ok((source, disk_sha256, disk_normalized_sha256))
                })
                .await?;

            let mut source = disk_file_source;
            let mut effective_canonical = canonical;
            let mut effective_scene_revision = scene_revision;
            let mut effective_unpatched_scene_drift = false;

            if origin == SCRIPT_ORIGIN_GENERATED {
                if let (Some(doc), Some(synced)) = (scene_document.as_ref(), last_synced.as_ref()) {
                    let current_scene_sha256 = canonical_scene_document_sha256(doc)?;
                    let synced_matches_scene =
                        comparable_path(&synced.path) == comparable_path(&read_path)
                            && synced.scene_revision == doc.revision
                            && synced.scene_sha256 == current_scene_sha256
                            && disk_sha256.as_deref() == Some(synced.script_sha256.as_str());
                    if !synced_matches_scene {
                        let rendered = render_canonical_scene_source_text(
                            state.repo_root.clone(),
                            workspace_root.clone(),
                            doc.clone(),
                        )
                        .await;
                        match rendered {
                            Ok(rendered_source) => {
                                source = rendered_source;
                                effective_canonical = true;
                                effective_scene_revision = Some(doc.revision);
                                effective_unpatched_scene_drift = false;
                            }
                            Err(_) => {
                                // Rendering failed (e.g. incomplete physics): fall back
                                // honestly to the disk file with its synced revision and
                                // explicit drift instead of claiming stale Python matches
                                // the edited scene revision.
                                effective_canonical = false;
                                effective_scene_revision = Some(synced.scene_revision);
                                effective_unpatched_scene_drift = true;
                            }
                        }
                    }
                }
            }

            let source_sha256 = sha256_hex(source.as_bytes());
            let source_normalized_sha256 = normalized_lf_sha256_hex(source.as_bytes());
            let analysis = fullmag_script_cst::analyze_script_with_path(
                &source,
                Some(&script_display),
                None,
                &cached_schema.schema,
                None,
            );
            let disk_write_policy =
                resolve_disk_write_policy(&workspace_root, &original_script_path, origin);
            let unsaved_to_disk = disk_sha256.as_deref() != Some(source_sha256.as_str())
                && disk_normalized_sha256.as_deref() != Some(source_normalized_sha256.as_str());

            Ok(ScriptSourceResponse {
                script_path: script_display,
                bytes: source.len(),
                source,
                origin: origin.to_string(),
                managed_copy_path,
                canonical: effective_canonical,
                script_revision,
                scene_revision: effective_scene_revision,
                script_binding_id,
                binding_revision,
                source_sha256,
                disk_sha256,
                disk_source: None,
                disk_write_policy,
                unsaved_to_disk,
                disk_drift: false,
                bindings: analysis.bindings,
                unpatched_scene_drift: effective_unpatched_scene_drift,
            })
        }
    }
    })
}

/// Returns `true` strictly when a scratch `SceneDocument` has zero authored
/// objects and empty physics modules (eligible for the empty starter template).
pub(crate) fn scene_is_genuinely_empty(scene: &SceneDocument) -> bool {
    scene.objects.is_empty()
        && scene.couplings.is_empty()
        && scene.materials.is_empty()
        && scene.magnetization_assets.is_empty()
        && scene.selections.is_empty()
        && scene.magnetization_constraints.is_empty()
        && scene.current_transports.is_empty()
        && scene.spin_transports.is_empty()
        && scene.spin_torques.is_empty()
        && scene.oersted_fields.is_empty()
        && scene.antenna_port_modes.is_empty()
        && scene.antenna_field_solve_stages.is_empty()
        && scene.antenna_target_projections.is_empty()
        && scene.solved_antenna_drives.is_empty()
        && scene.antenna_spectrum_requests.is_empty()
        && scene.elasticity_modules.is_empty()
        && scene.magnetoelastic_modules.is_empty()
        && scene.piezoelectric_modules.is_empty()
        && scene.electric_bcs.is_empty()
        && scene.acoustic_drives.is_empty()
        && scene.mechanical_bcs.is_empty()
        && scene.mechanical_interfaces.is_empty()
        && scene.mechanical_loads.is_empty()
        && scene.field_drives.drives.is_empty()
        && scene.field_drives.mask_drives.is_empty()
        && scene.monitors.planar.is_empty()
}

async fn run_blocking_script_operation<T, F>(operation: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, ApiError> + Send + 'static,
{
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| ApiError::internal(format!("script helper task failed: {error}")))?
}

fn rewrite_script_via_python_helper_with_policy(
    repo_root: &Path,
    workspace_root: &Path,
    script_path: &Path,
    overrides: Option<&Value>,
    export_copy: Option<&Path>,
    policy: PythonHelperOutputPolicy<'_>,
) -> Result<ScriptSyncResponse, ApiError> {
    let mut helper_args = vec![
        "-m".to_string(),
        "fullmag.runtime.helper".to_string(),
        "rewrite-script".to_string(),
        "--script".to_string(),
        script_path.display().to_string(),
    ];
    // A user-owned script is never rewritten: the canonical script goes to the
    // managed export copy instead (`--output` leaves the source untouched).
    match export_copy {
        Some(copy) => {
            helper_args.push("--output".to_string());
            helper_args.push(copy.display().to_string());
        }
        None => helper_args.push("--write".to_string()),
    }

    let overrides_path = if let Some(overrides) = overrides {
        std::fs::create_dir_all(workspace_root).map_err(|error| {
            ApiError::internal(format!("failed to prepare workspace: {}", error))
        })?;
        let path = workspace_root.join(format!("script-sync-{}.json", uuid_v4_hex()));
        let body = serde_json::to_string_pretty(overrides).map_err(|error| {
            ApiError::internal(format!("failed to serialize overrides: {}", error))
        })?;
        std::fs::write(&path, body).map_err(|error| {
            ApiError::internal(format!("failed to persist overrides: {}", error))
        })?;
        helper_args.push("--overrides-json".to_string());
        helper_args.push(path.display().to_string());
        Some(path)
    } else {
        None
    };

    let output = run_python_helper_with_policy(repo_root, &helper_args, policy);
    if let Some(path) = overrides_path {
        let _ = std::fs::remove_file(path);
    }
    let output = output?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ApiError::internal(format!(
            "python rewrite helper failed: {}",
            stderr.trim()
        )));
    }

    serde_json::from_slice::<ScriptSyncResponse>(&output.stdout).map_err(|error| {
        ApiError::internal(format!(
            "failed to deserialize rewrite helper response: {}",
            error
        ))
    })
}

#[cfg(test)]
pub(crate) fn render_scene_document_via_python_helper(
    repo_root: &Path,
    workspace_root: &Path,
    output_path: &Path,
    scene_document: &SceneDocument,
) -> Result<ScriptSyncResponse, ApiError> {
    render_scene_document_via_python_helper_with_policy(
        repo_root,
        workspace_root,
        output_path,
        scene_document,
        PythonHelperOutputPolicy::Bounded { workspace_root },
        false,
    )
}

/// Render an authoring document through the Python helper with bounded,
/// file-backed process output.  The authoring endpoint owns the private
/// workspace, so the helper cannot leave an unbounded `Command::output`
/// buffer on the API worker.
pub(crate) fn render_scene_document_via_python_helper_bounded(
    repo_root: &Path,
    workspace_root: &Path,
    output_path: &Path,
    scene_document: &SceneDocument,
) -> Result<ScriptSyncResponse, ApiError> {
    render_scene_document_via_python_helper_with_policy(
        repo_root,
        workspace_root,
        output_path,
        scene_document,
        PythonHelperOutputPolicy::Bounded { workspace_root },
        false,
    )
}

/// A private canonical export retained until accepted preparation has copied
/// and reverified the immutable shared source capture.
pub(crate) struct GeneratedAcceptedSceneSource {
    directory: PathBuf,
    pub(crate) path: PathBuf,
    pub(crate) scene_sha256: String,
    pub(crate) source_sha256: String,
    pub(crate) byte_count: usize,
}

impl Drop for GeneratedAcceptedSceneSource {
    fn drop(&mut self) {
        // Remove only our exact generated entry and empty private directory.
        // Never recursively delete workspace/user assets.
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(&self.directory);
    }
}

/// Render the captured UI scene through the ordinary public Python exporter.
/// This is geometry-light authoring, not preparation, profile binding or Submit.
pub(crate) fn render_accepted_scene_source_bounded(
    repo_root: &Path,
    workspace_root: &Path,
    scene_document: &SceneDocument,
) -> Result<GeneratedAcceptedSceneSource, ApiError> {
    fs::create_dir_all(workspace_root)
        .map_err(|error| ApiError::internal(format!("prepare canonical source workspace: {error}")))?;
    let workspace_root = fs::canonicalize(workspace_root)
        .map_err(|error| ApiError::internal(format!("resolve canonical source workspace: {error}")))?;
    let directory = workspace_root.join(format!("accepted-scene-source-{}", uuid_v4_hex()));
    fs::create_dir(&directory)
        .map_err(|error| ApiError::internal(format!("create private canonical source directory: {error}")))?;
    let mut source = GeneratedAcceptedSceneSource {
        path: directory.join("source.py"),
        directory,
        scene_sha256: String::new(),
        source_sha256: String::new(),
        byte_count: 0,
    };
    let response = render_scene_document_via_python_helper_bounded(
        repo_root, &source.directory, &source.path, scene_document,
    )?;
    if !response.written || response.bytes_written == 0 {
        return Err(ApiError::unprocessable_with_code(
            "accepted_ui_source_missing", "canonical UI export did not produce executable source",
        ));
    }
    // Use the shared source-byte budget; a generated source is not an
    // alternative route around the accepted-source transport limits.
    let bytes = fullmag_session::repository_path::read_bounded_regular_file(
        &source.directory, "source.py",
        fullmag_application::script_source_capture::SOURCE_LIMIT as usize,
    ).map_err(|error| ApiError::unprocessable_with_code(
        "accepted_ui_source_invalid", format!("canonical UI source is not a bounded regular file: {error}"),
    ))?;
    if response.bytes_written != bytes.len() {
        return Err(ApiError::conflict_with_code(
            "accepted_ui_source_changed", "canonical UI export byte count changed before capture",
        ));
    }
    let scene = serde_json::to_value(scene_document)
        .map_err(|error| ApiError::internal(format!("encode captured UI scene: {error}")))?;
    source.scene_sha256 = fullmag_session::canonical_json_sha256(&scene);
    source.source_sha256 = fullmag_session::hex_sha256(&bytes);
    source.byte_count = bytes.len();
    Ok(source)
}

/// Persistence may keep an authoring-valid scene with no enabled physics.
/// Such a document has no executable source yet; runtime synchronization stays strict.
pub(crate) fn try_render_scene_document_for_persistence(
    repo_root: &Path,
    workspace_root: &Path,
    output_path: &Path,
    scene_document: &SceneDocument,
) -> Result<Option<ScriptSyncResponse>, ApiError> {
    let response = render_scene_document_via_python_helper_with_policy(
        repo_root,
        workspace_root,
        output_path,
        scene_document,
        PythonHelperOutputPolicy::Bounded { workspace_root },
        true,
    )?;
    if response.written {
        return Ok(Some(response));
    }
    if response.bytes_written != 0 || output_path.exists() {
        return Err(ApiError::internal(
            "incomplete authoring render unexpectedly produced executable source",
        ));
    }
    Ok(None)
}

struct TemporaryFileGuard(PathBuf);

impl Drop for TemporaryFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn scene_render_rejected_as_incomplete(exit_code: Option<i32>, stdout: &[u8]) -> bool {
    if exit_code != Some(2) {
        return false;
    }
    serde_json::from_slice::<Value>(stdout).ok().is_some_and(|value| {
        value.as_object().is_some_and(|envelope| {
            envelope.len() == 2
                && envelope.get("schema").and_then(Value::as_str)
                    == Some("fullmag.scene-render-rejection.v1")
                && envelope.get("code").and_then(Value::as_str) == Some("incomplete_physics")
        })
    })
}

fn render_scene_document_via_python_helper_with_policy(
    repo_root: &Path,
    workspace_root: &Path,
    output_path: &Path,
    scene_document: &SceneDocument,
    policy: PythonHelperOutputPolicy<'_>,
    allow_incomplete: bool,
) -> Result<ScriptSyncResponse, ApiError> {
    std::fs::create_dir_all(workspace_root)
        .map_err(|error| ApiError::internal(format!("failed to prepare workspace: {}", error)))?;
    let scene_path = workspace_root.join(format!("scene-export-{}.json", uuid_v4_hex()));
    let _scene_guard = TemporaryFileGuard(scene_path.clone());
    let scene_body = serde_json::to_string_pretty(scene_document).map_err(|error| {
        ApiError::internal(format!("failed to serialize SceneDocument: {}", error))
    })?;
    std::fs::write(&scene_path, scene_body).map_err(|error| {
        ApiError::internal(format!("failed to persist SceneDocument: {}", error))
    })?;
    let mut helper_args = vec![
        "-m".to_string(),
        "fullmag.runtime.helper".to_string(),
        "render-scene-document".to_string(),
        "--scene-json".to_string(),
        scene_path.display().to_string(),
        "--output".to_string(),
        output_path.display().to_string(),
    ];
    if allow_incomplete {
        helper_args.push("--allow-incomplete".to_string());
    }
    let output = run_python_helper_with_policy(repo_root, &helper_args, policy);
    let output = output?;
    if !output.status.success() {
        if scene_render_rejected_as_incomplete(output.status.code(), &output.stdout) {
            return Err(ApiError::bad_request(
                "scene_incomplete_physics: Enable an interaction or material anisotropy before preparing this model for execution.",
            ));
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ApiError::internal(format!(
            "python SceneDocument render helper failed: {}",
            stderr.trim()
        )));
    }
    serde_json::from_slice::<ScriptSyncResponse>(&output.stdout).map_err(|error| {
        ApiError::internal(format!(
            "failed to deserialize SceneDocument render response: {}",
            error
        ))
    })
}

/// The ready antennas of `fullmag.antennas` (function, summary, arguments),
/// read from the Python registry.
pub(crate) fn ready_antennas_via_python_helper(repo_root: &Path) -> Result<Value, ApiError> {
    let helper_args = vec![
        "-m".to_string(),
        "fullmag.runtime.helper".to_string(),
        "ready-antennas".to_string(),
    ];
    let output = run_python_helper(repo_root, &helper_args)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ApiError::internal(format!(
            "python ready-antenna registry helper failed: {}",
            stderr.trim()
        )));
    }
    serde_json::from_slice::<Value>(&output.stdout).map_err(|error| {
        ApiError::internal(format!(
            "failed to deserialize the ready-antenna registry: {error}"
        ))
    })
}

/// The mask terms of one ready-antenna call (`fullmag.antennas.rebuild`): the
/// function is called again in Python with the given arguments. A rejected
/// call (unknown antenna or argument, bad value) is a 400.
pub(crate) fn rebuild_ready_antenna_terms_via_python_helper(
    repo_root: &Path,
    function: &str,
    arguments: &std::collections::BTreeMap<String, f64>,
) -> Result<Vec<fullmag_ir::MaskTermIR>, ApiError> {
    let arguments_json = serde_json::to_string(arguments).map_err(|error| {
        ApiError::bad_request(format!("invalid ready-antenna arguments: {error}"))
    })?;
    let helper_args = vec![
        "-m".to_string(),
        "fullmag.runtime.helper".to_string(),
        "rebuild-ready-antenna".to_string(),
        "--function".to_string(),
        function.to_string(),
        "--arguments-json".to_string(),
        arguments_json,
    ];
    let output = run_python_helper(repo_root, &helper_args)?;
    if output.status.code() == Some(3) {
        let message = serde_json::from_slice::<Value>(&output.stdout)
            .ok()
            .and_then(|value| value.get("message").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| "the ready antenna rejected the call".to_string());
        return Err(ApiError::bad_request(format!(
            "ready_antenna_rejected: {message}"
        )));
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ApiError::internal(format!(
            "python ready-antenna helper failed: {}",
            stderr.trim()
        )));
    }
    #[derive(serde::Deserialize)]
    struct Terms {
        terms: Vec<fullmag_ir::MaskTermIR>,
    }
    serde_json::from_slice::<Terms>(&output.stdout)
        .map(|value| value.terms)
        .map_err(|error| {
            ApiError::internal(format!(
                "failed to deserialize the ready-antenna terms: {error}"
            ))
        })
}

pub(crate) fn load_scene_document_state(
    repo_root: &Path,
    _workspace_root: &Path,
    script_path: &Path,
) -> Result<SceneDocument, ApiError> {
    let helper_args = vec![
        "-m".to_string(),
        "fullmag.runtime.helper".to_string(),
        "export-scene-document".to_string(),
        "--script".to_string(),
        script_path.display().to_string(),
    ];
    let output = run_python_helper(repo_root, &helper_args)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ApiError::internal(format!(
            "python scene document helper failed: {}",
            stderr.trim()
        )));
    }
    serde_json::from_slice::<SceneDocument>(&output.stdout).map_err(|error| {
        ApiError::internal(format!(
            "failed to deserialize scene document response: {}",
            error
        ))
    })
}

struct PrivateHelperDirGuard(PathBuf);

impl Drop for PrivateHelperDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Output of `export-scene-document --source-snapshot --with-provenance`.
pub(crate) struct ExportedSceneSnapshot {
    pub scene_document: SceneDocument,
    pub runtime_trace: Vec<fullmag_script_cst::RuntimeCallSite>,
    pub runtime_dependencies: Vec<String>,
}

/// Execute `python -m fullmag.runtime.helper export-scene-document --script <logical>
/// --source-snapshot <tmp> --with-provenance` without modifying any user file on disk.
/// Preserves `logical_script_path.parent()` for relative imports and STL asset resolution.
pub(crate) fn export_scene_document_from_source_snapshot(
    repo_root: &Path,
    workspace_root: &Path,
    logical_script_path: &Path,
    source_bytes: &[u8],
) -> Result<ExportedSceneSnapshot, ApiError> {
    export_scene_document_from_source_snapshot_with_session_dir(
        repo_root,
        workspace_root,
        logical_script_path,
        source_bytes,
        None,
    )
}

pub(crate) fn export_scene_document_from_source_snapshot_with_session_dir(
    repo_root: &Path,
    workspace_root: &Path,
    logical_script_path: &Path,
    source_bytes: &[u8],
    session_dir: Option<&Path>,
) -> Result<ExportedSceneSnapshot, ApiError> {
    fs::create_dir_all(workspace_root).map_err(|error| {
        ApiError::internal(format!("failed to prepare script apply workspace: {error}"))
    })?;
    let private_dir = workspace_root.join(format!(".fullmag-script-apply-{}", uuid_v4_hex()));
    fs::create_dir(&private_dir).map_err(|error| {
        ApiError::internal(format!(
            "failed to create private script apply directory: {error}"
        ))
    })?;
    let _guard = PrivateHelperDirGuard(private_dir.clone());
    let snapshot_path = private_dir.join("source_snapshot.py");
    fs::write(&snapshot_path, source_bytes).map_err(|error| {
        ApiError::internal(format!("failed to stage source snapshot: {error}"))
    })?;

    let helper_args = vec![
        "-m".to_string(),
        "fullmag.runtime.helper".to_string(),
        "export-scene-document".to_string(),
        "--script".to_string(),
        logical_script_path.display().to_string(),
        "--source-snapshot".to_string(),
        snapshot_path.display().to_string(),
        "--with-provenance".to_string(),
    ];
    let session_ctx = resolve_python_session_context(logical_script_path, None, session_dir);
    let output = run_python_helper_with_context(
        repo_root,
        &helper_args,
        PythonHelperOutputPolicy::Bounded {
            workspace_root: &private_dir,
        },
        session_ctx,
    )?;
    if output.status.code() == Some(2) {
        let stdout_str = String::from_utf8_lossy(&output.stdout);
        let rejection = stdout_str
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .and_then(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|value| {
                value.get("schema").and_then(Value::as_str)
                    == Some("fullmag.script-load-rejection.v1")
            });
        if let Some(envelope) = rejection {
            let message = envelope
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("script execution failed");
            let error_type = envelope
                .get("error_type")
                .and_then(Value::as_str)
                .unwrap_or("ScriptError");
            let script_line = envelope.get("script_line").and_then(Value::as_u64);
            let detail = match script_line {
                Some(line) => format!("{error_type} at line {line}: {message}"),
                None => format!("{error_type}: {message}"),
            };
            return Err(ApiError::unprocessable_with_code("script_load_failed", detail));
        }
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ApiError::unprocessable_with_code(
            "script_load_failed",
            format!("python export-scene-document helper failed: {}", stderr.trim()),
        ));
    }

    // The script may print to stdout before `helper.py` emits the final JSON line.
    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let json_line = stdout_str
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .ok_or_else(|| {
            ApiError::internal("export-scene-document produced empty stdout")
        })?;
    let mut payload: Value = serde_json::from_str(json_line).map_err(|error| {
        ApiError::internal(format!(
            "failed to parse export-scene-document JSON payload: {error}"
        ))
    })?;
    let runtime_trace: Vec<fullmag_script_cst::RuntimeCallSite> = payload
        .as_object_mut()
        .and_then(|obj| obj.remove("provenance_trace"))
        .map(|trace_value| {
            serde_json::from_value(trace_value).map_err(|error| {
                ApiError::internal(format!(
                    "failed to deserialize provenance_trace from export-scene-document: {error}"
                ))
            })
        })
        .transpose()?
        .unwrap_or_default();
    let runtime_dependencies: Vec<String> = payload
        .as_object_mut()
        .and_then(|obj| obj.remove("runtime_dependencies"))
        .map(|deps_value| {
            serde_json::from_value(deps_value).map_err(|error| {
                ApiError::internal(format!(
                    "failed to deserialize runtime_dependencies from export-scene-document: {error}"
                ))
            })
        })
        .transpose()?
        .unwrap_or_default();
    let scene_document: SceneDocument = serde_json::from_value(payload).map_err(|error| {
        ApiError::internal(format!(
            "failed to deserialize SceneDocument from export-scene-document: {error}"
        ))
    })?;
    Ok(ExportedSceneSnapshot {
        scene_document,
        runtime_trace,
        runtime_dependencies,
    })
}

/// Execute `python -m fullmag.runtime.helper render-domain-fragment` in a bounded
/// private temp directory (passing payload & style JSON via files to respect
/// `helper.py`'s single-stdin rule) and return the rendered Python fragment text.
pub(crate) fn run_render_domain_fragment_helper(
    repo_root: &Path,
    workspace_root: &Path,
    domain: &str,
    payload: &Value,
    surface: &str,
    style: &Value,
) -> Result<String, String> {
    fs::create_dir_all(workspace_root)
        .map_err(|error| format!("failed to prepare fragment workspace: {error}"))?;
    let private_dir = workspace_root.join(format!(".fullmag-fragment-{}", uuid_v4_hex()));
    fs::create_dir(&private_dir)
        .map_err(|error| format!("failed to create fragment workspace: {error}"))?;
    let _guard = PrivateHelperDirGuard(private_dir.clone());
    let payload_path = private_dir.join("payload.json");
    let style_path = private_dir.join("style.json");
    let payload_bytes = serde_json::to_vec(payload)
        .map_err(|error| format!("failed to encode fragment payload JSON: {error}"))?;
    let style_bytes = serde_json::to_vec(style)
        .map_err(|error| format!("failed to encode fragment style JSON: {error}"))?;
    fs::write(&payload_path, payload_bytes)
        .map_err(|error| format!("failed to write fragment payload JSON: {error}"))?;
    fs::write(&style_path, style_bytes)
        .map_err(|error| format!("failed to write fragment style JSON: {error}"))?;

    let helper_args = vec![
        "-m".to_string(),
        "fullmag.runtime.helper".to_string(),
        "render-domain-fragment".to_string(),
        "--domain".to_string(),
        domain.to_string(),
        "--payload-json".to_string(),
        payload_path.display().to_string(),
        "--surface".to_string(),
        surface.to_string(),
        "--style-json".to_string(),
        style_path.display().to_string(),
    ];
    let output = run_python_helper_bounded(repo_root, &private_dir, &helper_args)
        .map_err(|error| error.message)?;
    if output.status.code() == Some(3) {
        let message = serde_json::from_slice::<Value>(&output.stdout)
            .ok()
            .and_then(|value| {
                value
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| format!("domain fragment `{domain}` rejected by helper"));
        return Err(message);
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "render-domain-fragment `{domain}` failed: {}",
            stderr.trim()
        ));
    }
    #[derive(serde::Deserialize)]
    struct FragmentPayload {
        code: String,
    }
    serde_json::from_slice::<FragmentPayload>(&output.stdout)
        .map(|parsed| parsed.code)
        .map_err(|error| format!("failed to parse render-domain-fragment output: {error}"))
}

pub(crate) fn scene_document_to_problem_ir(
    repo_root: &Path,
    workspace_root: &Path,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
) -> Result<fullmag_ir::ProblemIR, ApiError> {
    requested_execution
        .validate()
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    if !matches!(requested_execution.backend.as_str(), "auto" | "fdm") {
        return Err(ApiError::bad_request(
            "current live preparation materialization supports requested backend 'fdm' or 'auto'",
        ));
    }
    let problem = scene_document_to_authored_problem_ir(
        repo_root,
        workspace_root,
        scene_document,
        requested_execution,
    )?;
    let problem =
        fullmag_application::bind_declared_execution(&problem, vec![]).map_err(|error| {
            ApiError::bad_request(format!(
                "declared execution profile could not be bound: {error}"
            ))
        })?;
    problem.validate().map_err(|errors| {
        ApiError::internal(format!(
            "canonical SceneDocument lowering produced invalid ProblemIR: {}",
            errors.join("; ")
        ))
    })?;
    Ok(problem)
}

/// Capture canonical authored IR without resolving its declared profile.
/// Whole-Study callers must bind the published catalogue exactly once through
/// the application materializer. This does not generate per-step inputs or
/// evaluate host admission, and the caller owns the captured source/asset root.
/// Validation/binding remain at the caller's existing materialization boundary.
pub(crate) fn scene_document_to_authored_problem_ir(
    repo_root: &Path,
    workspace_root: &Path,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
) -> Result<fullmag_ir::ProblemIR, ApiError> {
    scene_document_to_authored_problem_ir_with_asset_root(
        repo_root, workspace_root, None, scene_document, requested_execution,
    )
}

pub(crate) fn scene_document_to_authored_problem_ir_with_asset_root(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
) -> Result<fullmag_ir::ProblemIR, ApiError> {
    capture_authored_scene_with_asset_root(
        repo_root, workspace_root, asset_root, scene_document, requested_execution,
        SceneCaptureKind::ProblemIr, None,
    )
}

/// Prepare a concrete solver study without replaying a stage's physical
/// mutations into the workspace used by Build Mesh or magnetization Apply.
pub(crate) fn scene_document_to_preparation_problem_ir_with_asset_root(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
) -> Result<fullmag_ir::ProblemIR, ApiError> {
    let problem = scene_document_to_authored_problem_ir_with_asset_root(
        repo_root, workspace_root, asset_root, scene_document, requested_execution,
    )?;
    let lagrange_carrier = problem.requests_lagrange_consistent()
        && matches!(problem.study, fullmag_ir::StudyIR::TimeEvolution { .. });
    if !lagrange_carrier && !fullmag_ir::bb_pipeline::is_gpu_bb_pipeline_carrier(&problem) {
        return Ok(problem);
    }
    let config = scene_document_to_authored_script_config_with_asset_root(
        repo_root, workspace_root, asset_root, scene_document, requested_execution,
    )?;
    let stages = materialize_scene_document_stages(config)?;
    if lagrange_carrier {
        return lagrange_preparation_study(problem, &stages);
    }
    gpu_bb_preparation_study(problem, &stages)
}

fn lagrange_preparation_study(
    mut problem: fullmag_ir::ProblemIR,
    stages: &[fullmag_application::script_stage_contract::ResolvedScriptStage],
) -> Result<fullmag_ir::ProblemIR, ApiError> {
    // A flat workspace uses an inert time study before materialization.
    // Preparation must keep the original geometry, materials and initial m.
    let first = stages.first().filter(|stage| {
        stage.action.is_none() && stage.ir.requests_lagrange_consistent()
            && matches!(&stage.ir.study, fullmag_ir::StudyIR::Relaxation {
                algorithm: fullmag_ir::RelaxationAlgorithmIR::TangentNewton, ..
            })
    }).ok_or_else(|| ApiError::unprocessable(
        "Lagrange P2 preparation requires a leading tangent_newton relaxation",
    ))?;
    problem.study = first.ir.study.clone();
    problem.validate().map_err(|errors| ApiError::unprocessable(errors.join("; ")))?;
    Ok(problem)
}

fn gpu_bb_preparation_study(
    mut problem: fullmag_ir::ProblemIR,
    stages: &[fullmag_application::script_stage_contract::ResolvedScriptStage],
) -> Result<fullmag_ir::ProblemIR, ApiError> {
    if !fullmag_ir::bb_pipeline::is_gpu_bb_pipeline_carrier(&problem) || stages.is_empty()
        || stages.iter().any(|stage| stage.action.is_some() || !matches!(
            &stage.ir.study, fullmag_ir::StudyIR::Relaxation {
                algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb, ..
            }
        ))
    {
        return Err(ApiError::unprocessable("GPU BB preparation requires a validated BB-only pipeline"));
    }
    // Only study controls are borrowed. In particular, magnetization assignment
    // payloads captured on the first stage must not change this base model.
    problem.study = stages[0].ir.study.clone();
    problem.validate().map_err(|errors| ApiError::unprocessable(errors.join("; ")))?;
    Ok(problem)
}

/// Capture the immutable ProblemIR inputs for a canonical StudyPlan.
///
/// A live v2 accepted run must preserve the authored stage identity and its
/// physical study kind.  The legacy `scene_document_to_problem_ir` helper is
/// intentionally narrower and rejects FEM; accepted execution therefore uses
/// the prepared stage materializer, then binds each authored stage through the
/// application Study materializer. Geometry/lead assets are materialized only
/// for this accepted-execution boundary; no profile or host capability is
/// inferred here.
#[cfg(test)]
pub(crate) fn scene_document_to_study_execution_inputs(
    repo_root: &Path,
    workspace_root: &Path,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
    study: &StudyPlan,
) -> Result<Vec<fullmag_application::StudyStepExecutionInput>, ApiError> {
    scene_document_to_study_execution_inputs_with_asset_root(
        repo_root,
        workspace_root,
        None,
        scene_document,
        requested_execution,
        study,
    )
}

/// As above, but allow a trusted startup caller to resolve relative imported
/// assets from the immutable script's parent while keeping generated files in
/// the writable workspace root. `None` preserves the existing workspace-root
/// fallback for callers that do not have a script source root.
#[cfg(test)]
pub(crate) fn scene_document_to_study_execution_inputs_with_asset_root(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
    study: &StudyPlan,
) -> Result<Vec<fullmag_application::StudyStepExecutionInput>, ApiError> {
    scene_document_to_study_execution_inputs_with_asset_root_and_progress(
        repo_root,
        workspace_root,
        asset_root,
        scene_document,
        requested_execution,
        study,
        None,
    )
}

pub(crate) fn scene_document_to_study_execution_inputs_with_asset_root_and_progress(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
    study: &StudyPlan,
    progress_sender: Option<&tokio::sync::mpsc::Sender<PythonHelperProgress>>,
) -> Result<Vec<fullmag_application::StudyStepExecutionInput>, ApiError> {
    requested_execution
        .validate()
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    let stages = scene_document_to_prepared_stages_with_asset_root(
        repo_root,
        workspace_root,
        asset_root,
        scene_document,
        requested_execution,
        progress_sender,
    )?;
    study_execution_inputs_from_stages(&stages, scene_document, study)
}

/// Execute verified `S2_applied` Python source bytes directly through
/// `python -m fullmag.runtime.helper export-run-config --script <logical> --source-snapshot <tmp>`
/// without regenerating from `SceneDocument` or touching the user's file on disk (ADR 0091 Option 1A).
/// Preserves `asset_root` for relative imports and STL assets with `fullmag-py/src` ordered
/// before `asset_root` on `PYTHONPATH`, and verifies exact SHA-256 identity before and after execution.
pub(crate) fn applied_script_source_to_run_config(
    repo_root: &Path,
    workspace_root: &Path,
    logical_script_path: &Path,
    asset_root: Option<&Path>,
    source_bytes: &[u8],
    expected_source_sha256: &str,
    requested_execution: &fullmag_application::RequestedExecution,
    progress_sender: Option<&tokio::sync::mpsc::Sender<PythonHelperProgress>>,
) -> Result<fullmag_application::script_stage_contract::ScriptExecutionConfig, ApiError> {
    applied_script_source_to_run_config_with_session_dir(
        repo_root,
        workspace_root,
        logical_script_path,
        asset_root,
        None,
        source_bytes,
        expected_source_sha256,
        requested_execution,
        progress_sender,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn applied_script_source_to_run_config_with_session_dir(
    repo_root: &Path,
    workspace_root: &Path,
    logical_script_path: &Path,
    asset_root: Option<&Path>,
    session_dir: Option<&Path>,
    source_bytes: &[u8],
    expected_source_sha256: &str,
    requested_execution: &fullmag_application::RequestedExecution,
    progress_sender: Option<&tokio::sync::mpsc::Sender<PythonHelperProgress>>,
) -> Result<fullmag_application::script_stage_contract::ScriptExecutionConfig, ApiError> {
    requested_execution
        .validate()
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    let initial_sha = sha256_hex(source_bytes);
    if initial_sha != expected_source_sha256 {
        return Err(ApiError::conflict_with_code(
            "accepted_script_source_changed",
            format!(
                "applied script bytes hash ({initial_sha}) does not match expected source_sha256 ({expected_source_sha256})"
            ),
        ));
    }

    fs::create_dir_all(workspace_root).map_err(|error| {
        ApiError::internal(format!(
            "failed to prepare applied-script compute workspace: {error}"
        ))
    })?;
    let private_dir = workspace_root.join(format!(".fullmag-applied-compute-{}", uuid_v4_hex()));
    fs::create_dir(&private_dir).map_err(|error| {
        ApiError::internal(format!(
            "failed to create private applied-script compute directory: {error}"
        ))
    })?;
    let _guard = PrivateHelperDirGuard(private_dir.clone());
    let snapshot_path = private_dir.join("source_snapshot.py");
    fs::write(&snapshot_path, source_bytes).map_err(|error| {
        ApiError::internal(format!("failed to stage applied script snapshot: {error}"))
    })?;
    let staged_sha = fs::read(&snapshot_path)
        .map(|bytes| sha256_hex(&bytes))
        .map_err(|error| {
            ApiError::internal(format!("failed to verify staged applied script snapshot: {error}"))
        })?;
    if staged_sha != expected_source_sha256 {
        return Err(ApiError::conflict_with_code(
            "accepted_script_source_changed",
            "staged applied script snapshot hash drifted before execution",
        ));
    }

    let mut helper_args = vec![
        "-m".to_string(),
        "fullmag.runtime.helper".to_string(),
        "export-run-config".to_string(),
        "--script".to_string(),
        logical_script_path.display().to_string(),
        "--source-snapshot".to_string(),
        snapshot_path.display().to_string(),
        "--backend".to_string(),
        requested_execution.backend.clone(),
        "--mode".to_string(),
        requested_execution.mode.clone(),
        "--precision".to_string(),
        requested_execution.precision.clone(),
    ];
    let normalized_device = requested_execution.device.trim().to_ascii_lowercase();
    if matches!(normalized_device.as_str(), "cpu" | "gpu") {
        helper_args.push("--runtime-device".to_string());
        helper_args.push(normalized_device);
    }

    let session_ctx = resolve_python_session_context(logical_script_path, asset_root, session_dir);
    let policy = match progress_sender {
        Some(sender) => PythonHelperOutputPolicy::Progress { sender },
        None => PythonHelperOutputPolicy::BoundedAppliedRunConfig {
            workspace_root: &private_dir,
        },
    };
    let output = run_python_helper_with_context(repo_root, &helper_args, policy, session_ctx)?;

    let post_sha = fs::read(&snapshot_path)
        .map(|bytes| sha256_hex(&bytes))
        .map_err(|error| {
            ApiError::internal(format!(
                "failed to re-verify staged applied script snapshot after execution: {error}"
            ))
        })?;
    if post_sha != expected_source_sha256 {
        return Err(ApiError::conflict_with_code(
            "accepted_script_source_changed",
            "staged applied script snapshot changed during execution",
        ));
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ApiError::unprocessable_with_code(
            "applied_script_execution_failed",
            format!("direct S2_applied export-run-config failed: {}", stderr.trim()),
        ));
    }

    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let json_line = stdout_str
        .lines()
        .rev()
        .find(|line| {
            let trimmed = line.trim();
            trimmed.starts_with('{') && trimmed.ends_with('}')
        })
        .ok_or_else(|| {
            ApiError::internal("direct S2_applied export-run-config produced no JSON payload")
        })?;
    let mut config: fullmag_application::script_stage_contract::ScriptExecutionConfig =
        serde_json::from_str(json_line).map_err(|error| {
            ApiError::internal(format!(
                "failed to deserialize direct S2_applied ScriptExecutionConfig: {error}"
            ))
        })?;
    config.ir.problem_meta.source_hash = Some(expected_source_sha256.to_string());
    for stage in &mut config.stages {
        stage.ir.problem_meta.source_hash = Some(expected_source_sha256.to_string());
    }
    Ok(config)
}

pub(crate) fn applied_script_source_to_study_execution_inputs(
    repo_root: &Path,
    workspace_root: &Path,
    logical_script_path: &Path,
    asset_root: Option<&Path>,
    source_bytes: &[u8],
    expected_source_sha256: &str,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
    study: &StudyPlan,
    progress_sender: Option<&tokio::sync::mpsc::Sender<PythonHelperProgress>>,
) -> Result<
    (
        Vec<fullmag_application::StudyStepExecutionInput>,
        fullmag_application::script_stage_contract::ScriptExecutionConfig,
    ),
    ApiError,
> {
    applied_script_source_to_study_execution_inputs_with_session_dir(
        repo_root,
        workspace_root,
        logical_script_path,
        asset_root,
        None,
        source_bytes,
        expected_source_sha256,
        scene_document,
        requested_execution,
        study,
        progress_sender,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn applied_script_source_to_study_execution_inputs_with_session_dir(
    repo_root: &Path,
    workspace_root: &Path,
    logical_script_path: &Path,
    asset_root: Option<&Path>,
    session_dir: Option<&Path>,
    source_bytes: &[u8],
    expected_source_sha256: &str,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
    study: &StudyPlan,
    progress_sender: Option<&tokio::sync::mpsc::Sender<PythonHelperProgress>>,
) -> Result<
    (
        Vec<fullmag_application::StudyStepExecutionInput>,
        fullmag_application::script_stage_contract::ScriptExecutionConfig,
    ),
    ApiError,
> {
    let config = applied_script_source_to_run_config_with_session_dir(
        repo_root,
        workspace_root,
        logical_script_path,
        asset_root,
        session_dir,
        source_bytes,
        expected_source_sha256,
        requested_execution,
        progress_sender,
    )?;
    let stages = materialize_scene_document_stages(config.clone())?;
    let mut inputs = study_execution_inputs_from_direct_script_stages(&stages, scene_document, study)?;
    for input in &mut inputs {
        input.problem.problem_meta.source_hash = Some(expected_source_sha256.to_string());
    }
    Ok((inputs, config))
}

/// Match solver stages exported directly from `S2_applied` (`export-run-config`)
/// against enabled `StudyPlan` steps, while preserving any post-stage `SaveState`
/// checkpoint actions (`study.stages.add_save_state(...)`, emitted by MuMax3
/// imports) on their preceding physical solver stage's `ProblemIR` metadata
/// (alongside the named `StudyPortDataKind::State` output port attached by
/// `select_scene_pipeline_tasks`). Unlike `export-scene-config`, direct script
/// export identifies authored stages via `runtime_metadata["active_stage_id"]`
/// even when `study.source_pipeline_version` is `"study_pipeline.v1"`.
fn study_execution_inputs_from_direct_script_stages(
    stages: &[fullmag_application::script_stage_contract::ResolvedScriptStage],
    scene_document: &SceneDocument,
    study: &StudyPlan,
) -> Result<Vec<fullmag_application::StudyStepExecutionInput>, ApiError> {
    use fullmag_application::script_stage_contract::ResolvedScriptStageAction;

    let enabled_steps: Vec<_> = study.steps.iter().filter(|step| step.enabled).collect();
    let mut solver_stages: Vec<&fullmag_application::script_stage_contract::ResolvedScriptStage> =
        Vec::new();
    let mut save_actions_by_solver: Vec<Vec<Value>> = Vec::new();
    for stage in stages {
        match &stage.action {
            None => {
                solver_stages.push(stage);
                save_actions_by_solver.push(Vec::new());
            }
            Some(ResolvedScriptStageAction::SaveState {
                artifact_name,
                format,
                dataset,
            }) => {
                if let Some(actions) = save_actions_by_solver.last_mut() {
                    let mut entry = serde_json::Map::new();
                    entry.insert("kind".to_string(), Value::String("save_state".to_string()));
                    entry.insert(
                        "artifact_name".to_string(),
                        Value::String(artifact_name.clone()),
                    );
                    if let Some(fmt) = format {
                        entry.insert("format".to_string(), Value::String(fmt.clone()));
                    }
                    if let Some(ds) = dataset {
                        entry.insert("dataset".to_string(), Value::String(ds.clone()));
                    }
                    actions.push(Value::Object(entry));
                }
            }
            Some(_) => {}
        }
    }
    let single_solver_idx = if enabled_steps.len() == 1 && solver_stages.len() == 1 {
        Some(0usize)
    } else {
        None
    };

    enabled_steps
        .into_iter()
        .map(|step| {
            let matches: Vec<usize> = solver_stages
                .iter()
                .enumerate()
                .filter(|(_, stage)| {
                    if let Some(provenance) = &stage.provenance {
                        provenance.authored_step_id == step.step_id
                    } else {
                        stage
                            .ir
                            .problem_meta
                            .runtime_metadata
                            .get("active_stage_id")
                            .and_then(Value::as_str)
                            == Some(step.step_id.as_str())
                    }
                })
                .map(|(idx, _)| idx)
                .collect();
            let solver_idx = if matches.len() == 1 {
                matches[0]
            } else if matches.is_empty() {
                single_solver_idx.ok_or_else(|| {
                    ApiError::unprocessable(format!(
                        "accepted study step `{}` has no authored solver stage in direct S2_applied export",
                        step.step_id
                    ))
                })?
            } else {
                return Err(ApiError::unprocessable(format!(
                    "accepted study step `{}` expands to multiple solver stages in direct S2_applied export",
                    step.step_id
                )));
            };
            let stage = solver_stages[solver_idx];
            let mut problem = stage.ir.clone();
            if let Some(actions) = save_actions_by_solver
                .get(solver_idx)
                .filter(|items| !items.is_empty())
            {
                problem.problem_meta.runtime_metadata.insert(
                    "post_stage_save_state_actions".to_string(),
                    Value::Array(actions.clone()),
                );
            }
            problem
                .validate_before_execution_profile_binding()
                .map_err(|errors| {
                    ApiError::unprocessable(format!(
                        "accepted study step `{}` produced invalid ProblemIR: {}",
                        step.step_id,
                        errors.join("; ")
                    ))
                })?;
            Ok(fullmag_application::StudyStepExecutionInput {
                step_id: step.step_id.clone(),
                problem,
                layers: scene_document.study.execution_layers.clone(),
            })
        })
        .collect()
}

/// Keep the authored tree available for sequential materialization. Its
/// configuration nodes have already taken effect in each resulting ProblemIR
/// by the time a worker sees that physical input. Post-stage `SaveState`
/// checkpoints (e.g. MuMax3 `add_run` + `add_save_state`) are folded onto the
/// immediately preceding physical `Run`/`Relax` step as a declared typed
/// `StudyPortDataKind::State` output port so `accepted_study_worker` persists
/// the named checkpoint artifact into CAS without attempting to lower
/// `SaveState` as a separate solver step.
pub(crate) fn select_scene_pipeline_tasks(study: &mut StudyPlan) -> Result<(), ApiError> {
    use fullmag_authoring::{
        StudyOutputPort, StudyPortDataKind, StudyPrimitiveStageKind, StudyStepKind,
    };
    let has_pipeline = study.source_pipeline_version.is_some();
    let mut last_physical_idx: Option<usize> = None;
    for idx in 0..study.steps.len() {
        let is_group = matches!(&study.steps[idx].kind, StudyStepKind::Group { .. });
        let is_input_config = matches!(
            &study.steps[idx].kind,
            StudyStepKind::Primitive { stage_kind }
                if stage_kind.is_pipeline_input_configuration()
        );
        // Input-configuration stages (e.g. `add_field_drive`, `set_field`,
        // `table_autosave`, `autosave`) configure subsequent physical solver
        // stages during sequential materialization and never require an
        // independent worker task — regardless of whether the study came from
        // `study_pipeline` or UI-authored `scene.study.stages`.
        if (has_pipeline && is_group) || is_input_config {
            study.steps[idx].enabled = false;
            continue;
        }
        if !study.steps[idx].enabled {
            continue;
        }
        match &study.steps[idx].kind {
            StudyStepKind::Primitive {
                stage_kind: StudyPrimitiveStageKind::Run | StudyPrimitiveStageKind::Relax,
            } => {
                last_physical_idx = Some(idx);
            }
            StudyStepKind::Primitive {
                stage_kind: StudyPrimitiveStageKind::SaveState,
            } => {
                let Some(prev_idx) = last_physical_idx else {
                    return Err(ApiError::unprocessable_with_code(
                        "accepted_save_state_missing_predecessor",
                        format!(
                            "save_state step `{}` must follow an enabled Run or Relax stage",
                            study.steps[idx].step_id
                        ),
                    ));
                };
                let artifact_name = study.steps[idx]
                    .legacy_payload
                    .as_ref()
                    .and_then(|payload| payload.get("artifact_name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .unwrap_or("state_snapshot")
                    .to_string();
                if let Err(error) =
                    fullmag_session::repository_path::validate_store_id(&artifact_name)
                {
                    return Err(ApiError::unprocessable_with_code(
                        "accepted_save_state_artifact_invalid",
                        format!(
                            "save_state step `{}` has invalid artifact_name `{artifact_name}`: {error}",
                            study.steps[idx].step_id
                        ),
                    ));
                }
                if artifact_name == crate::study_execution_contract::FINAL_STATE_PORT {
                    return Err(ApiError::unprocessable_with_code(
                        "accepted_save_state_artifact_conflict",
                        format!(
                            "save_state step `{}` artifact_name `{artifact_name}` collides with reserved `final_state` output port",
                            study.steps[idx].step_id
                        ),
                    ));
                }
                crate::live_accepted_continuation::declare_final_state_output(
                    &mut study.steps[prev_idx],
                );
                if study.steps[prev_idx]
                    .outputs
                    .iter()
                    .any(|port| port.port_id == artifact_name)
                {
                    return Err(ApiError::unprocessable_with_code(
                        "accepted_save_state_artifact_conflict",
                        format!(
                            "duplicate save_state artifact_name `{artifact_name}` on stage `{}`",
                            study.steps[prev_idx].step_id
                        ),
                    ));
                }
                study.steps[prev_idx].outputs.push(StudyOutputPort {
                    port_id: artifact_name,
                    data_kind: StudyPortDataKind::State,
                });
                study.steps[idx].enabled = false;
            }
            _ => {
                last_physical_idx = None;
            }
        }
    }
    Ok(())
}

fn study_execution_inputs_from_stages(
    stages: &[fullmag_application::script_stage_contract::ResolvedScriptStage],
    scene_document: &SceneDocument,
    study: &StudyPlan,
) -> Result<Vec<fullmag_application::StudyStepExecutionInput>, ApiError> {
    let enabled_steps = study.steps.iter().filter(|step| step.enabled);
    let flat_input = if study.source_pipeline_version.is_none() && enabled_steps.clone().count() == 1 {
        match stages {
            [stage] if stage.action.is_none() => Some(stage),
            _ => None,
        }
    } else {
        None
    };
    enabled_steps
        .map(|step| {
            let matches = stages
                .iter()
                .filter(|stage| stage.action.is_none())
                .filter(|stage| {
                    if let Some(provenance) = &stage.provenance {
                        provenance.authored_step_id == step.step_id
                    } else {
                        study.source_pipeline_version.is_none()
                            && stage.ir.problem_meta.runtime_metadata.get("active_stage_id")
                                .and_then(Value::as_str) == Some(step.step_id.as_str())
                    }
                })
                .collect::<Vec<_>>();
            let stage = if matches.len() == 1 {
                matches[0]
            } else if matches.is_empty() {
                flat_input.ok_or_else(|| ApiError::unprocessable(format!(
                    "accepted study step `{}` has no authored solver stage",
                    step.step_id
                )))?
            } else {
                return Err(ApiError::unprocessable(format!(
                    "accepted study step `{}` expands to multiple solver stages",
                    step.step_id
                )));
            };
            stage.ir.validate_before_execution_profile_binding().map_err(|errors| {
                ApiError::unprocessable(format!(
                    "accepted study step `{}` produced invalid ProblemIR: {}",
                    step.step_id,
                    errors.join("; ")
                ))
            })?;
            Ok(fullmag_application::StudyStepExecutionInput {
                step_id: step.step_id.clone(),
                problem: stage.ir.clone(),
                layers: scene_document.study.execution_layers.clone(),
            })
        })
        .collect()
}

pub(crate) fn try_reuse_live_geometry_for_study(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    scene: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
    study: &StudyPlan,
    asset: &fullmag_ir::FemDomainMeshAssetIR,
    provenance: &Value,
) -> Result<Option<Vec<fullmag_application::StudyStepExecutionInput>>, ApiError> {
    if !crate::live_geometry_mesh_build::can_qualify_live_geometry_reuse(scene, asset) {
        return Ok(None);
    }
    let config = scene_document_to_authored_script_config_with_asset_root(
        repo_root, workspace_root, asset_root, scene, requested_execution,
    )?;
    let stages = materialize_scene_document_stages(config)?;
    let mut inputs = study_execution_inputs_from_stages(&stages, scene, study)?;
    if !crate::live_geometry_mesh_build::bind_reused_geometry_to_inputs(
        repo_root, scene, asset, provenance, &mut inputs,
    )? {
        return Ok(None);
    }
    Ok(Some(inputs))
}

/// Capture actual authored stage IR/actions through the same Python helper as
/// script execution. This does not bind profiles or create execution readiness.
#[cfg(test)]
pub(crate) fn scene_document_to_authored_script_config(
    repo_root: &Path,
    workspace_root: &Path,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
) -> Result<fullmag_application::script_stage_contract::ScriptExecutionConfig, ApiError> {
    capture_authored_scene(
        repo_root,
        workspace_root,
        scene_document,
        requested_execution,
        SceneCaptureKind::ExecutionConfig,
    )
}

/// Project actual authored stages through the shared canonical producer.
/// Pure output-policy configuration is sufficient here: writer availability,
/// profile binding, state-port compilation and admission remain separate gates.
#[cfg(test)]
pub(crate) fn scene_document_to_authored_stages(
    repo_root: &Path,
    workspace_root: &Path,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
) -> Result<Vec<fullmag_application::script_stage_contract::ResolvedScriptStage>, ApiError> {
    let config = scene_document_to_authored_script_config(
        repo_root,
        workspace_root,
        scene_document,
        requested_execution,
    )?;
    materialize_scene_document_stages(config)
}

fn scene_document_to_prepared_stages_with_asset_root(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
    progress_sender: Option<&tokio::sync::mpsc::Sender<PythonHelperProgress>>,
) -> Result<Vec<fullmag_application::script_stage_contract::ResolvedScriptStage>, ApiError> {
    let config = scene_document_to_prepared_script_config_with_asset_root_and_progress(
        repo_root,
        workspace_root,
        asset_root,
        scene_document,
        requested_execution,
        progress_sender,
    )?;
    materialize_scene_document_stages(config)
}

fn materialize_scene_document_stages(
    config: fullmag_application::script_stage_contract::ScriptExecutionConfig,
) -> Result<Vec<fullmag_application::script_stage_contract::ResolvedScriptStage>, ApiError> {
    fullmag_application::script_stage_materialization::materialize_script_stages_with_output_policy_bounded(
        config,
        fullmag_ir::configure_project_autosave_policy,
        256,
    )
    .map_err(|error| {
        ApiError::bad_request(format!(
            "SceneDocument stage materialization failed: {error:#}"
        ))
    })
}

/// Explicit execution capture with canonical geometry and lead-input producers.
/// This returns the complete authored graph; selecting a source step, binding
/// profiles and proving mesh/solver readiness remain caller responsibilities.
#[cfg(test)]
pub(crate) fn scene_document_to_prepared_script_config(
    repo_root: &Path,
    workspace_root: &Path,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
) -> Result<fullmag_application::script_stage_contract::ScriptExecutionConfig, ApiError> {
    scene_document_to_prepared_script_config_with_asset_root(
        repo_root,
        workspace_root,
        None,
        scene_document,
        requested_execution,
    )
}

/// Prepared execution capture with an optional trusted source root. The
/// workspace root remains the destination for the temporary SceneDocument.
pub(crate) fn scene_document_to_prepared_script_config_with_asset_root(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
) -> Result<fullmag_application::script_stage_contract::ScriptExecutionConfig, ApiError> {
    scene_document_to_prepared_script_config_with_asset_root_and_progress(
        repo_root,
        workspace_root,
        asset_root,
        scene_document,
        requested_execution,
        None,
    )
}

fn scene_document_to_prepared_script_config_with_asset_root_and_progress(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
    progress_sender: Option<&tokio::sync::mpsc::Sender<PythonHelperProgress>>,
) -> Result<fullmag_application::script_stage_contract::ScriptExecutionConfig, ApiError> {
    capture_authored_scene_with_asset_root_and_progress(
        repo_root,
        workspace_root,
        asset_root,
        scene_document,
        requested_execution,
        SceneCaptureKind::PreparedExecutionConfig,
        None,
        progress_sender,
    )
}

/// Internal accepted-preparation handoff; the profile was bound by Rust before native geometry.
pub(crate) fn scene_document_to_bound_prepared_script_config_with_asset_root(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
    bound_problem: &fullmag_ir::ProblemIR,
) -> Result<fullmag_application::script_stage_contract::ScriptExecutionConfig, ApiError> {
    capture_authored_scene_with_asset_root(
        repo_root, workspace_root, asset_root, scene_document, requested_execution,
        SceneCaptureKind::PreparedExecutionConfig, Some(bound_problem),
    )
}

pub(crate) fn scene_document_to_authored_script_config_with_asset_root(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
) -> Result<fullmag_application::script_stage_contract::ScriptExecutionConfig, ApiError> {
    capture_authored_scene_with_asset_root(
        repo_root, workspace_root, asset_root, scene_document, requested_execution,
        SceneCaptureKind::ExecutionConfig, None,
    )
}

#[derive(Clone, Copy)]
enum SceneCaptureKind {
    ProblemIr,
    ExecutionConfig,
    PreparedExecutionConfig,
}

impl SceneCaptureKind {
    fn helper_command(self) -> &'static str {
        match self {
            Self::ProblemIr => "export-scene-ir",
            Self::ExecutionConfig | Self::PreparedExecutionConfig => "export-scene-config",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::ProblemIr => "ProblemIR",
            Self::ExecutionConfig | Self::PreparedExecutionConfig => "ScriptExecutionConfig",
        }
    }

    fn append_preparation_args(self, args: &mut Vec<String>) {
        if matches!(self, Self::PreparedExecutionConfig) {
            args.push("--materialize-geometry-assets".into());
        }
    }
}

#[cfg(test)]
fn capture_authored_scene<T: serde::de::DeserializeOwned>(
    repo_root: &Path,
    workspace_root: &Path,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
    kind: SceneCaptureKind,
) -> Result<T, ApiError> {
    capture_authored_scene_with_asset_root(
        repo_root,
        workspace_root,
        None,
        scene_document,
        requested_execution,
        kind,
        None,
    )
}

fn capture_authored_scene_with_asset_root<T: serde::de::DeserializeOwned>(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
    kind: SceneCaptureKind,
    bound_problem: Option<&fullmag_ir::ProblemIR>,
) -> Result<T, ApiError> {
    capture_authored_scene_with_asset_root_and_progress(
        repo_root,
        workspace_root,
        asset_root,
        scene_document,
        requested_execution,
        kind,
        bound_problem,
        None,
    )
}

fn capture_authored_scene_with_asset_root_and_progress<T: serde::de::DeserializeOwned>(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    scene_document: &SceneDocument,
    requested_execution: &fullmag_application::RequestedExecution,
    kind: SceneCaptureKind,
    bound_problem: Option<&fullmag_ir::ProblemIR>,
    progress_sender: Option<&tokio::sync::mpsc::Sender<PythonHelperProgress>>,
) -> Result<T, ApiError> {
    requested_execution
        .validate()
        .map_err(|error| ApiError::bad_request(error.to_string()))?;
    scene_document_problem_projection(scene_document)
        .map_err(|error| ApiError::bad_request(error.message))?;
    std::fs::create_dir_all(workspace_root)
        .map_err(|error| ApiError::internal(format!("failed to prepare workspace: {error}")))?;

    let pinned_scene = crate::imported_geometry_sources::snapshot_pinned_stl_sources(
        repo_root, workspace_root, asset_root, scene_document,
    )?;
    let scene_document = &pinned_scene;

    let scene_path = workspace_root.join(format!("preparation-scene-{}.json", uuid_v4_hex()));
    let _scene_guard = TemporaryFileGuard(scene_path.clone());
    let scene_body = serde_json::to_vec(scene_document).map_err(|error| {
        ApiError::internal(format!(
            "failed to serialize preparation SceneDocument: {error}"
        ))
    })?;
    if let Err(error) = std::fs::write(&scene_path, scene_body) {
        let _ = std::fs::remove_file(&scene_path);
        return Err(ApiError::internal(format!(
            "failed to persist preparation SceneDocument: {error}"
        )));
    }

    let mut helper_args = vec![
        "-m".to_string(),
        "fullmag.runtime.helper".to_string(),
        kind.helper_command().to_string(),
        "--scene-json".to_string(),
        scene_path.display().to_string(),
        "--backend".to_string(),
        requested_execution.backend.clone(),
        "--device".to_string(),
        requested_execution.device.clone(),
        "--precision".to_string(),
        requested_execution.precision.clone(),
        "--mode".to_string(),
        requested_execution.mode.clone(),
        "--asset-root".to_string(),
        asset_root.unwrap_or(workspace_root).display().to_string(),
    ];
    kind.append_preparation_args(&mut helper_args);
    let bound_guard = bound_problem.map(|problem| {
        let snapshot: fullmag_ir::MaterializedExecutionRequestIR = serde_json::from_value(
            problem.problem_meta.runtime_metadata.get("execution_materialization").cloned()
                .ok_or_else(|| ApiError::unprocessable("accepted preparation requires bound execution"))?,
        ).map_err(|error| ApiError::unprocessable(error.to_string()))?;
        fullmag_application::validate_execution_materialization(&snapshot)
            .map_err(ApiError::unprocessable)?;
        let guard = TemporaryFileGuard(workspace_root.join(format!("bound-preparation-{}.json", uuid_v4_hex())));
        let bytes = serde_json::to_vec(problem).map_err(|error| ApiError::internal(error.to_string()))?;
        if bytes.len() > 8 * 1024 * 1024 {
            return Err(ApiError::unprocessable("bound preparation handoff exceeds 8 MiB"));
        }
        fs::write(&guard.0, bytes).map_err(|error| ApiError::internal(error.to_string()))?;
        Ok::<_, ApiError>(guard)
    }).transpose()?;
    if let Some(guard) = &bound_guard {
        helper_args.extend(["--accepted-preparation-json".into(), guard.0.display().to_string()]);
    }
    let output = match progress_sender {
        Some(sender) => run_python_helper_with_progress(repo_root, &helper_args, sender),
        None => run_python_helper(repo_root, &helper_args),
    };
    let _ = std::fs::remove_file(&scene_path);
    let output = output?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("IncompletePhysicsError:") {
            let summary = stderr
                .lines()
                .rev()
                .find(|line| line.contains("IncompletePhysicsError:"))
                .and_then(|line| {
                    line.split_once("IncompletePhysicsError:")
                        .map(|(_, msg)| msg.trim())
                })
                .filter(|msg| !msg.is_empty())
                .unwrap_or("Problem requires at least one interaction or material anisotropy");
            return Err(ApiError::with_status_and_code(
                axum::http::StatusCode::BAD_REQUEST,
                "scene_incomplete_physics",
                format!(
                    "scene_incomplete_physics: {summary}. Enable at least one interaction (for example Exchange or Demag) or material anisotropy before preparing this model."
                ),
            ));
        }
        // Preparation summaries are bounded. Put the Python exception before
        // the traceback so the UI retains the cause rather than only frames.
        let details = if stderr.contains("Traceback (most recent call last)") {
            let cause = stderr.lines().rev().find(|line| !line.trim().is_empty())
                .unwrap_or("Python helper failed").chars().take(1024).collect::<String>();
            format!("{}\n{}", cause.trim(), stderr.trim())
        } else {
            stderr.trim().to_string()
        };
        return Err(ApiError::bad_request(format!(
            "SceneDocument could not be lowered to {}: {}",
            kind.label(),
            details
        )));
    }

    serde_json::from_slice(&output.stdout).map_err(|error| {
        ApiError::internal(format!(
            "failed to decode generated {}: {error}",
            kind.label()
        ))
    })
}

pub(crate) fn scene_document_builder_projection(
    scene_document: &SceneDocument,
) -> Result<ScriptBuilderState, ApiError> {
    scene_document_to_script_builder(scene_document)
        .map_err(|error| ApiError::bad_request(error.message))
}

pub(crate) fn scene_document_overrides(scene_document: &SceneDocument) -> Result<Value, ApiError> {
    let mut overrides = scene_document_problem_projection(scene_document)
        .map_err(|error| ApiError::bad_request(error.message))?
        .rewrite_overrides;
    if let Some(map) = overrides.as_object_mut() {
        let mut hidden_ids: Vec<String> = scene_document
            .objects
            .iter()
            .filter(|obj| !obj.visible)
            .map(|obj| obj.id.clone())
            .collect();
        hidden_ids.sort();
        map.entry("hidden_scene_object_ids".to_string())
            .or_insert_with(|| serde_json::json!(hidden_ids));

        let mut notes_map = serde_json::Map::new();
        let mut sorted_objects: Vec<&fullmag_authoring::SceneObject> =
            scene_document.objects.iter().collect();
        sorted_objects.sort_by(|a, b| a.id.cmp(&b.id));
        for obj in sorted_objects {
            if let Some(note) = obj.notes.as_ref().filter(|n| !n.is_empty()) {
                notes_map.insert(obj.id.clone(), Value::String(note.clone()));
            }
        }
        map.insert("scene_object_notes".to_string(), Value::Object(notes_map));
    }
    Ok(overrides)
}

/// Resolve the one Fullmag Python interpreter for `repo_root` (see
/// `fullmag_runtime_control::python_runtime::resolve_interpreter`).
pub(crate) fn resolve_python(
    repo_root: &Path,
) -> Result<fullmag_runtime_control::python_runtime::ResolvedInterpreter, ApiError> {
    let real_root = python_workspace_root(repo_root);
    fullmag_runtime_control::python_runtime::resolve_interpreter(&real_root)
        .map_err(|error| ApiError::internal(error.to_string()))
}

#[cfg(test)]
pub(crate) fn python_executable(repo_root: &Path) -> Result<String, ApiError> {
    Ok(resolve_python(repo_root)?.path.display().to_string())
}

/// A command for the resolved interpreter, already carrying its flags, the
/// UTF-8 switch and (for the packaged bundle) the isolation environment.
pub(crate) fn python_command(repo_root: &Path) -> Result<ProcessCommand, ApiError> {
    let real_root = python_workspace_root(repo_root);
    let mut command = resolve_python(repo_root)?
        .command(&real_root)
        .map_err(|error| {
            ApiError::internal(format!(
                "bundled Python runtime is incomplete or invalid: {error}"
            ))
        })?;
    crate::compute_operator_env::remove_local_compute_operator_token(&mut command);
    Ok(command)
}

pub(crate) fn python_workspace_root(root: &Path) -> PathBuf {
    if root.join("packages/fullmag-py/src/fullmag").exists()
        || fullmag_runtime_control::python_runtime::packaged_windows_python(root).is_some()
    {
        root.to_path_buf()
    } else {
        self::repo_root()
    }
}

#[derive(Clone, Copy)]
enum PythonHelperOutputPolicy<'a> {
    Capture,
    Bounded {
        workspace_root: &'a Path,
    },
    BoundedCadCatalog {
        workspace_root: &'a Path,
    },
    BoundedAirboxEstimate {
        workspace_root: &'a Path,
        cancel: Option<&'a PythonHelperCancelHandle>,
    },
    BoundedAppliedRunConfig {
        workspace_root: &'a Path,
    },
    Progress {
        sender: &'a tokio::sync::mpsc::Sender<PythonHelperProgress>,
    },
    ProgressCancellable {
        sender: &'a tokio::sync::mpsc::Sender<PythonHelperProgress>,
        cancel: &'a PythonHelperCancelHandle,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PythonHelperProgress {
    pub label: String,
    pub message: String,
}

pub(crate) fn run_python_helper(repo_root: &Path, args: &[String]) -> Result<Output, ApiError> {
    run_python_helper_with_policy(repo_root, args, PythonHelperOutputPolicy::Capture)
}

/// Run a helper command with file-backed bounded output and the 30 second
/// deadline. `workspace_root` is a private directory that receives the logs.
pub(crate) fn run_python_helper_bounded(
    repo_root: &Path,
    workspace_root: &Path,
    args: &[String],
) -> Result<Output, ApiError> {
    run_python_helper_with_policy(
        repo_root,
        args,
        PythonHelperOutputPolicy::Bounded { workspace_root },
    )
}

/// Inspect the same OCC geometry as Build without executing editor source or meshing FEM.
pub(crate) fn inspect_cad_entities(
    repo_root: &Path,
    payload: &serde_json::Value,
    validate_only: bool,
) -> Result<Output, ApiError> {
    let directory = tempfile::Builder::new()
        .prefix("fullmag-cad-")
        .tempdir()
        .map_err(|error| ApiError::internal(format!("prepare CAD inspection: {error}")))?;
    let path = directory.path().join("payload.json");
    let bytes = serde_json::to_vec(payload)
        .map_err(|error| ApiError::internal(format!("encode CAD payload: {error}")))?;
    fs::write(&path, bytes)
        .map_err(|error| ApiError::internal(format!("stage CAD payload: {error}")))?;
    let mut args = vec![
        "-m".to_string(),
        "fullmag.meshing._cad_entities".to_string(),
        "--payload-json".to_string(),
        path.display().to_string(),
    ];
    if validate_only {
        args.push("--validate-only".to_string());
    }
    run_python_helper_with_policy(
        repo_root,
        &args,
        PythonHelperOutputPolicy::BoundedCadCatalog { workspace_root: directory.path() },
    )
}

/// Run the read-only pilot from a server-owned scene, never from editor source.
#[allow(dead_code)]
pub(crate) fn estimate_airbox_for_scene(
    repo_root: &Path,
    asset_root: &Path,
    scene: &SceneDocument,
    include_mesh_proposal: bool,
) -> Result<Output, ApiError> {
    let cancel = PythonHelperCancelHandle::new();
    estimate_airbox_for_scene_cancellable(
        repo_root,
        asset_root,
        scene,
        include_mesh_proposal,
        &cancel,
    )
}

/// Cancellable variant of `estimate_airbox_for_scene` that kills the Python
/// helper subprocess immediately when `cancel` is triggered (e.g. client abort).
pub(crate) fn estimate_airbox_for_scene_cancellable(
    repo_root: &Path,
    asset_root: &Path,
    scene: &SceneDocument,
    include_mesh_proposal: bool,
    cancel: &PythonHelperCancelHandle,
) -> Result<Output, ApiError> {
    if cancel.is_cancelled() {
        return Err(ApiError::conflict_with_code(
            PYTHON_HELPER_CANCELLED_CODE,
            "Airbox estimate cancelled.",
        ));
    }
    let directory = tempfile::Builder::new()
        .prefix("fullmag-airbox-")
        .tempdir()
        .map_err(|error| ApiError::internal(format!("prepare airbox estimate: {error}")))?;
    let scene_path = directory.path().join("scene.json");
    let input = serde_json::to_vec(scene)
        .map_err(|error| ApiError::internal(format!("encode airbox scene: {error}")))?;
    fs::write(&scene_path, input)
        .map_err(|error| ApiError::internal(format!("stage airbox scene: {error}")))?;
    let mut args = vec![
        "-m".into(),
        "fullmag.runtime.helper".into(),
        "estimate-airbox".into(),
        "--scene-json".into(),
        scene_path.display().to_string(),
        "--asset-source-root".into(),
        asset_root.display().to_string(),
    ];
    if include_mesh_proposal {
        args.push("--include-mesh-proposal".into());
    }
    run_python_helper_with_policy(
        repo_root,
        &args,
        PythonHelperOutputPolicy::BoundedAirboxEstimate {
            workspace_root: directory.path(),
            cancel: Some(cancel),
        },
    )
}

fn resolve_fem_mesh_cache_dir(
    configured: Option<PathBuf>,
    default: impl FnOnce() -> Result<PathBuf, ApiError>,
) -> Result<PathBuf, ApiError> {
    let Some(path) = configured else {
        return default();
    };
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return Err(ApiError::internal(
            "FULLMAG_FEM_MESH_CACHE_DIR must be a non-empty absolute path",
        ));
    }
    Ok(path)
}

fn run_python_helper_with_progress(
    repo_root: &Path,
    args: &[String],
    sender: &tokio::sync::mpsc::Sender<PythonHelperProgress>,
) -> Result<Output, ApiError> {
    run_python_helper_with_policy(
        repo_root,
        args,
        PythonHelperOutputPolicy::Progress { sender },
    )
}

pub(crate) fn run_python_helper_with_progress_cancellable(
    repo_root: &Path,
    args: &[String],
    sender: &tokio::sync::mpsc::Sender<PythonHelperProgress>,
    cancel: &PythonHelperCancelHandle,
) -> Result<Output, ApiError> {
    if cancel.is_cancelled() {
        return Err(ApiError::conflict_with_code(
            PYTHON_HELPER_CANCELLED_CODE,
            "Python helper cancelled",
        ));
    }
    run_python_helper_with_policy(
        repo_root,
        args,
        PythonHelperOutputPolicy::ProgressCancellable { sender, cancel },
    )
}

fn run_python_helper_with_policy(
    repo_root: &Path,
    args: &[String],
    policy: PythonHelperOutputPolicy<'_>,
) -> Result<Output, ApiError> {
    run_python_helper_with_policy_and_extra_pythonpath(repo_root, args, policy, None)
}

#[derive(Default, Clone, Copy)]
pub(crate) struct PythonHelperSessionContext<'a> {
    pub extra_pythonpath: Option<&'a Path>,
    pub session_dir: Option<&'a Path>,
    pub current_dir: Option<&'a Path>,
}

pub(crate) fn resolve_python_session_context<'a>(
    logical_script_path: &'a Path,
    asset_root: Option<&'a Path>,
    session_dir: Option<&'a Path>,
) -> PythonHelperSessionContext<'a> {
    let valid_session_dir = session_dir.filter(|p| !p.as_os_str().is_empty() && p.is_dir());
    let is_scratch_internal = valid_session_dir.is_some_and(|sd| {
        logical_script_path.parent().is_some_and(|parent| {
            parent
                .file_name()
                .and_then(|name| name.to_str())
                == Some(crate::session_files::INTERNAL_SESSION_META_DIR)
                && parent.parent() == Some(sd)
        })
    });
    if is_scratch_internal {
        return PythonHelperSessionContext {
            extra_pythonpath: valid_session_dir,
            session_dir: valid_session_dir,
            current_dir: valid_session_dir,
        };
    }
    let primary_dir = asset_root
        .or_else(|| logical_script_path.parent())
        .filter(|p| !p.as_os_str().is_empty() && p.is_dir());
    PythonHelperSessionContext {
        extra_pythonpath: primary_dir,
        session_dir: valid_session_dir,
        current_dir: primary_dir.or(valid_session_dir),
    }
}

fn run_python_helper_with_policy_and_extra_pythonpath(
    repo_root: &Path,
    args: &[String],
    policy: PythonHelperOutputPolicy<'_>,
    extra_pythonpath: Option<&Path>,
) -> Result<Output, ApiError> {
    run_python_helper_with_context(
        repo_root,
        args,
        policy,
        PythonHelperSessionContext {
            extra_pythonpath,
            session_dir: None,
            current_dir: None,
        },
    )
}

fn run_python_helper_with_context(
    repo_root: &Path,
    args: &[String],
    policy: PythonHelperOutputPolicy<'_>,
    session_ctx: PythonHelperSessionContext<'_>,
) -> Result<Output, ApiError> {
    let real_root = python_workspace_root(repo_root);
    let interpreter = resolve_python(repo_root)?;
    let uses_bundle = interpreter.isolated;

    let pythonpath = real_root.join("packages").join("fullmag-py").join("src");
    let packaged_site_packages = real_root.join("python").join("site-packages");
    let python_extension_root = real_root.join(".fullmag").join("local");
    let fem_mesh_cache_dir = resolve_fem_mesh_cache_dir(
        std::env::var_os("FULLMAG_FEM_MESH_CACHE_DIR").map(PathBuf::from),
        || {
            Ok(state_root(&real_root)?
                .join("local")
                .join("cache")
                .join("fem_mesh_assets"))
        },
    )?;
    let inherited_pythonpath = std::env::var("PYTHONPATH").ok();
    {
        let mut command = python_command(repo_root)?;
        command.args(args).stdin(Stdio::null());
        if runtime_helper_loads_authored_script(args) {
            if let Some(snapshot) = material_catalog_snapshot() {
                let input = material_catalog_input(&snapshot)
                    .map_err(|error| ApiError::internal(error.to_string()))?;
                command.arg("--material-catalog-stdin").stdin(Stdio::from(input));
            }
        }
        // Large mesh exports use stdout as a JSON data channel. Keep it
        // buffered; progress events already flush stderr explicitly.
        command.env_remove("PYTHONUNBUFFERED");
        if matches!(
            policy,
            PythonHelperOutputPolicy::Progress { .. }
                | PythonHelperOutputPolicy::ProgressCancellable { .. }
        ) {
            command.env("FULLMAG_PROGRESS", "1");
        }
        command.env("FULLMAG_FEM_MESH_CACHE_DIR", &fem_mesh_cache_dir);
        if let Some(session_dir) = session_ctx
            .session_dir
            .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
        {
            command.env("FULLMAG_SESSION_DIR", session_dir);
        }
        if let Some(cwd) = session_ctx
            .current_dir
            .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
        {
            command.current_dir(cwd);
        }
        let mut python_paths = Vec::new();
        if pythonpath.is_dir() {
            python_paths.push(pythonpath.display().to_string());
        }
        if packaged_site_packages.is_dir() {
            python_paths.push(packaged_site_packages.display().to_string());
        }
        if python_extension_root.is_dir() {
            python_paths.push(python_extension_root.display().to_string());
        }
        if let Some(extra) = session_ctx.extra_pythonpath {
            if extra.is_dir() {
                python_paths.push(extra.display().to_string());
            }
        }
        if let Some(session_dir) = session_ctx.session_dir {
            if session_dir.is_dir() && session_ctx.extra_pythonpath != Some(session_dir) {
                python_paths.push(session_dir.display().to_string());
            }
        }
        if let Some(existing) = &inherited_pythonpath {
            if !existing.is_empty() {
                python_paths.push(existing.clone());
            }
        }
        if !uses_bundle && !python_paths.is_empty() {
            command.env(
                "PYTHONPATH",
                python_paths.join(if cfg!(windows) { ";" } else { ":" }),
            );
        }

        match policy {
            PythonHelperOutputPolicy::Capture => command.output().map_err(|error| {
                ApiError::internal(format!(
                    "failed to spawn python helper ({}): {error}",
                    interpreter.path.display()
                ))
            }),
            PythonHelperOutputPolicy::Bounded { workspace_root }
            | PythonHelperOutputPolicy::BoundedCadCatalog { workspace_root }
            | PythonHelperOutputPolicy::BoundedAppliedRunConfig { workspace_root } => {
                let (maximum, deadline) = bounded_output_budget(policy);
                match run_bounded_python_helper_with_budget_cancellable(
                    command,
                    workspace_root,
                    maximum,
                    deadline,
                    None,
                ) {
                    Ok(output) => Ok(output),
                    Err(BoundedHelperError::Spawn(error)) => Err(ApiError::internal(format!(
                        "failed to spawn python helper ({}): {error}",
                        interpreter.path.display()
                    ))),
                    Err(BoundedHelperError::Started(error)) => Err(error),
                }
            }
            PythonHelperOutputPolicy::BoundedAirboxEstimate {
                workspace_root,
                cancel,
            } => {
                let (maximum, deadline) = bounded_output_budget(policy);
                match run_bounded_python_helper_with_budget_cancellable(
                    command,
                    workspace_root,
                    maximum,
                    deadline,
                    cancel,
                ) {
                    Ok(output) => Ok(output),
                    Err(BoundedHelperError::Spawn(error)) => Err(ApiError::internal(format!(
                        "failed to spawn python helper ({}): {error}",
                        interpreter.path.display()
                    ))),
                    Err(BoundedHelperError::Started(error)) => Err(error),
                }
            }
            PythonHelperOutputPolicy::Progress { sender } => {
                run_progress_python_helper(command, sender).map_err(|error| {
                    ApiError::internal(format!("Python helper progress capture failed: {error}"))
                })
            }
            PythonHelperOutputPolicy::ProgressCancellable { sender, cancel } => {
                run_cancellable_progress_python_helper(command, sender, cancel)
            }
        }
    }
}

struct ChildPidGuard {
    slot: Arc<std::sync::Mutex<Option<u32>>>,
}

impl ChildPidGuard {
    fn new(slot: Arc<std::sync::Mutex<Option<u32>>>, pid: u32) -> Self {
        *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(pid);
        Self { slot }
    }
}

impl Drop for ChildPidGuard {
    fn drop(&mut self) {
        *self
            .slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }
}

fn run_cancellable_progress_python_helper(
    mut command: ProcessCommand,
    sender: &tokio::sync::mpsc::Sender<PythonHelperProgress>,
    cancel: &PythonHelperCancelHandle,
) -> Result<Output, ApiError> {
    if cancel.is_cancelled() {
        return Err(ApiError::conflict_with_code(
            PYTHON_HELPER_CANCELLED_CODE,
            "Python helper cancelled",
        ));
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        ApiError::internal(format!("Python helper progress capture failed: {error}"))
    })?;
    let pid_guard = ChildPidGuard::new(Arc::clone(&cancel.child_pid), child.id());
    if cancel.is_cancelled() {
        let _ = stop_bounded_helper(&mut child);
        drop(pid_guard);
        return Err(ApiError::conflict_with_code(
            PYTHON_HELPER_CANCELLED_CODE,
            "Python helper cancelled",
        ));
    }
    let Some(mut stdout) = child.stdout.take() else {
        let _ = stop_bounded_helper(&mut child);
        drop(pid_guard);
        return Err(ApiError::internal("Python helper stdout pipe was unavailable"));
    };
    let Some(stderr) = child.stderr.take() else {
        let _ = stop_bounded_helper(&mut child);
        drop(pid_guard);
        return Err(ApiError::internal("Python helper stderr pipe was unavailable"));
    };

    let stdout_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout.read_to_end(&mut bytes);
        (result, bytes)
    });
    let sender = sender.clone();
    let stderr_reader =
        thread::spawn(move || read_progress_stderr_with_interval(stderr, sender, None));

    let status = loop {
        if cancel.is_cancelled() {
            let _ = stop_bounded_helper(&mut child);
            drop(pid_guard);
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            return Err(ApiError::conflict_with_code(
                PYTHON_HELPER_CANCELLED_CODE,
                "Python helper cancelled",
            ));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let (lock, cvar) = &*cancel.cancel_notify;
                let guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if !*guard && !cancel.is_cancelled() {
                    let _ = cvar.wait_timeout(guard, BOUNDED_PYTHON_HELPER_POLL_INTERVAL);
                }
            }
            Err(error) => {
                let _ = stop_bounded_helper(&mut child);
                drop(pid_guard);
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(ApiError::internal(format!(
                    "Python helper status polling failed: {error}"
                )));
            }
        }
    };
    drop(pid_guard);
    if cancel.is_cancelled() {
        let _ = stdout_reader.join();
        let _ = stderr_reader.join();
        return Err(ApiError::conflict_with_code(
            PYTHON_HELPER_CANCELLED_CODE,
            "Python helper cancelled",
        ));
    }
    let stdout_result = stdout_reader
        .join()
        .map_err(|_| ApiError::internal("Python helper stdout reader panicked"))?;
    let stderr_result = stderr_reader
        .join()
        .map_err(|_| ApiError::internal("Python helper stderr reader panicked"))?;
    let (stdout_read_result, stdout) = stdout_result;
    let stderr = stderr_result.map_err(|error| {
        ApiError::internal(format!("Python helper progress stderr read failed: {error}"))
    })?;
    stdout_read_result.map_err(|error| {
        ApiError::internal(format!("Python helper progress stdout read failed: {error}"))
    })?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn run_progress_python_helper(
    mut command: ProcessCommand,
    sender: &tokio::sync::mpsc::Sender<PythonHelperProgress>,
) -> io::Result<Output> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::other("Python helper stdout pipe was unavailable"));
    };
    let Some(stderr) = child.stderr.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::other("Python helper stderr pipe was unavailable"));
    };

    let stdout_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout.read_to_end(&mut bytes);
        (result, bytes)
    });
    let sender = sender.clone();
    let stderr_reader = thread::spawn(move || read_progress_stderr(stderr, sender));

    let status = match child.wait() {
        Ok(status) => status,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_reader.join();
            let _ = stderr_reader.join();
            return Err(error);
        }
    };
    let stdout_result = stdout_reader
        .join()
        .map_err(|_| io::Error::other("Python helper stdout reader panicked"));
    let stderr_result = stderr_reader
        .join()
        .map_err(|_| io::Error::other("Python helper stderr reader panicked"));
    let (stdout_read_result, stdout) = stdout_result?;
    let stderr = stderr_result??;
    stdout_read_result?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn read_progress_stderr(
    stderr: impl Read,
    sender: tokio::sync::mpsc::Sender<PythonHelperProgress>,
) -> io::Result<Vec<u8>> {
    read_progress_stderr_with_interval(stderr, sender, Some(STREAMED_PYTHON_PROGRESS_INTERVAL))
}

fn read_progress_stderr_with_interval(
    stderr: impl Read,
    sender: tokio::sync::mpsc::Sender<PythonHelperProgress>,
    min_interval: Option<Duration>,
) -> io::Result<Vec<u8>> {
    let mut reader = BufReader::new(stderr);
    let mut stderr_tail = VecDeque::with_capacity(STREAMED_PYTHON_HELPER_STDERR_TAIL_LIMIT);
    let mut stderr_bytes = 0usize;
    let mut stderr_truncated = false;
    let mut last_sent = None;
    let mut pending = None;
    let mut receiver_closed = false;

    while let Some((line, truncated)) = read_bounded_progress_line(&mut reader)? {
        stderr_bytes = stderr_bytes.saturating_add(line.len());
        stderr_truncated |= truncated || stderr_bytes > STREAMED_PYTHON_HELPER_STDERR_TAIL_LIMIT;
        append_bounded_stderr_tail(
            &mut stderr_tail,
            &line,
            STREAMED_PYTHON_HELPER_STDERR_TAIL_LIMIT,
        );

        if truncated || receiver_closed {
            continue;
        }
        let Some(progress) = parse_python_progress_line(&line) else {
            continue;
        };
        let ready_to_send = min_interval.is_none_or(|interval| {
            last_sent.is_none_or(|last: Instant| last.elapsed() >= interval)
        });
        if ready_to_send {
            // The stderr reader must always drain the child pipe. If the
            // bounded UI queue is full, keep only the newest event and retry
            // on a later event or at EOF rather than blocking the helper.
            match sender.try_send(progress) {
                Ok(()) => {
                    last_sent = Some(Instant::now());
                    pending = None;
                }
                Err(tokio::sync::mpsc::error::TrySendError::Full(progress)) => {
                    pending = Some(progress);
                }
                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                    receiver_closed = true;
                    pending = None;
                }
            }
        } else {
            pending = Some(progress);
        }
    }

    if !receiver_closed {
        if let Some(progress) = pending {
            let _ = sender.try_send(progress);
        }
    }
    let mut retained = Vec::with_capacity(STREAMED_PYTHON_HELPER_STDERR_LIMIT);
    if stderr_truncated {
        retained.extend_from_slice(STREAMED_PYTHON_HELPER_TRUNCATION_MARKER.as_bytes());
    }
    retained.extend(stderr_tail);
    Ok(retained)
}

fn append_bounded_stderr_tail(tail: &mut VecDeque<u8>, bytes: &[u8], limit: usize) {
    if bytes.len() >= limit {
        tail.clear();
        tail.extend(bytes[bytes.len() - limit..].iter().copied());
        return;
    }
    let overflow = tail.len().saturating_add(bytes.len()).saturating_sub(limit);
    for _ in 0..overflow {
        tail.pop_front();
    }
    tail.extend(bytes.iter().copied());
}

fn read_bounded_progress_line(
    reader: &mut impl BufRead,
) -> io::Result<Option<(Vec<u8>, bool)>> {
    let mut line = Vec::with_capacity(256);
    let mut truncated = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok((!line.is_empty()).then_some((line, truncated)));
        }
        let count = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(available.len(), |index| index + 1);
        let remaining = STREAMED_PYTHON_HELPER_LINE_LIMIT.saturating_sub(line.len());
        let retained = count.min(remaining);
        line.extend_from_slice(&available[..retained]);
        truncated |= retained < count;
        let line_complete = available.get(count.saturating_sub(1)) == Some(&b'\n');
        reader.consume(count);
        if line_complete {
            return Ok(Some((line, truncated)));
        }
    }
}

fn parse_python_progress_line(line: &[u8]) -> Option<PythonHelperProgress> {
    let line = String::from_utf8_lossy(line);
    let payload = line
        .trim_end_matches(['\r', '\n'])
        .strip_prefix("[fullmag-progress] ")?;
    let (label, message) = if let Some(json) = payload.strip_prefix("json:") {
        let value: Value = serde_json::from_str(json).ok()?;
        let message = value.get("message")?.as_str()?.trim().to_owned();
        let label = value
            .get("progress_label")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| message.clone());
        (label, message)
    } else {
        let message = payload.trim().to_owned();
        (message.clone(), message)
    };
    if message.is_empty() {
        return None;
    }
    Some(PythonHelperProgress {
        label: bounded_progress_text(&label, PYTHON_PROGRESS_LABEL_LIMIT),
        message: bounded_progress_text(&message, PYTHON_PROGRESS_MESSAGE_LIMIT),
    })
}

fn bounded_progress_text(value: &str, max_chars: usize) -> String {
    let mut bounded = value.chars().take(max_chars).collect::<String>();
    if value.chars().count() > max_chars {
        bounded.push_str("...");
    }
    bounded
}

enum BoundedHelperError {
    Spawn(io::Error),
    Started(ApiError),
}

struct BoundedHelperLogGuard {
    stdout_path: PathBuf,
    stderr_path: PathBuf,
}

fn bounded_output_budget(policy: PythonHelperOutputPolicy<'_>) -> (u64, Duration) {
    // CAD visualization includes triangulated surfaces, kept off the JSON control plane.
    if matches!(policy, PythonHelperOutputPolicy::BoundedCadCatalog { .. }) {
        // Two million xyz points at up to 25 bytes per number plus 40k entity records.
        // Full 28-rod assemblies need time for both Boolean operations and tessellation.
        return (192 * 1024 * 1024, Duration::from_secs(360));
    }
    // The pilot builds a source mesh and solves two harmonic corrections per box.
    if matches!(policy, PythonHelperOutputPolicy::BoundedAirboxEstimate { .. }) {
        return (BOUNDED_PYTHON_HELPER_LOG_LIMIT, Duration::from_secs(180));
    }
    if matches!(
        policy,
        PythonHelperOutputPolicy::BoundedAppliedRunConfig { .. }
    ) {
        (
            BOUNDED_APPLIED_RUN_CONFIG_OUTPUT_LIMIT,
            BOUNDED_APPLIED_RUN_CONFIG_TIMEOUT,
        )
    } else {
        (
            BOUNDED_PYTHON_HELPER_LOG_LIMIT,
            BOUNDED_PYTHON_HELPER_TIMEOUT,
        )
    }
}

impl Drop for BoundedHelperLogGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.stdout_path);
        let _ = fs::remove_file(&self.stderr_path);
    }
}

#[allow(dead_code)]
fn run_bounded_python_helper_with_budget(
    command: ProcessCommand, workspace_root: &Path, maximum: u64, budget: Duration,
) -> Result<Output, BoundedHelperError> {
    run_bounded_python_helper_with_budget_cancellable(command, workspace_root, maximum, budget, None)
}

fn run_bounded_python_helper_with_budget_cancellable(
    mut command: ProcessCommand,
    workspace_root: &Path,
    maximum: u64,
    budget: Duration,
    cancel: Option<&PythonHelperCancelHandle>,
) -> Result<Output, BoundedHelperError> {
    if cancel.is_some_and(PythonHelperCancelHandle::is_cancelled) {
        return Err(BoundedHelperError::Started(ApiError::conflict_with_code(
            PYTHON_HELPER_CANCELLED_CODE,
            "Python helper cancelled",
        )));
    }
    let (stdout, stderr, logs) = match create_bounded_helper_logs(workspace_root) {
        Ok(logs) => logs,
        Err(error) => return Err(BoundedHelperError::Started(error)),
    };
    let stdout_path = logs.stdout_path.clone();
    let stderr_path = logs.stderr_path.clone();
    command.stdout(Stdio::from(stdout)).stderr(Stdio::from(stderr));
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return Err(BoundedHelperError::Spawn(error)),
    };
    let _pid_guard = cancel.map(|handle| ChildPidGuard::new(Arc::clone(&handle.child_pid), child.id()));
    let deadline = Instant::now() + budget;
    let status = loop {
        if cancel.is_some_and(PythonHelperCancelHandle::is_cancelled) {
            let _ = stop_bounded_helper(&mut child);
            return Err(BoundedHelperError::Started(ApiError::conflict_with_code(
                PYTHON_HELPER_CANCELLED_CODE,
                "Python helper cancelled",
            )));
        }
        if let Err(error) = bounded_helper_log_size_with_limit(&stdout_path, &stderr_path, maximum) {
            let cleanup = stop_bounded_helper(&mut child);
            return Err(BoundedHelperError::Started(combine_bounded_error(
                "Python helper log inspection failed",
                error,
                cleanup,
            )));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    let cleanup = stop_bounded_helper(&mut child);
                    let reaped = cleanup.is_ok();
                    let mut error = bounded_helper_failure_with_cleanup(
                        &format!("Python helper exceeded the {} second deadline", budget.as_secs()),
                        cleanup,
                    );
                    if reaped {
                        error.code = Some(PYTHON_HELPER_TIMEOUT_CODE.to_string());
                    }
                    return Err(BoundedHelperError::Started(error));
                }
                let remaining = deadline.saturating_duration_since(now);
                let sleep_duration = std::cmp::min(BOUNDED_PYTHON_HELPER_POLL_INTERVAL, remaining);
                if let Some(handle) = cancel {
                    let (lock, cvar) = &*handle.cancel_notify;
                    let guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    if !*guard {
                        let _ = cvar.wait_timeout(guard, sleep_duration);
                    }
                } else {
                    thread::sleep(sleep_duration);
                }
            }
            Err(error) => {
                let cleanup = stop_bounded_helper(&mut child);
                return Err(BoundedHelperError::Started(combine_bounded_error(
                    "Python helper status polling failed",
                    error,
                    cleanup,
                )));
            }
        }
    };
    if let Err(error) = bounded_helper_log_size_with_limit(&stdout_path, &stderr_path, maximum) {
        return Err(BoundedHelperError::Started(ApiError::internal(format!(
            "Python helper log inspection failed after exit: {error}"
        ))));
    }
    let stdout = match read_bounded_helper_log_with_limit(&stdout_path, maximum) {
        Ok(bytes) => bytes,
        Err(error) => return Err(BoundedHelperError::Started(error)),
    };
    let stderr = match read_bounded_helper_log_with_limit(&stderr_path, maximum) {
        Ok(bytes) => bytes,
        Err(error) => return Err(BoundedHelperError::Started(error)),
    };
    drop(logs);
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn create_bounded_helper_logs(
    workspace_root: &Path,
) -> Result<(File, File, BoundedHelperLogGuard), ApiError> {
    let stdout_path = workspace_root.join(format!("python-helper-{}-stdout.log", uuid_v4_hex()));
    let stderr_path = workspace_root.join(format!("python-helper-{}-stderr.log", uuid_v4_hex()));
    let stdout = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&stdout_path)
        .map_err(|error| {
            ApiError::internal(format!(
                "failed to create bounded Python helper stdout log: {error}"
            ))
        })?;
    let stderr = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&stderr_path)
    {
        Ok(file) => file,
        Err(error) => {
            let _ = fs::remove_file(&stdout_path);
            return Err(ApiError::internal(format!(
                "failed to create bounded Python helper stderr log: {error}"
            )));
        }
    };
    Ok((
        stdout,
        stderr,
        BoundedHelperLogGuard {
            stdout_path,
            stderr_path,
        },
    ))
}

fn bounded_helper_log_size_with_limit(stdout_path: &Path, stderr_path: &Path, maximum: u64) -> Result<u64, ApiError> {
    let stdout_size = bounded_helper_log_metadata(stdout_path, "stdout")?;
    let stderr_size = bounded_helper_log_metadata(stderr_path, "stderr")?;
    let combined = stdout_size
        .checked_add(stderr_size)
        .ok_or_else(|| ApiError::internal("Python helper log size overflow"))?;
    if combined > maximum {
        return Err(ApiError::internal(format!(
            "Python helper output exceeded the {} byte combined log limit",
            maximum
        )));
    }
    Ok(combined)
}

fn bounded_helper_log_metadata(path: &Path, stream: &str) -> Result<u64, ApiError> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        ApiError::internal(format!(
            "failed to inspect bounded Python helper {stream} log: {error}"
        ))
    })?;
    if !metadata.file_type().is_file() {
        return Err(ApiError::internal(format!(
            "bounded Python helper {stream} log is not a regular file"
        )));
    }
    Ok(metadata.len())
}

fn read_bounded_helper_log_with_limit(path: &Path, maximum: u64) -> Result<Vec<u8>, ApiError> {
    bounded_helper_log_metadata(path, "captured")?;
    let file = File::open(path).map_err(|error| {
        ApiError::internal(format!("failed to read bounded Python helper log: {error}"))
    })?;
    let mut bytes = Vec::new();
    file.take(maximum + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            ApiError::internal(format!("failed to read Python helper log: {error}"))
        })?;
    if bytes.len() as u64 > maximum {
        return Err(ApiError::internal(
            "Python helper log exceeded the bounded read limit",
        ));
    }
    Ok(bytes)
}

fn stop_bounded_helper(child: &mut Child) -> Result<(), String> {
    let kill_error = match child.kill() {
        Ok(()) => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => Some(format!("kill failed: {error}")),
    };
    let wait_error = child
        .wait()
        .err()
        .map(|error| format!("wait failed: {error}"));
    match (kill_error, wait_error) {
        (None, None) => Ok(()),
        (Some(kill), None) => Err(kill),
        (None, Some(wait)) => Err(wait),
        (Some(kill), Some(wait)) => Err(format!("{kill}; {wait}")),
    }
}

fn bounded_helper_failure_with_cleanup(message: &str, cleanup: Result<(), String>) -> ApiError {
    match cleanup {
        Ok(()) => ApiError::internal(message),
        Err(cleanup) => ApiError::internal(format!("{message}; process cleanup failed: {cleanup}")),
    }
}

fn combine_bounded_error<E: std::fmt::Display>(
    message: &str,
    error: E,
    cleanup: Result<(), String>,
) -> ApiError {
    match cleanup {
        Ok(()) => ApiError::internal(format!("{message}: {error}")),
        Err(cleanup) => ApiError::internal(format!(
            "{message}: {error}; process cleanup failed: {cleanup}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::{parse_eigen_dispersion_csv, sanitize_artifact_relative_path};
    use axum::http::StatusCode;

    #[test]
    fn lagrange_preparation_preserves_the_base_model_and_requires_newton() {
        use fullmag_ir::*;
        let mut base = ProblemIR::bootstrap_example();
        base.backend_policy.requested_backend = BackendTarget::Fem;
        let fem = base.backend_policy.discretization_hints.as_mut().unwrap().fem.as_mut().unwrap();
        fem.order = 2;
        fem.p2_formulation = Some(FemP2FormulationIR::LagrangeConsistent);
        base.problem_meta.runtime_metadata.insert("runtime_selection".into(), serde_json::json!({"device":"cpu"}));
        let mut stage = base.clone();
        stage.study = StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::TangentNewton, dynamics: None,
            stop: RelaxStopIR { torque_tolerance_apm: Some(0.001), energy_tolerance_j: None, max_steps: Some(10), max_relaxation_time_s: None },
            sampling: base.study.sampling().clone(), mechanics: None,
        };
        stage.materials[0].saturation_magnetisation *= 2.0;
        let mut stages = [fullmag_application::script_stage_contract::ResolvedScriptStage::solver(stage, 0.0, "flat_relax")];
        let prepared = lagrange_preparation_study(base.clone(), &stages).unwrap();
        assert_eq!(prepared.materials, base.materials);
        assert!(prepared.requests_lagrange_consistent());
        assert_eq!(prepared.study, stages[0].ir.study);
        let StudyIR::Relaxation { algorithm, .. } = &mut stages[0].ir.study else { unreachable!() };
        *algorithm = RelaxationAlgorithmIR::ProjectedGradientBb;
        assert!(lagrange_preparation_study(base, &stages).is_err());
    }

    #[test]
    fn gpu_bb_preparation_borrows_only_study_and_preserves_physical_payload() {
        use fullmag_ir::*;
        let mut base = ProblemIR::bootstrap_example();
        base.backend_policy.requested_backend = BackendTarget::Fem;
        base.backend_policy.discretization_hints.as_mut().unwrap().fem.as_mut().unwrap()
            .gpu_bb_preconditioner = Some(FemGpuBbPreconditionerIR::ExchangeMass);
        base.problem_meta.entrypoint_kind = "flat_workspace".into();
        base.problem_meta.runtime_metadata.insert("runtime_selection".into(), serde_json::json!({"device":"gpu"}));
        let cases: serde_json::Value = serde_json::from_str(include_str!("../../fullmag-ir/tests/fixtures/gpu_bb_pipeline_cases.json")).unwrap();
        base.problem_meta.runtime_metadata.insert("study_pipeline".into(), cases[0]["pipeline"].clone());
        let mut stage = base.clone();
        stage.study = StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb, dynamics: None,
            stop: RelaxStopIR { torque_tolerance_apm: Some(1e-6), energy_tolerance_j: None, max_steps: Some(2), max_relaxation_time_s: None },
            sampling: base.study.sampling().clone(),
            mechanics: None,
        };
        // Model changes on an execution stage cannot leak into preparation.
        stage.materials[0].saturation_magnetisation *= 2.0;
        stage.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::RandomSeeded { seed: 99 });
        if let Some(GeometryEntryIR::Box { size, .. }) = stage.geometry.entries.first_mut() {
            size[0] *= 2.0;
        }
        let stages = vec![fullmag_application::script_stage_contract::ResolvedScriptStage::solver(stage.clone(), 0.0, "flat_relax")];
        let prepared = gpu_bb_preparation_study(base.clone(), &stages).unwrap();
        let mut expected = base.clone();
        expected.study = stage.study;
        assert_eq!(serde_json::to_value(&prepared).unwrap(), serde_json::to_value(expected).unwrap());
        assert!(matches!(prepared.study, StudyIR::Relaxation { algorithm: RelaxationAlgorithmIR::ProjectedGradientBb, .. }));
        assert!(gpu_bb_preparation_study(base, &[]).is_err());
    }

    #[test]
    fn generated_accepted_source_guard_removes_only_its_private_entry() {
        let workspace = tempfile::tempdir().unwrap();
        let directory = workspace.path().join("owned-source");
        fs::create_dir(&directory).unwrap();
        let path = directory.join("source.py");
        fs::write(&path, b"import fullmag as fm\n").unwrap();
        let neighbor = workspace.path().join("user.py");
        fs::write(&neighbor, b"# user source\n").unwrap();
        let guard = GeneratedAcceptedSceneSource {
            directory: directory.clone(), path: path.clone(),
            scene_sha256: "a".repeat(64), source_sha256: "b".repeat(64), byte_count: 21,
        };
        assert!(guard.path.is_file());
        drop(guard);
        assert!(!path.exists());
        assert!(!directory.exists());
        assert_eq!(fs::read(neighbor).unwrap(), b"# user source\n");
    }

    #[test]
    fn fem_mesh_cache_path_honors_only_nonempty_absolute_overrides() {
        let workspace = tempfile::tempdir().expect("create cache-path test workspace");
        let configured = workspace.path().join("build-cache");
        let fallback = workspace.path().join("state-cache");

        assert_eq!(
            resolve_fem_mesh_cache_dir(Some(configured.clone()), || Ok(fallback.clone()))
                .expect("absolute configured cache path is accepted"),
            configured,
        );
        assert_eq!(
            resolve_fem_mesh_cache_dir(None, || Ok(fallback.clone()))
                .expect("absent override uses the state-root fallback"),
            fallback,
        );
        assert!(resolve_fem_mesh_cache_dir(Some(PathBuf::new()), || Ok(PathBuf::new())).is_err());
        assert!(resolve_fem_mesh_cache_dir(Some("relative-cache".into()), || Ok(PathBuf::new()))
            .is_err());
    }

    #[test]
    fn geometry_materialization_is_explicit_and_only_uses_execution_config_export() {
        for (kind, command, prepared) in [
            (SceneCaptureKind::ProblemIr, "export-scene-ir", false),
            (SceneCaptureKind::ExecutionConfig, "export-scene-config", false),
            (SceneCaptureKind::PreparedExecutionConfig, "export-scene-config", true),
        ] {
            assert_eq!(kind.helper_command(), command);
            let mut args = vec![command.to_owned()];
            kind.append_preparation_args(&mut args);
            assert_eq!(args.len(), if prepared { 2 } else { 1 });
            assert_eq!(
                args.iter().any(|arg| arg == "--materialize-geometry-assets"),
                prepared,
            );
        }
    }


    #[test]
    fn accepted_closed_loop_binds_profile_before_source_geometry_and_preserves_provenance() {
        let root = repo_root();
        let workspace = tempfile::tempdir().unwrap();
        let mut scene = load_scene_document_state(
            &root, workspace.path(), &root.join("examples/fem_antenna_closed_loop_nonmagnetic.py"),
        ).unwrap();
        let Some(fullmag_authoring::StudyPipelineNode::Primitive(node)) =
            scene.study.study_pipeline.as_mut().unwrap().nodes.first_mut() else {
                panic!("closed-loop example must begin with its explicit solve");
            };
        node.id = "authored-inspection-alias".into();
        let profile = fullmag_application::legacy_live_execution_profile();
        scene.study.execution_profile = Some(profile.clone());
        let request = fullmag_application::RequestedExecution {
            backend: "fem".into(), device: "cpu".into(),
            precision: "double".into(), mode: "strict".into(), minimum_resources: None,
        };
        let reference = fullmag_authoring::StudyExecutionProfileReference {
            profile_id: profile.profile_id.clone(), version: profile.version.clone(),
        };
        // This is the actual UI renderer/bootstrap, not the original Python IR.
        let light = scene_document_to_authored_script_config_with_asset_root(
            &root, workspace.path(), None, &scene, &request,
        ).unwrap();
        let selection = &light.ir.problem_meta.runtime_metadata["runtime_selection"];
        assert_eq!(selection["device"], "auto");
        assert!(selection.as_object().unwrap().contains_key("cpu_threads"));
        assert!(selection["cpu_threads"].is_null());
        let migration = fullmag_application::migrate_legacy_live_execution(
            &light.ir, &request, fullmag_ir::ExecutionOriginKindIR::Study,
            "live.scene.study.legacy_execution.inspect_loop",
        ).unwrap();
        let layers = vec![migration.layer];
        let bind = |problem| fullmag_application::materialize_captured_study_input(
            "script-base", problem, &reference, layers.clone(),
            |id, version| {
                assert_eq!(id, profile.profile_id);
                assert_eq!(version, profile.version);
                Ok(profile.clone())
            },
        ).unwrap();
        let bound = bind(light.ir);
        let selection = &bound.problem.problem_meta.runtime_metadata["runtime_selection"];
        assert_eq!(selection["device"], "cpu");
        assert!(selection.as_object().unwrap().contains_key("cpu_threads"));
        assert!(selection["cpu_threads"].is_null());
        // The old order still changes device Auto to CPU after source preparation.
        let old = scene_document_to_prepared_script_config_with_asset_root(
            &root, workspace.path(), None, &scene, &request,
        ).unwrap();
        let mut old = old;
        old.ir = bind(old.ir).problem;
        let rejected = fullmag_application::materialize_script_pipeline_with_output_policy_bounded(
            old, fullmag_ir::configure_project_autosave_policy, 16,
        ).err().expect("preparation before binding must reproduce the actual digest failure");
        assert!(format!("{rejected:#}").contains("prepared source authored input digest"));

        let missing_budget = request.for_problem(&bound.problem).unwrap_err();
        assert!(missing_budget.to_string().contains(
            "compute_resources requires requested_execution.minimum_resources (run_spec.v2)"));
        let mut preparation_constraints = request.clone();
        // The default bound resource request uses Auto threads and no reservations.
        preparation_constraints.minimum_resources = Some(fullmag_application::RequestedResourceBudget {
            cpu_millis: 1_000, memory_bytes: 1, gpu_memory_bytes: 0, storage_bytes: 1,
        });
        let prepared_request = preparation_constraints.for_problem(&bound.problem).unwrap();
        assert!(request.minimum_resources.is_none());
        assert_eq!(prepared_request.minimum_resources, preparation_constraints.minimum_resources);
        let mut prepared = scene_document_to_bound_prepared_script_config_with_asset_root(
            &root, workspace.path(), None, &scene, &prepared_request, &bound.problem,
        ).unwrap();
        assert_eq!(
            prepared.ir.problem_meta.runtime_metadata["runtime_selection"],
            bound.problem.problem_meta.runtime_metadata["runtime_selection"],
        );
        let rebound = bind(prepared.ir);
        assert_eq!(rebound.execution, bound.execution);
        assert_eq!(
            rebound.problem.problem_meta.runtime_metadata["execution_materialization"],
            serde_json::to_value(&bound.execution).unwrap(),
        );
        prepared.ir = rebound.problem;
        let compiled = fullmag_application::materialize_script_pipeline_with_output_policy_bounded(
            prepared.clone(), fullmag_ir::configure_project_autosave_policy, 16,
        ).expect("unchanged canonical planner must accept the bound producer digest");
        assert_eq!(compiled.executions.len(), 1);
        let stage = &compiled.executions[0].stage;
        assert!(stage.ir.magnets.is_empty());
        assert!(matches!(stage.action,
            Some(fullmag_application::script_stage_contract::ResolvedScriptStageAction::AntennaClosedLoopInspection { .. })));
        assert_eq!(
            stage.ir.problem_meta.runtime_metadata["execution_materialization"],
            serde_json::to_value(&bound.execution).unwrap(),
        );
        assert!(!fs::read_dir(workspace.path()).unwrap().any(|entry|
            entry.unwrap().file_name().to_string_lossy().starts_with("bound-preparation-")));

        // Exercise the complete accepted compiler and catalog, not only stage expansion.
        let generated = render_accepted_scene_source_bounded(&root, workspace.path(), &scene).unwrap();
        let capture = capture_startup_script_scene(&root, workspace.path(), &generated.path, false).unwrap();
        let accepted = fullmag_application::compile_accepted_closed_loop_pipeline(
            prepared, "study:closed-loop-full-acceptance".into(), scene.revision,
            reference.clone(), layers.clone(), capture.manifest.clone(),
            |id, version| {
                assert_eq!(id, profile.profile_id);
                assert_eq!(version, profile.version);
                Ok(profile.clone())
            },
            fullmag_ir::configure_project_autosave_policy,
        ).expect("typed standalone closed-loop selection must reach accepted catalog");
        let lowered = fullmag_plan::lower_study_plan_with_catalog(
            &accepted.study, &accepted.catalog,
        ).expect("accepted closed-loop catalog must replan without an LLG carrier");
        assert_eq!(lowered.steps.len(), 1);
        let entry = &accepted.catalog.entries()[0];
        let selected = entry.problem();
        assert_eq!(selected.problem_meta.runtime_metadata["active_stage_id"], "authored-inspection-alias");
        let fullmag_ir::StudyIR::AntennaFieldSolve { selection: Some(selection), sampling } =
            &selected.study else { panic!("accepted physical selection must remain typed"); };
        assert_eq!(selection.stage_id, "inspect_loop");
        let stage_id = selection.stage_id.clone();
        let port_id = selection.port_mode_id.clone();
        let output_id = "loop_inspection";
        let closed_identity = |problem: &fullmag_ir::ProblemIR| {
            match fullmag_plan::validate_closed_loop_operation(
                problem, &stage_id, &port_id, output_id,
            ).unwrap() {
                fullmag_plan::AntennaFieldSolveExecutionPlan::ClosedLoopInspection {
                    input, requested_execution, output_id,
                } => (input, requested_execution, output_id),
                _ => panic!("expected the exact closed-loop operation"),
            }
        };
        let expected = closed_identity(selected);
        let mut multiple = selected.clone();
        let mut other_definition = multiple.antenna_field_solve_stages[0].clone();
        other_definition.id = "other-physical-solve".into();
        other_definition.outputs[0].id = "other-inspection-output".into();
        multiple.antenna_field_solve_stages.push(other_definition);
        assert_eq!(closed_identity(&multiple), expected);

        let mut legacy = selected.clone();
        legacy.study = fullmag_ir::StudyIR::FieldOnly { sampling: sampling.clone() };
        legacy.problem_meta.runtime_metadata.insert("active_stage_id".into(), serde_json::json!(stage_id));
        assert_eq!(closed_identity(&legacy), expected);
        for (wrong_stage, wrong_port) in [
            ("other-physical-solve", port_id.as_str()), (stage_id.as_str(), "wrong-port"),
        ] {
            let mut wrong = multiple.clone();
            wrong.study = fullmag_ir::StudyIR::AntennaFieldSolve {
                selection: Some(fullmag_ir::AntennaFieldSolveSelectionIR {
                    stage_id: wrong_stage.into(), port_mode_id: wrong_port.into(),
                }), sampling: sampling.clone(),
            };
            assert!(fullmag_plan::validate_closed_loop_operation(
                &wrong, &stage_id, &port_id, output_id,
            ).is_err());
        }
        let mut ambiguous = multiple.clone();
        ambiguous.study = fullmag_ir::StudyIR::AntennaFieldSolve {
            selection: None, sampling: sampling.clone(),
        };
        assert!(fullmag_plan::validate_closed_loop_operation(
            &ambiguous, &stage_id, &port_id, output_id,
        ).is_err());
        let magnetic = fullmag_ir::ProblemIR::bootstrap_example();
        let mut llg = selected.clone();
        llg.study = magnetic.study.clone();
        assert!(fullmag_plan::validate_closed_loop_operation(
            &llg, &stage_id, &port_id, output_id,
        ).is_err());
        let magnetic_value = serde_json::to_value(&magnetic).unwrap();
        for field in ["magnets", "materials", "energy_terms"] {
            let mut value = serde_json::to_value(selected).unwrap();
            value[field] = magnetic_value[field].clone();
            let wrong = serde_json::from_value(value).unwrap();
            assert!(fullmag_plan::validate_closed_loop_operation(
                &wrong, &stage_id, &port_id, output_id,
            ).is_err());
        }
        let mut wrong_target = selected.clone();
        wrong_target.antenna_field_solve_stages[0].field_sampling_domain =
            fullmag_ir::FieldTargetIR::Object { object_id: "missing-sampling-target".into() };
        assert!(fullmag_plan::validate_closed_loop_operation(
            &wrong_target, &stage_id, &port_id, output_id,
        ).is_err());
        assert!(fullmag_plan::validate_closed_loop_operation(
            selected, &stage_id, &port_id, "wrong-output",
        ).is_err());
        capture.verify_unchanged().unwrap();
    }

    #[test]
    fn accepted_scene_keeps_configuration_and_reset_on_the_correct_physical_input() {
        let root = repo_root();
        let workspace = tempfile::tempdir().unwrap();
        let source = workspace.path().join("configured_study.py");
        std::fs::write(&source, r#"import fullmag as fm
study = fm.study("ordered-configuration")
study.engine("fdm")
body = study.geometry(fm.Box(10e-9, 10e-9, 5e-9), name="film")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1, 0, 0)
study.stages.add_run(stage_id="before", until=1e-12)
study.stages.tableautosave(5e-14, quantities=["mx", "my"], stage_id="table")
body.m = fm.texture.uniform(0, 1, 0)
study.stages.add_run(stage_id="after", until=1e-12)
"#).unwrap();
        let scene = load_scene_document_state(&root, workspace.path(), &source).unwrap();
        let defaults = fullmag_authoring::StudyPlanMigrationDefaults {
            model: fullmag_authoring::StudyModelReference {
                model_id: "model:configuration".into(), version: "1".into(),
            },
            solver_config: fullmag_authoring::StudySolverConfigReference {
                preset_id: "solver:configuration".into(), version: "1".into(),
            },
            discretization: fullmag_authoring::StudyDiscretizationReference {
                recipe_id: "mesh:configuration".into(), version: "1".into(),
            },
            execution_profile: fullmag_authoring::StudyExecutionProfileReference {
                profile_id: "exec:configuration".into(), version: "1".into(),
            },
        };
        let mut study = fullmag_authoring::scene_document_to_study_plan(
            &scene, "study:configuration", scene.revision, &defaults,
        ).unwrap();
        select_scene_pipeline_tasks(&mut study).unwrap();
        assert!(!study.steps.iter().find(|step| step.step_id == "table").unwrap().enabled);
        let requested = fullmag_application::RequestedExecution {
            backend: "fdm".into(), device: "cpu".into(), precision: "double".into(),
            mode: "strict".into(), minimum_resources: None,
        };
        let stages = scene_document_to_authored_stages(
            &root, workspace.path(), &scene, &requested,
        ).unwrap();
        let inputs = study_execution_inputs_from_stages(&stages, &scene, &study).unwrap();
        let [before, after] = inputs.as_slice() else { panic!("expected two solver inputs") };
        assert_eq!(before.step_id, "before");
        assert_eq!(after.step_id, "after");
        assert!(before.problem.study.sampling().table_autosave.is_none());
        assert_eq!(
            after.problem.study.sampling().table_autosave.as_ref().unwrap().sample_period_s,
            Some(5e-14),
        );
        for (input, direction) in [(before, [1, 0, 0]), (after, [0, 1, 0])] {
            let magnet = serde_json::to_value(&input.problem.magnets[0]).unwrap();
            assert_eq!(
                magnet["initial_magnetization"]["preset_params"]["direction"],
                serde_json::json!(direction),
            );
        }
        fullmag_application::bind_scene_study_physical_state_flow(
            &mut study, scene.study.study_pipeline.as_ref(), &inputs,
        ).unwrap();
        let before = study.steps.iter().find(|step| step.step_id == "before").unwrap();
        let after = study.steps.iter().find(|step| step.step_id == "after").unwrap();
        assert_eq!(after.completion_dependencies, vec![before.step_id.clone()]);
        assert!(after.inputs.is_empty(), "the full reset does not inherit the previous state");

        // A canonical authored target must not borrow another input, even
        // when that input is the only solver stage the producer returned.
        let only_before = stages.iter().find(|stage| {
            stage.provenance.as_ref().is_some_and(|source| source.authored_step_id == "before")
        }).unwrap();
        assert!(study_execution_inputs_from_stages(
            std::slice::from_ref(only_before), &scene, &study,
        ).is_err());
    }

    #[test]
    fn ui_authored_flat_study_disables_input_configuration_stages() {
        use fullmag_authoring::{
            SceneStudyStageState, StudyDiscretizationReference, StudyExecutionProfileReference,
            StudyModelReference, StudyPlanMigrationDefaults, StudyPrimitiveStageKind,
            StudySolverConfigReference,
        };

        let mut scene = SceneDocument::default();
        scene.study.study_pipeline = None;
        scene.study.stages = vec![
            serde_json::from_value::<SceneStudyStageState>(serde_json::json!({
                "kind": "relax",
                "entrypoint_kind": "relax",
                "stage_id": "relax-1",
                "label": "Relax 1",
            }))
            .unwrap(),
            serde_json::from_value::<SceneStudyStageState>(serde_json::json!({
                "kind": "add_field_drive",
                "entrypoint_kind": "add_field_drive",
                "stage_id": "add-field-drive-2",
                "label": "Add Field Drive 2",
            }))
            .unwrap(),
            serde_json::from_value::<SceneStudyStageState>(serde_json::json!({
                "kind": "run",
                "entrypoint_kind": "run",
                "stage_id": "run-3",
                "label": "Run 3",
                "duration_s": 1e-9,
            }))
            .unwrap(),
        ];

        let defaults = StudyPlanMigrationDefaults {
            model: StudyModelReference { model_id: "model:flat".into(), version: "1".into() },
            solver_config: StudySolverConfigReference { preset_id: "solver:flat".into(), version: "1".into() },
            discretization: StudyDiscretizationReference { recipe_id: "mesh:flat".into(), version: "1".into() },
            execution_profile: StudyExecutionProfileReference { profile_id: "exec:flat".into(), version: "1".into() },
        };

        let mut study = fullmag_authoring::scene_document_to_study_plan(
            &scene,
            "study:ui-flat-input-config",
            scene.revision,
            &defaults,
        )
        .unwrap();
        assert_eq!(study.source_pipeline_version, None);
        select_scene_pipeline_tasks(&mut study).unwrap();

        let enabled_ids: Vec<&str> = study
            .steps
            .iter()
            .filter(|step| step.enabled)
            .map(|step| step.step_id.as_str())
            .collect();
        assert_eq!(enabled_ids, vec!["relax-1", "run-3"]);
        let drive_step = study
            .steps
            .iter()
            .find(|step| step.step_id == "add-field-drive-2")
            .unwrap();
        assert!(!drive_step.enabled);
        assert!(matches!(
            drive_step.kind,
            fullmag_authoring::StudyStepKind::Primitive {
                stage_kind: StudyPrimitiveStageKind::AddFieldDrive
            }
        ));
    }

    #[test]
    fn accepted_run_and_relax_bind_auto_single_to_pinned_gpu() {
        let root = repo_root();
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path().join("auto_single.py");
        std::fs::write(
            &path,
            r#"import fullmag as fm
study = fm.study("accepted_gpu_profile")
study.engine("fdm")
study.device("auto", precision="single")
study.mode("strict")
study.universe(mode="manual", size=(20e-9, 20e-9, 5e-9))
study.cell(5e-9, 5e-9, 5e-9)
body = study.geometry(fm.Box(20e-9, 20e-9, 5e-9), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.5
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
study.solver(fix_dt=1e-13)
study.stages.add_relax(algorithm="llg_overdamped", dt=1e-13, tolA=1e-5, max_steps=4, stage_id="relax")
study.stages.add_run(1e-12, stage_id="run")
"#,
        )
        .unwrap();
        let scene = load_scene_document_state(&root, workspace.path(), &path).unwrap();
        let profile: fullmag_ir::ExecutionProfileIR = serde_json::from_value(serde_json::json!({
            "schema_version": "execution_profile.v1",
            "profile_id": "exec:accepted-gpu-profile",
            "version": "1",
            "defaults": { "backend": "fdm", "device": "gpu", "precision": "single", "mode": "strict" },
        }))
        .unwrap();
        let defaults = fullmag_authoring::StudyPlanMigrationDefaults {
            model: fullmag_authoring::StudyModelReference {
                model_id: "model:accepted-gpu-profile".into(),
                version: "1".into(),
            },
            solver_config: fullmag_authoring::StudySolverConfigReference {
                preset_id: "solver:accepted-gpu-profile".into(),
                version: "1".into(),
            },
            discretization: fullmag_authoring::StudyDiscretizationReference {
                recipe_id: "mesh:accepted-gpu-profile".into(),
                version: "1".into(),
            },
            execution_profile: fullmag_authoring::StudyExecutionProfileReference {
                profile_id: profile.profile_id.clone(),
                version: profile.version.clone(),
            },
        };
        let study = fullmag_authoring::scene_document_to_study_plan(
            &scene,
            "study:accepted-gpu-profile",
            scene.revision,
            &defaults,
        )
        .unwrap();
        let requested_execution = fullmag_application::RequestedExecution {
            backend: "fdm".into(),
            device: "auto".into(),
            precision: "single".into(),
            mode: "strict".into(),
            minimum_resources: None,
        };
        let inputs = scene_document_to_study_execution_inputs(
            &root,
            workspace.path(),
            &scene,
            &requested_execution,
            &study,
        )
        .unwrap();
        assert_eq!(inputs.len(), 2);
        assert_eq!(inputs[0].step_id, "relax");
        assert!(matches!(&inputs[0].problem.study, fullmag_ir::StudyIR::Relaxation { .. }));
        assert_eq!(inputs[1].step_id, "run");
        assert!(matches!(&inputs[1].problem.study, fullmag_ir::StudyIR::TimeEvolution { .. }));
        for input in &inputs {
            assert_eq!(input.problem.problem_meta.runtime_metadata["runtime_selection"]["device"], "auto");
            assert!(input.problem.validate().unwrap_err().iter().any(|error| {
                error.contains("device='auto' with execution_precision='single'")
            }));
        }
        let catalog = fullmag_application::materialize_study_execution(&study, inputs, |id, version| {
            assert_eq!(id, profile.profile_id);
            assert_eq!(version, profile.version);
            Ok(profile.clone())
        })
        .unwrap();
        assert_eq!(catalog.entries().len(), 2);
        for entry in catalog.entries() {
            entry.problem().validate().unwrap();
            let bound = entry.execution_materialization().unwrap();
            assert_eq!(bound.requested.device, fullmag_ir::ExecutionDevice::Gpu);
            assert_eq!(bound.requested.precision, fullmag_ir::ExecutionPrecision::Single);
            assert_eq!(bound.profile_sha256, Some(profile.canonical_sha256().unwrap()));
        }
    }

    #[test]
    fn accepted_fem_execution_materializes_shared_mesh_asset() {
        let root = repo_root();
        let workspace = tempfile::tempdir().expect("create accepted execution workspace");
        let source_path = workspace
            .path()
            .join("fem_capture_without_prebuilt_mesh.py");
        std::fs::write(
            &source_path,
            r#"import fullmag as fm

study = fm.study("accepted_fem_geometry_capture")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="auto", size=(160e-9, 120e-9, 80e-9),
               center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.universe.mesh(maximum_element_size=80e-9)
body = study.geometry(fm.Box(120e-9, 80e-9, 20e-9), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.5
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
body.mesh(maximum_element_size=40e-9, order=1)
study.build_domain_mesh()
study.demag(enabled=False)
study.solver(dt=1e-13)
study.relax(algorithm="projected_gradient_bb", max_steps=4, tolA=1e-30)
"#,
        )
        .expect("write FEM capture fixture");
        let scene = load_scene_document_state(&root, workspace.path(), &source_path)
            .expect("export FEM capture SceneDocument through Python");
        assert_eq!(scene.study.requested_backend, "fem");
        assert_eq!(scene.study.requested_device, "cpu");
        let defaults = fullmag_authoring::StudyPlanMigrationDefaults {
            model: fullmag_authoring::StudyModelReference {
                model_id: "model:accepted-geometry-regression".into(),
                version: "1".into(),
            },
            solver_config: fullmag_authoring::StudySolverConfigReference {
                preset_id: "solver:accepted-geometry-regression".into(),
                version: "1".into(),
            },
            discretization: fullmag_authoring::StudyDiscretizationReference {
                recipe_id: "mesh:accepted-geometry-regression".into(),
                version: "1".into(),
            },
            execution_profile: fullmag_authoring::StudyExecutionProfileReference {
                profile_id: "exec:accepted-geometry-regression".into(),
                version: "1".into(),
            },
        };
        let study = fullmag_authoring::scene_document_to_study_plan(
            &scene,
            "study:accepted-geometry-regression".to_owned(),
            scene.revision,
            &defaults,
        )
        .expect("project FEM SceneDocument to StudyPlan");
        let requested_execution = fullmag_application::RequestedExecution {
            backend: "fem".into(),
            device: "cpu".into(),
            precision: "double".into(),
            mode: "strict".into(),
            minimum_resources: None,
        };

        let inputs = scene_document_to_study_execution_inputs(
            &root,
            workspace.path(),
            &scene,
            &requested_execution,
            &study,
        )
        .expect("accepted FEM execution should materialize prepared stage inputs");
        assert!(
            !inputs.is_empty(),
            "FEM capture StudyPlan should have a solver step"
        );
        assert!(
            inputs.iter().all(|input| input
                .problem
                .geometry_assets
                .as_ref()
                .and_then(|assets| assets.fem_domain_mesh_asset.as_ref())
                .is_some()),
            "accepted execution must materialize the shared FEM mesh asset"
        );
    }

    #[test]
    fn accepted_fem_preparation_resolves_imported_asset_from_source_root() {
        let root = repo_root();
        let source_root = tempfile::tempdir().expect("create immutable source root");
        let workspace = tempfile::tempdir().expect("create writable preparation workspace");
        assert_ne!(source_root.path(), workspace.path());

        std::fs::write(
            source_root.path().join("shape.stl"),
            r#"solid shape
facet normal 0 0 -1
  outer loop
    vertex 0 0 0
    vertex 0 10 0
    vertex 10 0 0
  endloop
endfacet
facet normal 0 -1 0
  outer loop
    vertex 0 0 0
    vertex 10 0 0
    vertex 0 0 10
  endloop
endfacet
facet normal -1 0 0
  outer loop
    vertex 0 0 0
    vertex 0 0 10
    vertex 0 10 0
  endloop
endfacet
facet normal 1 1 1
  outer loop
    vertex 10 0 0
    vertex 0 10 0
    vertex 0 0 10
  endloop
endfacet
endsolid shape
"#,
        )
        .expect("write relative FEM STL fixture");
        let source_path = source_root.path().join("imported_fem.py");
        std::fs::write(
            &source_path,
            r#"import fullmag as fm

study = fm.study("accepted_fem_relative_asset")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="auto", size=(40e-9, 40e-9, 40e-9),
               center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.universe.mesh(maximum_element_size=8e-9)
body = study.geometry(
    fm.ImportedGeometry(source="shape.stl", name="shape", units="nm"),
    name="shape",
)
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.5
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
body.mesh(maximum_element_size=4e-9, order=1)
study.build_domain_mesh()
study.demag(enabled=False)
study.solver(dt=1e-13)
study.relax(algorithm="projected_gradient_bb", max_steps=1, tolA=1e-30)
"#,
        )
        .expect("write relative FEM source fixture");

        let scene = load_scene_document_state(&root, workspace.path(), &source_path)
            .expect("export imported FEM SceneDocument through Python");
        let requested_execution = fullmag_application::RequestedExecution {
            backend: "fem".into(),
            device: "cpu".into(),
            precision: "double".into(),
            mode: "strict".into(),
            minimum_resources: None,
        };
        let config = scene_document_to_prepared_script_config_with_asset_root(
            &root,
            workspace.path(),
            Some(source_root.path()),
            &scene,
            &requested_execution,
        )
        .expect("prepared helper should resolve the immutable source root");
        let root_assets = config
            .ir
            .geometry_assets
            .as_ref()
            .expect("prepared pipeline config should publish root geometry assets");
        assert!(
            root_assets.fem_domain_mesh_asset.is_some(),
            "prepared config must materialize the imported FEM domain mesh"
        );
        assert!(
            !workspace.path().join("shape.stl").exists(),
            "the prepared helper must not fall back to the writable workspace root"
        );
    }

    #[tokio::test]
    async fn generated_scene_sync_reexports_new_run_stage_and_preserves_explicit_rewrite() {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let workspace =
            std::env::temp_dir().join(format!("fullmag-generated-sync-{}", uuid_v4_hex()));
        {
            let state_mut = Arc::get_mut(&mut state).expect("unique test state");
            state_mut.repo_root = repo_root();
            state_mut.current_workspace_root = workspace.clone();
        }
        {
            let mut current = state.current_live_state.write().await;
            let snapshot = current.as_mut().expect("live snapshot");
            snapshot.session.script_path.clear();
            snapshot.scene_document = Some(
                serde_json::from_value(serde_json::json!({
                    "version": "scene.v2", "revision": 1,
                    "scene": {"name": "generated_sync_waveguide"},
                    "objects": [{
                        "id": "waveguide", "name": "waveguide", "role": "magnet",
                        "geometry": {"geometry_kind": "Box",
                            "geometry_params": {"size": [100e-9, 40e-9, 10e-9]}},
                        "material_ref": "permalloy", "magnetization_ref": "uniform"
                    }],
                    "materials": [{"id": "permalloy", "name": "Permalloy",
                        "properties": {"Ms": 800e3, "Aex": 13e-12, "alpha": 0.02}}],
                    "magnetization_assets": [{"id": "uniform", "name": "Uniform",
                        "kind": "preset_texture", "preset_kind": "uniform",
                        "preset_params": {"direction": [1.0, 0.0, 0.0]}, "preset_version": 1}],
                    "study": {"backend": "fdm", "requested_backend": "fdm",
                        "requested_device": "cpu", "requested_precision": "double",
                        "fdm": {"default_cell": [10e-9, 10e-9, 10e-9]}}
                }))
                .expect("FDM waveguide authoring scene"),
            );
        }
        let first =
            sync_current_live_script_with_request(&state, ScriptSyncRequest::default())
                .await
                .expect("initial generated sync");
        assert_eq!(first.source_kind, "scene_document");
        {
            let mut current = state.current_live_state.write().await;
            let scene = current.as_mut().unwrap().scene_document.as_mut().unwrap();
            scene.revision += 1;
            scene.study.stages = serde_json::from_value(serde_json::json!([{
                "kind": "run", "entrypoint_kind": "flat_run",
                "until_seconds": "1e-12", "fixed_timestep": "1e-13"
            }]))
            .expect("Run stage");
        }
        let second =
            sync_current_live_script_with_request(&state, ScriptSyncRequest::default())
                .await
                .expect("generated re-export");
        assert_eq!(second.source_kind, "scene_document");
        assert_eq!(second.script_path, first.script_path);
        assert!(fs::read_to_string(&second.script_path)
            .unwrap()
            .contains("study.stages.add_run("));
        let explicit = sync_current_live_script_with_request(
            &state,
            ScriptSyncRequest {
                overrides: Some(serde_json::json!({})),
                ..ScriptSyncRequest::default()
            },
        )
        .await
        .expect("explicit overrides must use rewrite");
        assert_eq!(explicit.source_kind, "flat_script");
        assert!(explicit.source_script_modified);
        fs::remove_dir_all(workspace).expect("remove test workspace");
    }

    #[tokio::test]
    async fn explicit_overrides_without_input_script_are_rejected() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        state
            .current_live_state
            .write()
            .await
            .as_mut()
            .unwrap()
            .session
            .script_path
            .clear();
        let error = sync_current_live_script_with_request(
            &state,
            ScriptSyncRequest {
                overrides: Some(serde_json::json!({})),
                ..ScriptSyncRequest::default()
            },
        )
        .await
        .expect_err("overrides cannot be silently ignored without a source script");
        assert_eq!(error.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn sanitize_artifact_relative_path_rejects_parent_segments() {
        let error = sanitize_artifact_relative_path("../secret.json")
            .expect_err("parent segments must be rejected");
        assert_eq!(error.status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn parse_eigen_dispersion_csv_decodes_rows() {
        let csv =
            "mode_index,kx,ky,kz,frequency_hz,angular_frequency_rad_per_s\n0,0.0,1.0,2.0,3.0,4.0\n";
        let rows = parse_eigen_dispersion_csv(csv).expect("csv should parse");
        assert_eq!(
            rows,
            vec![EigenDispersionRow {
                sample_id: None,
                mode_id: None,
                mode_index: 0,
                kx: 0.0,
                ky: 1.0,
                kz: 2.0,
                frequency_hz: 3.0,
                angular_frequency_rad_per_s: 4.0,
                mode_field_available: None,
                mode_field_id: None,
                mode_field_resource_key: None,
            }]
        );
    }

    #[test]
    fn parse_eigen_dispersion_csv_decodes_canonical_v2_rows() {
        let csv = "sample_index,sample_id,path_s_rad_per_m,kx_rad_per_m,ky_rad_per_m,kz_rad_per_m,label,raw_mode_index,mode_id,branch_id,frequency_hz,omega_rad_s,line_width_hz,residual_norm,overlap_score,tracking_score_source,mode_field_available,mode_field_id,mode_field_resource_key\n3,k-path-sample-0003,1.0,1.0,2.0,3.0,X,7,sample-0003/mode-0007,4,1500000000.0,9424777960.77,0.0,1e-9,0.99,seed,false,stable-field,field-resource\n";
        let rows = parse_eigen_dispersion_csv(csv).expect("csv should parse");
        assert_eq!(
            rows,
            vec![EigenDispersionRow {
                sample_id: Some("k-path-sample-0003".to_string()),
                mode_id: Some("sample-0003/mode-0007".to_string()),
                mode_index: 7,
                kx: 1.0,
                ky: 2.0,
                kz: 3.0,
                frequency_hz: 1.5e9,
                angular_frequency_rad_per_s: 9424777960.77,
                mode_field_available: Some(false),
                mode_field_id: Some("stable-field".to_string()),
                mode_field_resource_key: Some("field-resource".to_string()),
            }]
        );
    }

    #[test]
    fn parse_eigen_dispersion_csv_rejects_short_rows() {
        let error = parse_eigen_dispersion_csv(
            "mode_index,kx,ky,kz,frequency_hz,angular_frequency_rad_per_s\n0,1,2\n",
        )
        .expect_err("short rows must fail");
        assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn script_builder_state_deserializes_mesh_without_adaptive_fields() {
        let builder: ScriptBuilderState = serde_json::from_value(serde_json::json!({
            "revision": 1,
            "solver": {
                "integrator": "rk45",
                "fixed_timestep": "",
                "relax_algorithm": "llg_overdamped",
                "torque_tolerance": "1e-4",
                "energy_tolerance": "",
                "max_relax_steps": "1000"
            },
            "mesh": {
                "algorithm_2d": 6,
                "algorithm_3d": 1,
                "hmax": "",
                "hmin": "",
                "size_factor": 1.0,
                "size_from_curvature": 0,
                "smoothing_steps": 1,
                "optimize": "",
                "optimize_iterations": 1,
                "compute_quality": false,
                "per_element_quality": false
            },
            "geometries": []
        }))
        .expect("builder draft without adaptive fields should deserialize");

        assert!(!builder.mesh.adaptive_enabled);
        assert_eq!(builder.mesh.adaptive_policy, "manual");
        assert_eq!(builder.mesh.adaptive_theta, 0.3);
        assert_eq!(builder.mesh.adaptive_max_passes, 5);
        assert_eq!(builder.mesh.growth_rate, "");
        assert_eq!(builder.mesh.narrow_regions, 0);
    }

    #[test]
    fn planar_monitor_round_trip_survives_api_scene_projection() {
        let scene: SceneDocument = serde_json::from_value(serde_json::json!({
            "version": "scene.v2",
            "revision": 7,
            "monitors": {
                "planar": [{
                    "id": "domain-plane",
                    "name": "Domain plane",
                    "target": {"kind": "domain"},
                    "frame": {
                        "origin_m": [0.0, 0.0, 0.0],
                        "u_axis": [1.0, 0.0, 0.0],
                        "v_axis": [0.0, 1.0, 0.0],
                        "normal": [0.0, 0.0, 1.0],
                        "preset": "xy",
                        "normalization_version": "planar_frame_v1",
                        "extent": {"kind": "universe", "padding_m": 0.0}
                    },
                    "operator": {
                        "kind": "depth_projection",
                        "reduction": "mean_occupied",
                        "empty_policy": "exclude_empty"
                    }
                }]
            }
        }))
        .expect("planar scene should deserialize");

        let builder =
            scene_document_builder_projection(&scene).expect("scene projection should validate");
        let overrides = scene_document_overrides(&scene).expect("overrides should build");

        assert_eq!(builder.revision, 7);
        assert_eq!(builder.planar_monitors, scene.monitors.planar);
        assert_eq!(
            overrides["planar_monitors"][0]["id"],
            serde_json::json!("domain-plane")
        );
        assert!(overrides["planar_monitors"][0].get("quantity").is_none());
        assert!(overrides["planar_monitors"][0].get("resolution").is_none());
    }

    #[test]
    fn scene_pbc_overrides_roundtrip_via_python_helper() {
        let root = repo_root();
        let workspace = tempfile::tempdir().expect("create PBC round-trip workspace");
        let source_path = workspace.path().join("periodic_source.py");
        let source = r#"import fullmag as fm

study = fm.study("periodic_roundtrip")
study.engine("fdm")
film = study.geometry(fm.Box(80e-9, 60e-9, 20e-9), name="film")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.01
study.pbc(x=True, y=True, demag="truncated_images", images=(2, 3, 0))
"#;
        std::fs::write(&source_path, source).expect("write periodic source");
        let original = load_scene_document_state(&root, workspace.path(), &source_path)
            .expect("export periodic source through Python");
        let original_policy = original
            .study
            .pbc
            .clone()
            .flatten()
            .expect("fixture exports explicit periodic policy");
        assert_eq!(original_policy.image_counts, Some([2, 3, 0]));
        let changed_policy = fullmag_ir::FdmPeriodicityIR {
            axes: [
                fullmag_ir::AxisBoundary::Periodic,
                fullmag_ir::AxisBoundary::Open,
                fullmag_ir::AxisBoundary::Periodic,
            ],
            demag: fullmag_ir::FdmDemagPeriodicityIR::TruncatedImages,
            image_counts: Some([5, 0, 7]),
        };

        for case in ["missing", "null", "value"] {
            let mut encoded = serde_json::to_value(&original).expect("serialize original scene");
            let study = encoded["study"].as_object_mut().expect("scene study is an object");
            let expected = match case {
                "missing" => {
                    study.remove("pbc");
                    Some(original_policy.clone())
                }
                "null" => {
                    study.insert("pbc".to_string(), Value::Null);
                    None
                }
                "value" => {
                    study.insert(
                        "pbc".to_string(),
                        serde_json::to_value(&changed_policy).expect("serialize changed policy"),
                    );
                    Some(changed_policy.clone())
                }
                _ => unreachable!(),
            };
            let scene: SceneDocument = serde_json::from_value(encoded).expect("decode scene case");
            let overrides = scene_document_overrides(&scene).expect("project Rust overrides");
            assert_eq!(overrides.get("pbc").is_none(), case == "missing");
            let export_copy = workspace.path().join(format!("export_{case}.py"));
            rewrite_script_via_python_helper_with_policy(
                &root,
                workspace.path(),
                &source_path,
                Some(&overrides),
                Some(&export_copy),
                PythonHelperOutputPolicy::Bounded {
                    workspace_root: workspace.path(),
                },
            )
            .expect("rewrite managed copy through Python with Rust overrides");
            let restored = load_scene_document_state(&root, workspace.path(), &export_copy)
                .expect("export rewritten copy through Python");
            assert_eq!(restored.study.pbc, Some(expected), "PBC case {case}");
            assert_eq!(
                std::fs::read(&source_path).expect("read original source"),
                source.as_bytes(),
                "source remains unchanged for PBC case {case}",
            );
        }
    }

    #[test]
    fn load_scene_document_state_preserves_script_object_regions() {
        let root = repo_root();
        let script_path =
            std::env::temp_dir().join(format!("fullmag-region-export-{}.py", uuid_v4_hex()));
        std::fs::write(
            &script_path,
            r#"
import fullmag as fm

study = fm.study("region_export")
study.engine("fem")
body = study.geometry(
    fm.Box(300e-9, 1000e-9, 30e-9) - fm.Cylinder(radius=40e-9, height=30e-9),
    name="permalloy_box",
)
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.5
body.mesh(minimum_element_size=8e-9, maximum_element_size=50e-9, order=1)
hole_refinement = body.add_region(
    "hole_refinement",
    fm.Cylinder(radius=70e-9, height=30e-9),
    priority=10,
    realization_policy="conformal",
)
hole_refinement.mesh(minimum_element_size=0.5e-9, maximum_element_size=1e-9, order=1)
"#,
        )
        .expect("failed to write region export fixture");
        let scene = load_scene_document_state(&root, &root, &script_path)
            .expect("permalloy script should export a scene document");
        let _ = std::fs::remove_file(&script_path);
        let object = scene
            .objects
            .iter()
            .find(|object| object.id == "permalloy_box")
            .expect("permalloy_box object should be exported");
        let region = object
            .regions
            .iter()
            .find(|region| region.name == "hole_refinement")
            .expect("hole_refinement region should be exported");

        assert_eq!(region.region_id, "permalloy_box:r1");
        assert_eq!(region.owner_object, "permalloy_box");
        assert_eq!(
            region.realization_policy,
            fullmag_authoring::SceneRegionRealizationPolicy::Conformal
        );
        assert_eq!(
            region
                .mesh_policy
                .as_ref()
                .expect("hole_refinement region should include mesh policy")
                .maximum_element_size,
            Some(1.0e-9)
        );
    }

    #[test]
    fn load_scene_document_state_accepts_frequency_response_stage() {
        let root = repo_root();
        let script_path = root.join("examples/fem_frequency_response_smoke.py");
        let scene = load_scene_document_state(&root, &root, &script_path)
            .expect("frequency-response script should export a scene document");

        assert!(
            scene
                .study
                .stages
                .iter()
                .any(|stage| stage.kind == "frequency_response"),
            "scene document should preserve the frequency_response stage"
        );
        let pipeline = scene
            .study
            .study_pipeline
            .as_ref()
            .expect("frequency-response scene should include a study pipeline");
        assert!(
            pipeline.nodes.iter().any(|node| {
                matches!(
                    node,
                    fullmag_authoring::StudyPipelineNode::Primitive(stage)
                        if stage.stage_kind
                            == fullmag_authoring::StudyPrimitiveStageKind::FrequencyResponse
                )
            }),
            "study pipeline should deserialize frequency_response primitive stage"
        );
    }

    #[test]
    fn load_scene_document_state_accepts_change_device_stage() {
        let root = repo_root();
        let script_path =
            std::env::temp_dir().join(format!("fullmag-change-device-{}.py", uuid_v4_hex()));
        std::fs::write(
            &script_path,
            r#"
import fullmag as fm

study = fm.study("stage_change_device")
study.engine("fem")
study.device("gpu", precision="double")
body = study.geometry(fm.Box(100e-9, 20e-9, 5e-9), name="track")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.1
body.m = fm.texture.uniform(1, 0, 0)
study.stages.add_relax(max_steps=25, dt=1e-15)
study.stages.change_device("cpu")
study.stages.add_eigenmodes(count=4)
"#,
        )
        .expect("failed to write change-device fixture");
        let scene = load_scene_document_state(&root, &root, &script_path)
            .expect("change-device script should export a scene document");
        let _ = std::fs::remove_file(&script_path);

        let pipeline = scene
            .study
            .study_pipeline
            .as_ref()
            .expect("change-device scene should include a study pipeline");
        assert!(
            pipeline.nodes.iter().any(|node| {
                matches!(
                    node,
                    fullmag_authoring::StudyPipelineNode::Primitive(stage)
                        if stage.stage_kind
                            == fullmag_authoring::StudyPrimitiveStageKind::ChangeDevice
                            && stage
                                .payload
                                .get("device")
                                .and_then(|value| value.as_str())
                                == Some("cpu")
                )
            }),
            "study pipeline should deserialize change_device primitive stage"
        );
    }
}

fn material_catalog_snapshot() -> Option<Vec<u8>> {
    let snapshot = fullmag_workspace::material_catalog::read_published_material_versions()
        .map_err(anyhow::Error::from)
        .and_then(|versions| {
            if versions.is_empty() {
                return Ok(None);
            }
            serde_json::to_vec(&versions).map(Some).map_err(anyhow::Error::from)
        });
    snapshot.unwrap_or_else(|error| {
        tracing::warn!(%error, "Shared material catalog is unavailable");
        Some(MATERIAL_CATALOG_UNAVAILABLE.to_vec())
    })
}

/// Bounded, environment-isolated executor for the shared immutable capture producer.
/// Capture has no geometry/cache environment; meshing remains a separate one-shot preparation.
pub(crate) fn capture_startup_script_scene(
    repo_root: &Path, workspace_root: &Path, script_path: &Path,
    include_run_config: bool,
) -> Result<fullmag_application::script_source_capture::CapturedScriptSource, ApiError> {
    capture_startup_script_scene_with_options(
        repo_root,
        workspace_root,
        script_path,
        None,
        include_run_config,
    )
}

/// Single-execution capture variant passing explicit `RequestedExecution` overrides
/// (`backend`, `mode`, `precision`) alongside `include_run_config` so multi-stage /
/// `source_bound_pipeline` `S2_applied` Compute derives BOTH `SceneDocument` provenance
/// and `ScriptExecutionConfig` from ONE single Python execution of one immutable staged
/// byte set (ADR 0091).
pub(crate) fn capture_startup_script_scene_with_options(
    repo_root: &Path,
    workspace_root: &Path,
    script_path: &Path,
    requested_execution: Option<&fullmag_application::RequestedExecution>,
    include_run_config: bool,
) -> Result<fullmag_application::script_source_capture::CapturedScriptSource, ApiError> {
    capture_startup_script_scene_with_session_dir(
        repo_root,
        workspace_root,
        script_path,
        requested_execution,
        include_run_config,
        None,
    )
}

pub(crate) fn capture_startup_script_scene_with_session_dir(
    repo_root: &Path,
    workspace_root: &Path,
    script_path: &Path,
    requested_execution: Option<&fullmag_application::RequestedExecution>,
    include_run_config: bool,
    session_dir: Option<&Path>,
) -> Result<fullmag_application::script_source_capture::CapturedScriptSource, ApiError> {
    let real_root = python_workspace_root(repo_root);
    let authored = real_root.join("packages/fullmag-py/src/fullmag");
    let fullmag = if authored.is_dir() { authored } else { real_root.join("python/site-packages/fullmag") };
    let fullmag = fs::canonicalize(fullmag).map_err(|error| ApiError::internal(format!("capture runtime root: {error}")))?;
    let catalog = material_catalog_snapshot();
    let backend = requested_execution.map(|req| req.backend.as_str());
    let mode = requested_execution.map(|req| req.mode.as_str());
    let precision = requested_execution.map(|req| req.precision.as_str());
    let session_dir_owned = session_dir
        .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
        .map(Path::to_path_buf);
    fullmag_application::script_source_capture::capture_authored_script(script_path, &fullmag,
        &fullmag_application::script_source_capture::CaptureOptions {
            backend,
            mode,
            precision,
            scene_only: true,
            include_run_config,
            material_catalog: catalog.as_deref(),
        },
        |args, maximum, input| {
            let interpreter = resolve_python(repo_root).map_err(|error| anyhow::anyhow!(error.to_string()))?;
            let mut command = interpreter.command(&real_root).map_err(|error| anyhow::anyhow!(error.to_string()))?;
            command.env_clear();
            if let Some(parent) = interpreter.path.parent() { command.env("PATH", parent); }
            command.env("PYTHONHASHSEED", "0").env("PYTHONDONTWRITEBYTECODE", "1");
            if let Some(sd) = session_dir_owned.as_deref() {
                command.env("FULLMAG_SESSION_DIR", sd);
            }
            command.args(args).stdin(input.map(Stdio::from).unwrap_or_else(Stdio::null));
            run_bounded_python_helper_with_budget(
                command, workspace_root, u64::try_from(maximum)?, BOUNDED_SOURCE_CAPTURE_TIMEOUT,
            )
                .map_err(|error| match error {
                    BoundedHelperError::Spawn(error) => anyhow::anyhow!("source capture spawn: {error}"),
                    BoundedHelperError::Started(error) => anyhow::anyhow!(error.to_string()),
                })
        }).map_err(|error| ApiError::unprocessable_with_code("accepted_script_capture_invalid", format!("immutable startup source capture failed: {error:#}")))
}

#[cfg(test)]
mod python_command_env_tests {
    use super::{
        PythonHelperOutputPolicy, bounded_helper_log_size_with_limit, bounded_output_budget,
        python_command, repo_root,
    };
    use crate::compute_operator_env::{LOCAL_COMPUTE_OPERATOR_TOKEN_ENV, SCRIPT_AUTHORING_PIN_ENV};
    use std::ffi::OsStr;

    #[test]
    fn cad_entities_cold_assembly_only_extends_catalog_time() {
        let temp = tempfile::tempdir().unwrap();
        let workspace_root = temp.path();
        let (bytes, limit) = bounded_output_budget(PythonHelperOutputPolicy::BoundedCadCatalog { workspace_root });
        assert_eq!(bytes, 192 * 1024 * 1024);
        assert_eq!(limit.as_secs(), 360);
        let (_, other_limit) = bounded_output_budget(PythonHelperOutputPolicy::BoundedAirboxEstimate { workspace_root, cancel: None });
        assert_eq!(other_limit.as_secs(), 180);
    }

    #[test]
    fn applied_run_config_budget_admits_mesh_payload_without_loosening_authoring() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        let (authoring_bytes, authoring_deadline) =
            bounded_output_budget(PythonHelperOutputPolicy::Bounded {
                workspace_root: root,
            });
        let (run_bytes, run_deadline) =
            bounded_output_budget(PythonHelperOutputPolicy::BoundedAppliedRunConfig {
                workspace_root: root,
            });
        let stdout = root.join("mesh-run-config.json");
        let stderr = root.join("diagnostics.log");
        let file = std::fs::File::create(&stdout).unwrap();
        let mesh_payload_bytes = 24 * 1024 * 1024;
        file.set_len(mesh_payload_bytes).unwrap();
        std::fs::write(&stderr, b"mesh export ready").unwrap();
        assert_eq!(authoring_deadline.as_secs(), 30);
        // Fullmag's 429,091-cell Ni-28 Q2 mesh took 23m50s in Build All.
        assert!(run_deadline.as_secs() > 23 * 60 + 50);
        assert_eq!(run_deadline.as_secs(), crate::resource_limits::SCENE_PREPARATION_WAIT_SECONDS);
        assert!(bounded_helper_log_size_with_limit(&stdout, &stderr, authoring_bytes).is_err());
        assert!(bounded_helper_log_size_with_limit(&stdout, &stderr, run_bytes).is_ok());
        file.set_len(run_bytes).unwrap();
        assert!(bounded_helper_log_size_with_limit(&stdout, &stderr, run_bytes).is_err());
    }

    #[test]
    fn python_command_scrubs_operator_token_and_script_authoring_pin() {
        let command = python_command(&repo_root()).expect("python command should resolve");
        assert!(command.get_envs().any(|(key, value)| {
            key == OsStr::new(LOCAL_COMPUTE_OPERATOR_TOKEN_ENV) && value.is_none()
        }));
        assert!(command.get_envs().any(|(key, value)| {
            key == OsStr::new(SCRIPT_AUTHORING_PIN_ENV) && value.is_none()
        }));
    }

    #[test]
    fn solver_partial_override_merge_preserves_siblings_handles_mode_switch_and_guard_rejects_revert() {
        let base = serde_json::json!({
            "solver": {
                "integrator": "rk45",
                "adaptive_timestep": {
                    "atol": 1e-6,
                    "rtol": 1e-5,
                    "dt_min": 2e-15,
                    "safety": 0.9,
                    "growth_limit": 5.0,
                    "shrink_limit": 0.1
                },
                "relax": {
                    "algorithm": "llg_overdamped",
                    "torque_tolerance": 1e-4,
                    "energy_tolerance": 1e-8,
                    "max_steps": 5000
                }
            }
        });

        // Partial nested adaptive_timestep patch preserves rtol, dt_min, safety, relax!
        let merged = super::merge_explicit_overrides_onto_scene_overrides(
            base.clone(),
            &serde_json::json!({
                "solver": {
                    "adaptive_timestep": { "atol": 3e-7 }
                }
            }),
        )
        .unwrap();
        assert_eq!(merged["solver"]["adaptive_timestep"]["atol"], 3e-7);
        assert_eq!(merged["solver"]["adaptive_timestep"]["rtol"], 1e-5);
        assert_eq!(merged["solver"]["adaptive_timestep"]["dt_min"], 2e-15);
        assert_eq!(merged["solver"]["adaptive_timestep"]["safety"], 0.9);
        assert_eq!(merged["solver"]["relax"]["torque_tolerance"], 1e-4);

        // Switching to fixed_timestep clears adaptive_timestep cleanly!
        let switched_fixed = super::merge_explicit_overrides_onto_scene_overrides(
            base.clone(),
            &serde_json::json!({
                "solver": {
                    "fixed_timestep": 5e-14
                }
            }),
        )
        .unwrap();
        assert_eq!(switched_fixed["solver"]["fixed_timestep"], 5e-14);
        assert!(switched_fixed["solver"].get("adaptive_timestep").is_none());

        // Guard rejects silent revert of non-overridden rtol when only atol was sent!
        let mut before = fullmag_authoring::ScriptBuilderSolverState::default();
        before.fixed_timestep.clear();
        before.adaptive_timestep = Some(fullmag_authoring::ScriptBuilderAdaptiveTimestepState {
            tolerance_mode: "advanced".to_string(),
            atol: "1e-6".to_string(),
            rtol: "1e-5".to_string(),
            dt_initial: String::new(),
            dt_min: "2e-15".to_string(),
            dt_max: String::new(),
            safety: "0.9".to_string(),
            growth_limit: "5.0".to_string(),
            shrink_limit: "0.1".to_string(),
            max_spin_rotation: String::new(),
            norm_tolerance: String::new(),
        });
        let mut after_ok = before.clone();
        after_ok.adaptive_timestep.as_mut().unwrap().atol = "3e-07".to_string();
        let explicit = serde_json::json!({ "solver": { "adaptive_timestep": { "atol": 3e-7 } } });
        assert!(
            super::verify_non_overridden_solver_preserved(&before, &after_ok, false, &explicit)
                .is_ok()
        );

        let mut after_reverted = after_ok.clone();
        after_reverted.adaptive_timestep.as_mut().unwrap().rtol = "1e-4".to_string();
        let err = super::verify_non_overridden_solver_preserved(
            &before,
            &after_reverted,
            false,
            &explicit,
        )
        .expect_err("reverted non-overridden rtol must fail closed");
        assert_eq!(
            err.code.as_deref(),
            Some("sync_override_reverted_scene_field")
        );

        // Micro-scale f64 comparisons must distinguish fs/ps timesteps and Aex (~1e-12).
        assert!(!super::approx_opt_f64_eq(Some(2e-15), Some(8e-15), false));
        assert!(!super::approx_opt_f64_eq(Some(13e-12), Some(12e-12), false));
        assert!(super::approx_opt_f64_eq(
            Some(2e-15),
            Some(2e-15 * (1.0 + 1e-12)),
            false
        ));

        // Distinct stage-local fixed_timestep (8e-15 vs global 2e-15) must NOT be stripped
        // when global fixed_timestep changes to 3e-15, while an inheriting stage (2e-15) IS stripped.
        let fixed_base = serde_json::json!({
            "solver": {
                "integrator": "rk45",
                "fixed_timestep": 2e-15
            },
            "stages": [
                {
                    "kind": "run",
                    "stage_id": "stage_local",
                    "integrator": "rk45",
                    "fixed_timestep": 8e-15
                },
                {
                    "kind": "run",
                    "stage_id": "stage_inheriting",
                    "integrator": "rk45",
                    "fixed_timestep": 2e-15
                }
            ]
        });
        let merged_fixed = super::merge_explicit_overrides_onto_scene_overrides(
            fixed_base,
            &serde_json::json!({ "solver": { "fixed_timestep": 3e-15 } }),
        )
        .unwrap();
        assert_eq!(merged_fixed["solver"]["fixed_timestep"], 3e-15);
        assert_eq!(
            merged_fixed["stages"][0]["fixed_timestep"], 8e-15,
            "distinct stage-local fs timestep must NOT be stripped on global solver override"
        );
        assert!(
            merged_fixed["stages"][1].get("fixed_timestep").is_none(),
            "inheriting run stage matching global 2e-15 must strip stale fixed_timestep"
        );

        // Stage with custom advanced safety/growth_limit or distinct max_error dt_min must NOT match global.
        let custom_adapt_base = serde_json::json!({
            "solver": {
                "integrator": "rk45",
                "adaptive_timestep": {
                    "tolerance_mode": "advanced",
                    "atol": 1e-6,
                    "rtol": 1e-4,
                    "dt_min": 1e-15,
                    "safety": 0.9,
                    "growth_limit": 2.0,
                    "shrink_limit": 0.2
                }
            },
            "stages": [
                {
                    "kind": "run",
                    "stage_id": "custom_safety",
                    "integrator": "rk45",
                    "adaptive_timestep": {
                        "tolerance_mode": "advanced",
                        "atol": 1e-6,
                        "rtol": 1e-4,
                        "dt_min": 1e-15,
                        "safety": 0.75,
                        "growth_limit": 2.0,
                        "shrink_limit": 0.2
                    }
                }
            ]
        });
        let merged_adapt = super::merge_explicit_overrides_onto_scene_overrides(
            custom_adapt_base,
            &serde_json::json!({ "solver": { "adaptive_timestep": { "atol": 5e-7 } } }),
        )
        .unwrap();
        assert_eq!(
            merged_adapt["stages"][0]["adaptive_timestep"]["safety"], 0.75,
            "stage with custom safety must NOT be misclassified as inheriting global"
        );

        let max_err_solver = serde_json::json!({
            "integrator": "rk45",
            "max_err": 5e-7,
            "dt_min": 1e-16
        });
        let stage_diff_dt_min = serde_json::json!({
            "kind": "run",
            "integrator": "rk45",
            "adaptive_timestep": {
                "tolerance_mode": "max_error",
                "atol": 5e-7,
                "rtol": 0.0,
                "dt_min": 2e-15
            }
        });
        assert!(
            !super::override_stage_matches_solver(
                stage_diff_dt_min.as_object().unwrap(),
                max_err_solver.as_object().unwrap()
            ),
            "max_error stage with distinct dt_min must NOT match global"
        );

        // verify_non_overridden_stages_preserved must catch stage-local 8e-15 reverting
        // to global 3e-15 during a global solver override AND during an unrelated {pbc} override.
        let mut scene_before = fullmag_authoring::SceneDocument::default();
        scene_before.study.solver.integrator = "rk45".to_string();
        scene_before.study.solver.fixed_timestep = "2e-15".to_string();
        let mut local_stage = fullmag_authoring::SceneStudyStageState::default();
        local_stage.kind = "run".to_string();
        local_stage
            .extra
            .insert("stage_id".to_string(), serde_json::json!("stage_local"));
        local_stage.integrator = "rk45".to_string();
        local_stage.fixed_timestep = fullmag_authoring::SceneStageF64::Number(8e-15);
        scene_before.study.stages.push(local_stage);

        let mut scene_corrupted_on_solver = scene_before.clone();
        scene_corrupted_on_solver.study.solver.fixed_timestep = "3e-15".to_string();
        scene_corrupted_on_solver.study.stages[0].fixed_timestep =
            fullmag_authoring::SceneStageF64::Number(3e-15);
        let solver_err = super::verify_non_overridden_stages_preserved(
            &scene_before,
            &scene_corrupted_on_solver,
            &serde_json::json!({ "solver": { "fixed_timestep": 3e-15 } }),
        )
        .expect_err("non-inheriting stage reverted on global solver override must fail closed");
        assert_eq!(
            solver_err.code.as_deref(),
            Some("sync_override_reverted_scene_field")
        );

        let mut scene_corrupted_on_pbc = scene_before.clone();
        scene_corrupted_on_pbc.study.stages[0].fixed_timestep =
            fullmag_authoring::SceneStageF64::Number(2e-15);
        let pbc_err = super::verify_non_overridden_stages_preserved(
            &scene_before,
            &scene_corrupted_on_pbc,
            &serde_json::json!({ "pbc": { "x": true, "y": false, "z": false } }),
        )
        .expect_err("stage-local add_run reverted to global on unrelated override must fail closed");
        assert_eq!(
            pbc_err.code.as_deref(),
            Some("sync_override_reverted_scene_field")
        );
    }

    #[test]
    fn cancellable_progress_helper_streams_progress_and_kills_child_on_cancel() {
        let repo = super::repo_root();
        let cancel_ok = crate::types::PythonHelperCancelHandle::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let script = r#"
import os, sys
assert os.environ.get("FULLMAG_PROGRESS") == "1"
print("[fullmag-progress] Gmsh: applying mesh options", file=sys.stderr, flush=True)
print("[fullmag-progress] Gmsh: generating 3D tetrahedral mesh", file=sys.stderr, flush=True)
print("[fullmag-progress] Gmsh: extracting quality metrics", file=sys.stderr, flush=True)
print("ok", flush=True)
"#;
        let output = super::run_python_helper_with_progress_cancellable(
            &repo,
            &["-c".to_string(), script.to_string()],
            &tx,
            &cancel_ok,
        )
        .expect("cancellable progress helper should succeed without cancellation");
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
        let mut messages = Vec::new();
        while let Ok(progress) = rx.try_recv() {
            messages.push(progress.message);
        }
        assert_eq!(
            messages,
            vec![
                "Gmsh: applying mesh options".to_string(),
                "Gmsh: generating 3D tetrahedral mesh".to_string(),
                "Gmsh: extracting quality metrics".to_string(),
            ]
        );
        assert!(cancel_ok.child_pid.lock().unwrap().is_none());

        // Now verify cancelling a long-running child kills it promptly and returns PYTHON_HELPER_CANCELLED_CODE.
        let cancel_abort = crate::types::PythonHelperCancelHandle::new();
        let cancel_trigger = cancel_abort.clone();
        let (tx2, mut rx2) = tokio::sync::mpsc::channel(16);
        let sleeper = r#"
import sys, time
print("[fullmag-progress] Gmsh: generating 3D tetrahedral mesh", file=sys.stderr, flush=True)
time.sleep(30)
"#;
        let start = std::time::Instant::now();
        let trigger_thread = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                if rx2.try_recv().is_ok() {
                    cancel_trigger.request_cancel();
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            cancel_trigger.request_cancel();
        });
        let err = super::run_python_helper_with_progress_cancellable(
            &repo,
            &["-c".to_string(), sleeper.to_string()],
            &tx2,
            &cancel_abort,
        )
        .expect_err("cancelled helper must return error");
        let _ = trigger_thread.join();
        assert_eq!(err.code.as_deref(), Some(super::PYTHON_HELPER_CANCELLED_CODE));
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "cancelled child should be killed promptly, took {:?}",
            start.elapsed()
        );
        assert!(cancel_abort.child_pid.lock().unwrap().is_none());
    }
}
