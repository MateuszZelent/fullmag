//! Script to project: `POST /v2/persistence/projects/from-script`.
//!
//! The operation EXECUTES the supplied Python in the Fullmag helper (the same
//! trust model as a script run), so the request must carry an explicit consent
//! flag. The script is written to a private temporary directory in managed
//! storage, `export-scene-document` turns it into a `scene.v2` document and the
//! result is wrapped in a runtime-free project that embeds the original script
//! as opaque documents (`project/source/script.py`, `script.json`) and records
//! the import in `project/provenance.json`.
//!
//! The scene is an approximation of what the script does: scene to script round
//! trips fail for some real scripts. The response therefore carries a
//! `fidelity` verdict computed by re-rendering the scene to Python and
//! comparing the key physics fields of both lowerings.

use axum::{extract::State, http::StatusCode, response::{IntoResponse, Response}, Json};
use chrono::{SecondsFormat, Utc};
use fullmag_application::{
    CreateProjectRequest, FileProjectRepository, OpaqueDocument, ProjectApplication,
    RawJsonEnvelope,
};
use fullmag_authoring::{validate_scene_document_for_authoring, SceneDocument};
use fullmag_workspace::{ItemKind, Workspace};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use super::projects::{encode_current, resource_from_application};
use crate::error::ApiError;
use crate::imported_geometry_sources;
use crate::resource_limits::{
    LimitId, LimitWarning, LimitsPolicy, DISK_SCRIPT_IMPORT_MAX_BYTES,
};
use crate::router_v2::handlers::fs::{read_utf8_file_bounded, snapshot_session_dir};
use crate::router_v2::handlers::workspace_limits::{map_policy_error, workspace_db_path};
use crate::schemas::projects::{
    ProjectFromScriptLimitGateResource, ProjectFromScriptRequest,
    ProjectFromScriptResource, ProjectFromScriptSource,
    ProjectScriptImportResource, ScriptFidelityResource, ScriptRoundTripState,
    PROJECT_ARCHIVE_MAX_BYTES,
    SCRIPT_IMPORT_MAX_BYTES,
};
use crate::types::AppState;

#[path = "script_import_limit_approval.rs"]
pub(crate) mod limit_approval;

pub(crate) const EMBEDDED_SCRIPT_PATH: &str = "project/source/script.py";
pub(crate) const EMBEDDED_SCRIPT_META_PATH: &str = "project/source/script.json";
pub(crate) const PROVENANCE_PATH: &str = "project/provenance.json";
const DEFAULT_ORIGIN: &str = "script";
const MAX_ORIGIN_CHARS: usize = 200;
const MAX_NOTE_CHARS: usize = 400;
const MAX_STDERR_CHARS: usize = 2000;

#[utoipa::path(
    post,
    path = "/v2/persistence/projects/from-script",
    request_body = ProjectFromScriptRequest,
    responses(
        (status = 201, description = "Project created from the script, with the original script embedded and a fidelity verdict", body = ProjectFromScriptResource),
        (status = 409, description = "Import limit requires a one-time decision, or a hard import budget blocks this request", body = ProjectFromScriptLimitGateResource),
        (status = 400, description = "Missing consent, missing/ambiguous source, invalid name, or invalid script selector"),
        (status = 403, description = "Requested server script or workspace item lies outside DataRootPolicy"),
        (status = 404, description = "Requested server script file or workspace item was not found"),
        (status = 413, description = "Inline script exceeds 1 MiB or server script exceeds 8 MiB"),
        (status = 415, description = "Server script file is binary or not valid UTF-8"),
        (status = 422, description = "The helper could not export a scene document from the script; nothing is kept")
    ),
    tag = "persistence"
)]
pub async fn from_script(
    State(state): State<Arc<AppState>>,
    Json(mut request): Json<ProjectFromScriptRequest>,
) -> Result<Response, ApiError> {
    let session_dir = active_session_dir(&state).await;
    let source = resolve_script_source(&state, &mut request, session_dir.as_deref()).await?;
    let limit_consent = request.limit_consent.take();
    let origin = request
        .origin
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_ORIGIN.to_string());
    if origin.chars().count() > MAX_ORIGIN_CHARS || origin.chars().any(char::is_control) {
        return Err(ApiError::bad_request("origin is too long or has control characters"));
    }
    let project_name = request
        .project_name
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| script_stem(&source.name));

    let repo_root = state.repo_root.clone();
    let workspace_root = state.current_workspace_root.clone();
    let limits_path = workspace_db_path(&state)?;
    let mut extra_stl_roots = Vec::new();
    if let Some(dir) = source.script_dir.as_ref() {
        extra_stl_roots.push(dir.clone());
    }
    if let Some(dir) = session_dir.as_ref() {
        extra_stl_roots.push(dir.clone());
    }
    let stl_allowed_roots = imported_geometry_sources::allowed_stl_roots(&state, &extra_stl_roots);
    let stl_base_dir = source
        .script_dir
        .clone()
        .or(session_dir)
        .unwrap_or_else(|| workspace_root.clone());

    let outcome = tokio::task::spawn_blocking(move || {
        let script_bytes = source.text.into_bytes();
        let prepared = prepare_script_import(
            &repo_root,
            &workspace_root,
            &stl_base_dir,
            &stl_allowed_roots,
            &source.name,
            script_bytes,
        )?;
        let content_sha256 = import_content_sha256(
            "project_import",
            &prepared,
            &project_name,
            &origin,
        )?;
        let policy = LimitsPolicy::load(&limits_path).map_err(map_policy_error)?;
        let warnings = script_import_limit_warnings(
            &policy,
            prepared.script_bytes.len(),
            &prepared.stl_assets,
        );
        if let Some(gate) = limit_approval::check_import_limits(
            &limits_path,
            &content_sha256,
            &warnings,
            &policy,
            limit_consent,
        )? {
            return Ok(ScriptImportOutcome::Gate(gate));
        }

        build_project_from_prepared(
            &workspace_root,
            &project_name,
            &origin,
            prepared,
        )
        .map(ScriptImportOutcome::Created)
    })
    .await
    .map_err(|error| ApiError::internal(format!("script project task failed: {error}")))??;
    match outcome {
        ScriptImportOutcome::Created(resource) => {
            Ok((StatusCode::CREATED, Json(resource)).into_response())
        }
        ScriptImportOutcome::Gate(resource) => {
            Ok((StatusCode::CONFLICT, Json(resource)).into_response())
        }
    }
}

enum ScriptImportOutcome {
    Created(ProjectFromScriptResource),
    Gate(ProjectFromScriptLimitGateResource),
}

struct ResolvedScriptSource {
    name: String,
    text: String,
    script_dir: Option<PathBuf>,
}

async fn active_session_dir(state: &AppState) -> Option<PathBuf> {
    let guard = state.current_live_state.read().await;
    guard.as_ref().and_then(snapshot_session_dir)
}

fn ensure_python_script_extension(path: &FsPath) -> Result<(), ApiError> {
    let valid = path
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.to_ascii_lowercase().ends_with(".py"));
    if !valid {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_script_path",
            format!(
                "script path '{}' must end with the .py extension",
                path.display()
            ),
        ));
    }
    Ok(())
}

fn parse_script_workspace_item_id(raw: &str) -> Result<i64, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 18 || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_workspace_item_id",
            format!("invalid script_item_id '{trimmed}': expected decimal string"),
        ));
    }
    trimmed.parse::<i64>().map_err(|_| {
        ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_workspace_item_id",
            format!("invalid script_item_id '{trimmed}'"),
        )
    })
}

fn validate_inline_script_source(
    source: ProjectFromScriptSource,
) -> Result<ResolvedScriptSource, ApiError> {
    if source.name.trim().is_empty() {
        return Err(ApiError::bad_request("source.name must not be empty"));
    }
    if source.text.len() > SCRIPT_IMPORT_MAX_BYTES {
        return Err(ApiError::with_status_and_code(
            StatusCode::PAYLOAD_TOO_LARGE,
            "script_too_large",
            format!(
                "script text is {} bytes; the limit is {} bytes",
                source.text.len(),
                SCRIPT_IMPORT_MAX_BYTES
            ),
        ));
    }
    if source.text.contains('\0') {
        return Err(ApiError::bad_request(
            "source.text must not contain NUL characters",
        ));
    }
    Ok(ResolvedScriptSource {
        name: source.name,
        text: source.text,
        script_dir: None,
    })
}

fn read_verified_server_script(
    canonical: &FsPath,
    fallback_name: Option<String>,
) -> Result<ResolvedScriptSource, ApiError> {
    ensure_python_script_extension(canonical)?;
    let (content, size_bytes, _sha256, truncated) =
        read_utf8_file_bounded(canonical, DISK_SCRIPT_IMPORT_MAX_BYTES)?;
    if truncated || size_bytes > DISK_SCRIPT_IMPORT_MAX_BYTES {
        return Err(ApiError::with_status_and_code(
            StatusCode::PAYLOAD_TOO_LARGE,
            "script_too_large",
            format!(
                "script file is {size_bytes} bytes; the limit is {DISK_SCRIPT_IMPORT_MAX_BYTES} bytes"
            ),
        ));
    }
    let name = canonical
        .file_name()
        .and_then(OsStr::to_str)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or(fallback_name)
        .unwrap_or_else(|| "script.py".to_string());
    let script_dir = canonical.parent().map(FsPath::to_path_buf);
    Ok(ResolvedScriptSource {
        name,
        text: content,
        script_dir,
    })
}

async fn resolve_script_source(
    state: &AppState,
    request: &mut ProjectFromScriptRequest,
    session_dir: Option<&FsPath>,
) -> Result<ResolvedScriptSource, ApiError> {
    if !request
        .consent
        .as_ref()
        .is_some_and(|consent| consent.executed_by_user)
    {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "consent_required",
            "loading the model executes the script; \
             consent.executed_by_user must be true",
        ));
    }

    let inline_source = request.source.take();
    let script_item_id = request
        .script_item_id
        .take()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let server_path = request
        .server_path
        .take()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());

    let provided = usize::from(inline_source.is_some())
        + usize::from(script_item_id.is_some())
        + usize::from(server_path.is_some());
    if provided == 0 {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "source_required",
            "provide one of source {name, text}, script_item_id, or server_path",
        ));
    }
    if provided > 1 {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "ambiguous_script_source",
            "provide exactly one of source, script_item_id, or server_path",
        ));
    }

    if let Some(source) = inline_source {
        return validate_inline_script_source(source);
    }

    let policy = state.data_root_policy.clone();
    let session_dir_owned = session_dir.map(FsPath::to_path_buf);

    if let Some(item_str) = script_item_id {
        let db_path = workspace_db_path(state)?;
        return tokio::task::spawn_blocking(move || {
            let item_id = parse_script_workspace_item_id(&item_str)?;
            let (workspace, _) = Workspace::open(&db_path).map_err(|error| {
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
            if item.kind != ItemKind::Script {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "invalid_workspace_item_kind",
                    format!("workspace item '{item_id}' is not a script"),
                ));
            }
            if policy.is_locked()
                && !policy
                    .is_path_within_policy(FsPath::new(&item.path), session_dir_owned.as_deref())
            {
                return Err(ApiError::with_status_and_code(
                    StatusCode::FORBIDDEN,
                    "path_outside_data_root",
                    format!(
                        "workspace script item '{item_id}' lies outside the server data_root policy"
                    ),
                ));
            }
            let resolved =
                policy.resolve_existing_entry(&item.path, session_dir_owned.as_deref())?;
            read_verified_server_script(&resolved.canonical, Some(item.name))
        })
        .await
        .map_err(|error| ApiError::internal(format!("script source lookup task failed: {error}")))?;
    }

    let raw_path = server_path.expect("validated single source selector");
    tokio::task::spawn_blocking(move || {
        let resolved = policy.resolve_existing_entry(&raw_path, session_dir_owned.as_deref())?;
        read_verified_server_script(&resolved.canonical, None)
    })
    .await
    .map_err(|error| ApiError::internal(format!("script source read task failed: {error}")))?
}

pub(crate) enum ScriptPreviewCapture {
    Scene(SceneDocument),
    LimitGate(ProjectFromScriptLimitGateResource),
}

/// Evaluate the authored scene in a request-owned temporary directory and
/// apply the same one-time script-size decision as project imports.
pub(crate) async fn capture_script_preview(
    state: &AppState,
    mut request: ProjectFromScriptRequest,
    capture_slot: tokio::sync::OwnedSemaphorePermit,
) -> Result<ScriptPreviewCapture, ApiError> {
    let session_dir = active_session_dir(state).await;
    let source = resolve_script_source(state, &mut request, session_dir.as_deref()).await?;
    let limit_consent = request.limit_consent.take();
    let repo_root = state.repo_root.clone();
    let workspace_root = state.current_workspace_root.clone();
    let limits_path = workspace_db_path(state)?;
    tokio::task::spawn_blocking(move || {
        // Keep the slot until Python exits, even if the HTTP request is cancelled.
        let _capture_slot = capture_slot;
        let files = ScriptCaptureFiles::stage(&workspace_root, &source.name, source.text.as_bytes())?;
        let scene = parse_exported_script_scene(export_script_scene(&repo_root, &files)?)?;
        let content_sha256 = script_preview_content_sha256(&source.name, source.text.as_bytes())?;
        let policy = LimitsPolicy::load(&limits_path).map_err(map_policy_error)?;
        let warnings = script_import_limit_warnings(&policy, source.text.len(), &[]);
        if let Some(gate) = limit_approval::check_import_limits(
            &limits_path,
            &content_sha256,
            &warnings,
            &policy,
            limit_consent,
        )? {
            return Ok(ScriptPreviewCapture::LimitGate(gate));
        }
        Ok(ScriptPreviewCapture::Scene(scene))
    })
    .await
    .map_err(|error| ApiError::internal(format!("script preview task failed: {error}")))?
}

/// File stem of a user-supplied name, reduced to a safe project name.
fn script_stem(name: &str) -> String {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let stem = leaf.rsplit_once('.').map_or(leaf, |(stem, _)| stem).trim();
    if stem.is_empty() {
        "script".to_string()
    } else {
        stem.to_string()
    }
}

/// A file name that is safe inside the private directory and keeps the stem
/// the script would have had (helper metadata derives names from it).
fn safe_script_file_name(name: &str) -> String {
    let stem: String = script_stem(name)
        .chars()
        .map(|character| {
            if character.is_alphanumeric() || character == '_' || character == '-' {
                character
            } else {
                '_'
            }
        })
        .collect();
    let stem = stem.trim_matches('_');
    format!("{}.py", if stem.is_empty() { "script" } else { stem })
}

struct PrivateDirGuard(PathBuf);

impl Drop for PrivateDirGuard {
    fn drop(&mut self) {
        // The directory is created by this request with a unique name and only
        // holds the script, helper logs and helper outputs.
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tail_chars(text: &str, limit: usize) -> String {
    let trimmed = text.trim();
    let count = trimmed.chars().count();
    if count <= limit {
        trimmed.to_string()
    } else {
        let skipped: String = trimmed.chars().skip(count - limit).collect();
        format!("...{skipped}")
    }
}

/// The last non-empty line of a Python traceback is the exception itself; a
/// round-trip note quotes that line, not the whole stack.
fn exception_summary(text: &str) -> String {
    let line = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("no message");
    head_chars(line, MAX_NOTE_CHARS)
}

fn head_chars(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        text.to_string()
    } else {
        format!("{}...", text.chars().take(limit).collect::<String>())
    }
}

/// Map a failed helper invocation. Script faults (non-zero exit, deadline, log
/// overflow) become a typed 422; a missing interpreter stays a server error.
fn script_failure_from_run_error(error: ApiError, action: &str) -> ApiError {
    let message = error.message.clone();
    if message.contains("deadline") {
        return ApiError::with_status_and_code(
            StatusCode::UNPROCESSABLE_ENTITY,
            "script_export_timeout",
            format!("{action}: {message}"),
        );
    }
    if message.contains("log") && message.contains("limit") {
        return ApiError::with_status_and_code(
            StatusCode::UNPROCESSABLE_ENTITY,
            "script_export_too_large",
            format!("{action}: {message}"),
        );
    }
    error
}

/// Parse the helper's JSON answer. A script that prints to stdout must not
/// break the export, so the last non-empty line is the answer.
fn parse_helper_json(stdout: &[u8]) -> Result<Value, String> {
    let text = String::from_utf8_lossy(stdout);
    let line = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .ok_or_else(|| "the helper printed nothing".to_string())?;
    serde_json::from_str(line).map_err(|error| format!("the helper answer is not JSON ({error})"))
}

fn helper_args(subcommand: &str, script: &FsPath, extra: &[&str]) -> Vec<String> {
    let mut args = vec![
        "-m".to_string(),
        "fullmag.runtime.helper".to_string(),
        subcommand.to_string(),
        "--script".to_string(),
        script.display().to_string(),
    ];
    args.extend(extra.iter().map(|value| (*value).to_string()));
    args
}

/// Run a script-executing helper command. `Ok(Err(stderr))` is a script fault.
fn run_script_helper(
    repo_root: &FsPath,
    private_dir: &FsPath,
    args: &[String],
    action: &str,
) -> Result<Result<Value, String>, ApiError> {
    let output = crate::script::run_python_helper_bounded(repo_root, private_dir, args)
        .map_err(|error| script_failure_from_run_error(error, action))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Ok(Err(tail_chars(&stderr, MAX_STDERR_CHARS)));
    }
    match parse_helper_json(&output.stdout) {
        Ok(value) => Ok(Ok(value)),
        Err(reason) => Ok(Err(reason)),
    }
}

struct ScriptCaptureFiles {
    directory: PrivateDirGuard,
    script_path: PathBuf,
    source_snapshot: PathBuf,
}

impl ScriptCaptureFiles {
    fn stage(workspace: &FsPath, name: &str, bytes: &[u8]) -> Result<Self, ApiError> {
        fs::create_dir_all(workspace).map_err(|error| {
            ApiError::internal(format!("failed to prepare script import workspace: {error}"))
        })?;
        let path = workspace.join(format!(".fullmag-script-import-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir(&path).map_err(|error| {
            ApiError::internal(format!("failed to create private script import directory: {error}"))
        })?;
        let directory = PrivateDirGuard(path);
        let script_path = directory.0.join(safe_script_file_name(name));
        fs::write(&script_path, bytes).map_err(|error| {
            ApiError::internal(format!("failed to write the private script copy: {error}"))
        })?;
        // Each helper reads the same accepted bytes. The script path is its logical origin.
        let source_snapshot = directory.0.join(".fullmag-source-snapshot.bin");
        fs::write(&source_snapshot, bytes).map_err(|error| {
            ApiError::internal(format!("failed to write the private source snapshot: {error}"))
        })?;
        Ok(Self { directory, script_path, source_snapshot })
    }
}

fn export_script_scene(repo_root: &FsPath, files: &ScriptCaptureFiles) -> Result<Value, ApiError> {
    let source_snapshot = files.source_snapshot.display().to_string();
    let args = helper_args(
        "export-scene-document",
        &files.script_path,
        &["--source-snapshot", &source_snapshot],
    );
    match run_script_helper(repo_root, &files.directory.0, &args, "scene export")? {
        Ok(value) => Ok(value),
        Err(stderr) => Err(ApiError::unprocessable_with_code(
            "script_export_failed",
            format!("the script could not be exported to a scene document: {stderr}"),
        )),
    }
}

fn parse_exported_script_scene(value: Value) -> Result<SceneDocument, ApiError> {
    if value.get("version").and_then(Value::as_str) != Some("scene.v2") {
        return Err(ApiError::unprocessable_with_code(
            "script_export_failed",
            "the helper did not return a scene.v2 document",
        ));
    }
    serde_json::from_value(value).map_err(|error| {
        ApiError::unprocessable_with_code(
            "script_export_failed",
            format!("the exported scene document is not valid: {error}"),
        )
    })
}

struct PreparedScriptImport {
    script_name: String,
    script_bytes: Vec<u8>,
    scene_value: Value,
    scene_document: SceneDocument,
    fidelity: ScriptFidelityResource,
    stl_assets: Vec<fullmag_application::OpaqueAsset>,
}

fn prepare_script_import(
    repo_root: &FsPath,
    workspace_root: &FsPath,
    stl_base_dir: &FsPath,
    stl_allowed_roots: &[PathBuf],
    script_name: &str,
    script_bytes: Vec<u8>,
) -> Result<PreparedScriptImport, ApiError> {
    let files = ScriptCaptureFiles::stage(workspace_root, script_name, &script_bytes)?;
    let private_dir = &files.directory.0;
    let mut scene_value = export_script_scene(repo_root, &files)?;
    let mut scene_document = parse_exported_script_scene(scene_value.clone())?;

    // 2. Fidelity: a verdict, never an assumption.
    let mut fidelity = check_round_trip(
        repo_root,
        private_dir,
        &files.script_path,
        &files.source_snapshot,
        &scene_document,
    );
    if let Err(error) = validate_scene_document_for_authoring(&scene_document) {
        fidelity.notes.push(format!(
            "the exported scene does not pass authoring validation: {}",
            head_chars(&error.to_string(), MAX_NOTE_CHARS)
        ));
    }

    // Resolve local STL references relative to the script directory (or active
    // session/workspace when inline) strictly within the caller's allowed roots
    // (`DataRootPolicy` + script dir + active `session_dir`).
    let stl_assets = imported_geometry_sources::capture_and_bundle_stl_sources(
        &mut scene_document,
        stl_base_dir,
        stl_allowed_roots,
    )?;
    imported_geometry_sources::patch_scene_asset_fields(&mut scene_value, &scene_document)?;

    Ok(PreparedScriptImport {
        script_name: script_name.to_string(),
        script_bytes,
        scene_value,
        scene_document,
        fidelity,
        stl_assets,
    })
}

#[derive(Serialize)]
struct ScriptImportContentIdentity<'a> {
    schema: &'static str,
    operation: &'static str,
    source_name: &'a str,
    source_sha256: String,
    project_name: Option<&'a str>,
    origin: Option<&'a str>,
    stl_assets: Vec<ScriptImportAssetIdentity<'a>>,
}

#[derive(Serialize)]
struct ScriptImportAssetIdentity<'a> {
    archive_path: &'a str,
    size_bytes: usize,
    sha256: String,
}

fn import_content_sha256(
    operation: &'static str,
    prepared: &PreparedScriptImport,
    project_name: &str,
    origin: &str,
) -> Result<String, ApiError> {
    let mut stl_assets = prepared
        .stl_assets
        .iter()
        .map(|asset| ScriptImportAssetIdentity {
            archive_path: asset.path(),
            size_bytes: asset.bytes().len(),
            sha256: format!("{:x}", Sha256::digest(asset.bytes())),
        })
        .collect::<Vec<_>>();
    stl_assets.sort_by(|left, right| left.archive_path.cmp(right.archive_path));
    let identity = ScriptImportContentIdentity {
        schema: "fullmag.script-import-content.v1",
        operation,
        source_name: &prepared.script_name,
        source_sha256: format!("{:x}", Sha256::digest(&prepared.script_bytes)),
        project_name: Some(project_name),
        origin: Some(origin),
        stl_assets,
    };
    let bytes = serde_json::to_vec(&identity).map_err(|error| {
        ApiError::internal(format!("failed to serialize script import identity: {error}"))
    })?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn script_preview_content_sha256(source_name: &str, source_bytes: &[u8]) -> Result<String, ApiError> {
    let identity = ScriptImportContentIdentity {
        schema: "fullmag.script-import-content.v1",
        operation: "script_preview",
        source_name,
        source_sha256: format!("{:x}", Sha256::digest(source_bytes)),
        project_name: None,
        origin: None,
        stl_assets: Vec::new(),
    };
    let bytes = serde_json::to_vec(&identity).map_err(|error| {
        ApiError::internal(format!("failed to serialize script preview identity: {error}"))
    })?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn script_import_limit_warnings(
    policy: &LimitsPolicy,
    source_bytes: usize,
    stl_assets: &[fullmag_application::OpaqueAsset],
) -> Vec<LimitWarning> {
    let mut warnings = Vec::new();
    if let Some(warning) = policy.maximum_warning(
        LimitId::ScriptImportBytes,
        source_bytes as u64,
        None,
    ) {
        warnings.push(warning);
    }
    for asset in stl_assets {
        if let Some(warning) = policy.maximum_warning(
            LimitId::StlImportBytes,
            asset.bytes().len() as u64,
            None,
        ) {
            warnings.push(warning);
        }
    }
    warnings
}

fn build_project_from_prepared(
    workspace_root: &FsPath,
    project_name: &str,
    origin: &str,
    prepared: PreparedScriptImport,
) -> Result<ProjectFromScriptResource, ApiError> {
    let PreparedScriptImport {
        script_name,
        script_bytes,
        scene_value,
        scene_document,
        fidelity,
        stl_assets,
    } = prepared;

    // 3. Build the project: scene, embedded script, metadata, provenance.
    let sha256 = format!("{:x}", Sha256::digest(&script_bytes));
    let sha12 = &sha256[..12];
    let exported_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let script_leaf = script_name.rsplit(['/', '\\']).next().unwrap_or(&script_name);

    let mut application = ProjectApplication::new(FileProjectRepository::new());
    let created = application
        .create(CreateProjectRequest::new(project_name.to_string()))
        .map_err(|error| ApiError::bad_request(format!("invalid_project_document: {error}")))?;
    let mut draft = application
        .current_document()
        .cloned()
        .ok_or_else(|| ApiError::internal("project application has no current document"))?;
    draft
        .replace_scene(
            RawJsonEnvelope::from_value(scene_value.clone())
                .map_err(|error| ApiError::bad_request(format!("invalid scene document: {error}")))?,
        )
        .map_err(|error| ApiError::bad_request(format!("invalid scene document: {error}")))?;

    let fidelity_json = json!({
        "scene_exported": fidelity.scene_exported,
        "round_trip": fidelity.round_trip,
        "notes": fidelity.notes,
    });
    let script_meta = json!({
        "schema": "fullmag.script_source.v1",
        "sha256": sha256,
        "name": script_leaf,
        "origin": origin,
        "exported_at": exported_at,
        "fidelity": fidelity_json,
    });
    let provenance = json!({
        "authors": [],
        "history": [{
            "revision": created.revision,
            "at": exported_at,
            "kind": "import",
            "summary": format!("Created from script {script_leaf} ({sha12})"),
        }],
        "runs": [],
    });
    let to_bytes = |value: &Value| {
        serde_json::to_vec_pretty(value)
            .map_err(|error| ApiError::internal(format!("failed to serialize metadata: {error}")))
    };
    for (path, bytes) in [
        (EMBEDDED_SCRIPT_PATH, script_bytes.clone()),
        (EMBEDDED_SCRIPT_META_PATH, to_bytes(&script_meta)?),
        (PROVENANCE_PATH, to_bytes(&provenance)?),
    ] {
        draft.opaque_documents.push(
            OpaqueDocument::new(path, bytes)
                .map_err(|error| ApiError::internal(format!("invalid entry path: {error}")))?,
        );
    }
    draft.assets.extend(stl_assets.iter().cloned());
    draft
        .validate_for_save()
        .map_err(|error| ApiError::bad_request(format!("invalid project archive: {error}")))?;
    let view = application
        .replace_draft(draft, created.revision)
        .map_err(super::projects::map_authoring_application_error)?;
    let archive = encode_current(&application)?;
    if archive.len() > PROJECT_ARCHIVE_MAX_BYTES {
        return Err(ApiError::bad_request(format!(
            "project archive exceeds {PROJECT_ARCHIVE_MAX_BYTES} byte transport limit"
        )));
    }
    // The project stores portable project/assets/... references. Activation
    // receives a verified private cache path created only from those bytes.
    let mut activation_scene_document = scene_document;
    imported_geometry_sources::materialize_embedded_stl_sources(
        &mut activation_scene_document,
        &stl_assets,
        workspace_root,
    )?;
    let mut activation_scene_value = scene_value;
    imported_geometry_sources::patch_scene_asset_fields(
        &mut activation_scene_value,
        &activation_scene_document,
    )?;
    let activation_scene = activation_scene_value
        .as_object()
        .ok_or_else(|| ApiError::internal("exported scene is not an object"))?
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let project = resource_from_application(&application, view, archive)?;
    Ok(ProjectFromScriptResource {
        scene_document: Some(activation_scene),
        project,
        script_import: ProjectScriptImportResource {
            name: script_leaf.to_string(),
            sha256,
            origin: origin.to_string(),
            exported_at,
            script_path: EMBEDDED_SCRIPT_PATH.to_string(),
            fidelity,
        },
    })
}

/// Re-render the scene to Python and compare the lowering of the original
/// script with the lowering of the re-rendered one. Both go through the
/// lightweight `export-run-config` so grid, materials and study stages are
/// comparable. The study pipeline document is not compared: it carries import
/// metadata that a scene-derived script never reproduces; the stage list covers
/// what it describes.
fn check_round_trip(
    repo_root: &FsPath,
    private_dir: &FsPath,
    script_path: &FsPath,
    source_snapshot: &FsPath,
    scene_document: &SceneDocument,
) -> ScriptFidelityResource {
    let mut fidelity = ScriptFidelityResource {
        scene_exported: true,
        round_trip: ScriptRoundTripState::NotChecked,
        notes: Vec::new(),
    };
    let lowered_original = match lower_script(
        repo_root,
        private_dir,
        script_path,
        Some(source_snapshot),
        "original script",
    ) {
        Ok(value) => value,
        Err(message) => {
            fidelity.notes.push(format!(
                "round trip not checked: the original script could not be lowered to ProblemIR ({message})"
            ));
            return fidelity;
        }
    };

    let rendered_path = private_dir.join("roundtrip_rendered.py");
    if let Err(error) = crate::script::render_scene_document_via_python_helper_bounded(
        repo_root,
        private_dir,
        &rendered_path,
        scene_document,
    ) {
        fidelity.round_trip = ScriptRoundTripState::Failed;
        fidelity.notes.push(format!(
            "the scene could not be rendered back to Python: {}",
            exception_summary(&error.message)
        ));
        return fidelity;
    }
    let lowered_rendered = match lower_script(
        repo_root,
        private_dir,
        &rendered_path,
        None,
        "rendered script",
    ) {
        Ok(value) => value,
        Err(message) => {
            fidelity.round_trip = ScriptRoundTripState::Failed;
            fidelity.notes.push(format!(
                "the scene rendered back to Python does not load: {message}"
            ));
            return fidelity;
        }
    };

    let mismatches = compare_lowered(&lowered_original, &lowered_rendered);
    if mismatches.is_empty() {
        fidelity.round_trip = ScriptRoundTripState::Verified;
        fidelity.notes.push(
            "compared with a second evaluation of the original script: geometry, materials, magnets and initial state, regions, FDM grid, FEM mesh policy, runtime request, study dynamics and stages; exact antenna and transport declarations in the model, stages and authoring inventory"
                .to_string(),
        );
    } else {
        fidelity.round_trip = ScriptRoundTripState::Failed;
        fidelity.notes.extend(mismatches);
    }
    fidelity
}

fn lower_script(
    repo_root: &FsPath,
    private_dir: &FsPath,
    script: &FsPath,
    source_snapshot: Option<&FsPath>,
    label: &str,
) -> Result<Value, String> {
    let snapshot_arg = source_snapshot.map(|path| path.display().to_string());
    let mut extra = vec!["--skip-geometry-assets"];
    if let Some(snapshot) = snapshot_arg.as_deref() {
        extra.extend(["--source-snapshot", snapshot]);
    }
    let args = helper_args("export-run-config", script, &extra);
    match run_script_helper(repo_root, private_dir, &args, label) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(stderr)) => Err(exception_summary(&stderr)),
        Err(error) => Err(exception_summary(&error.message)),
    }
}

fn numbers_close(a: f64, b: f64) -> bool {
    let scale = a.abs().max(b.abs());
    (a - b).abs() <= 1e-9 * scale.max(f64::MIN_POSITIVE)
}

/// Structural JSON equality with a relative tolerance for numbers; keys in
/// `ignored` (such as generated names) are skipped in objects.
fn json_close(a: &Value, b: &Value, ignored: &[&str]) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => numbers_close(x, y),
            _ => x == y,
        },
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| json_close(x, y, ignored))
        }
        (Value::Object(x), Value::Object(y)) => {
            let keys = |map: &serde_json::Map<String, Value>| {
                map.keys()
                    .filter(|key| !ignored.contains(&key.as_str()))
                    .cloned()
                    .collect::<std::collections::BTreeSet<_>>()
            };
            let (kx, ky) = (keys(x), keys(y));
            kx == ky && kx.iter().all(|key| json_close(&x[key], &y[key], ignored))
        }
        _ => a == b,
    }
}

fn pointer<'a>(value: &'a Value, path: &str) -> &'a Value {
    value.pointer(path).unwrap_or(&Value::Null)
}

fn mismatch(field: &str, original: &Value, rendered: &Value) -> String {
    format!(
        "{field} differs: original {} versus re-rendered {}",
        head_chars(&original.to_string(), MAX_NOTE_CHARS / 2),
        head_chars(&rendered.to_string(), MAX_NOTE_CHARS / 2)
    )
}

/// Canonicalisation 1: a `translate` wrapper whose offset is the zero vector
/// does not move anything, so it is replaced by its base geometry. The scene
/// renderer writes geometries without such a no-op wrapper.
fn strip_zero_translations(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let is_zero_translate = map.get("kind").and_then(Value::as_str) == Some("translate")
                && map
                    .get("by")
                    .and_then(Value::as_array)
                    .is_some_and(|by| by.iter().all(|item| item.as_f64() == Some(0.0)));
            if is_zero_translate {
                if let Some(base) = map.get("base") {
                    return strip_zero_translations(base);
                }
            }
            Value::Object(
                map.iter()
                    .map(|(key, item)| (key.clone(), strip_zero_translations(item)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(strip_zero_translations).collect()),
        other => other.clone(),
    }
}

/// Canonicalisation 2: a Zeeman term with the zero field vector contributes no
/// field and no energy, so it equals the absence of the term. A script that
/// never sets an external field and a scene whose external field is zero must
/// not be reported as different. Non-zero fields are always compared.
fn without_zero_zeeman(terms: &Value) -> Value {
    match terms.as_array() {
        Some(items) => Value::Array(
            items
                .iter()
                .filter(|term| {
                    let is_zeeman = term.get("kind").and_then(Value::as_str) == Some("zeeman");
                    let zero_field = term
                        .get("B")
                        .and_then(Value::as_array)
                        .is_some_and(|b| b.iter().all(|item| item.as_f64() == Some(0.0)));
                    !(is_zeeman && zero_field)
                })
                .cloned()
                .collect(),
        ),
        None => terms.clone(),
    }
}

/// Preserve authored source identities, parameter values and field presence.
/// Both inputs are canonical Python helper exports: missing, null and empty
/// collections are distinct, and integer identifiers never pass through f64.
fn antenna_transport_summary(document: &Value) -> Value {
    let ir = pointer(document, "/ir");
    let fields = [
        "field_drives",
        "antenna_port_modes",
        "antenna_field_solve_stages",
        "antenna_target_projections",
        "solved_antenna_drives",
        "antenna_spectrum_requests",
        "current_modules",
        "spin_transport_modules",
        "spin_torque_modules",
        "current_density",
        "stt_degree",
        "stt_spin_polarization",
        "stt_lambda",
        "stt_epsilon_prime",
        "stt_fixed_layer_position",
        "stt_thickness",
        "stt_beta",
        "material_parameter_fields",
        "physics_graph",
        "physics_objects",
        "excitation_analysis",
    ]
    .into_iter()
    .filter_map(|key| ir.get(key).map(|value| (key.to_string(), value.clone())))
    .collect::<serde_json::Map<String, Value>>();
    let mut summary = serde_json::Map::new();
    summary.insert("ir".to_string(), Value::Object(fields));
    if let Some(inventory) = document.get("antenna_inventory") {
        summary.insert("antenna_inventory".to_string(), inventory.clone());
    }
    Value::Object(summary)
}

fn stage_summary(stage: &Value) -> Value {
    json!({
        "default_until_seconds": stage.get("default_until_seconds"),
        "action": stage.get("action"),
        "study_kind": stage.pointer("/ir/study/kind"),
        "study_dynamics": stage.pointer("/ir/study/dynamics"),
        "runtime_request": runtime_request_summary(stage),
        "energy_terms": without_zero_zeeman(pointer(stage, "/ir/energy_terms")),
    })
}

/// Requested execution intent: backend, device, mode and precision, with
/// `auto` kept verbatim.
fn runtime_request_summary(document: &Value) -> Value {
    let selection = pointer(document, "/ir/problem_meta/runtime_metadata/runtime_selection");
    json!({
        "requested_backend": pointer(document, "/ir/backend_policy/requested_backend"),
        "execution_precision": pointer(document, "/ir/backend_policy/execution_precision"),
        "device": selection.get("device"),
        "device_index": selection.get("device_index"),
        "execution_mode": selection.get("execution_mode"),
    })
}

fn stage_list(document: &Value) -> Vec<Value> {
    pointer(document, "/stages")
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Compare the key physics fields of two `export-run-config` documents.
/// Returns one note per differing field; an empty list means they agree.
///
/// Documented canonicalisations, each equivalence-preserving:
/// 1. no-op zero `translate` wrappers are dropped from geometries;
/// 2. a zero-field Zeeman term equals no Zeeman term (top level and per stage);
/// 3. a legacy script without a stage list (`Problem` with one study) equals
///    the scene's single explicit stage: the original is compared as one stage
///    built from its own study, energy terms and `default_until_seconds`.
fn compare_lowered(original: &Value, rendered: &Value) -> Vec<String> {
    const NAME_KEYS: &[&str] = &["name"];
    let original_stages = stage_list(original);
    let rendered_stages = stage_list(rendered);
    let legacy_single_stage = original_stages.is_empty() && rendered_stages.len() == 1;

    let mut notes = Vec::new();
    let mut check = |label: &str, a: &Value, b: &Value, ignored: &[&str]| {
        if !json_close(a, b, ignored) {
            notes.push(mismatch(label, a, b));
        }
    };
    check(
        "geometry",
        &strip_zero_translations(pointer(original, "/ir/geometry/entries")),
        &strip_zero_translations(pointer(rendered, "/ir/geometry/entries")),
        NAME_KEYS,
    );
    check(
        "materials",
        pointer(original, "/ir/materials"),
        pointer(rendered, "/ir/materials"),
        NAME_KEYS,
    );
    check(
        "FDM grid cell",
        pointer(original, "/ir/backend_policy/discretization_hints/fdm/cell"),
        pointer(rendered, "/ir/backend_policy/discretization_hints/fdm/cell"),
        &[],
    );
    check(
        "energy terms",
        &without_zero_zeeman(pointer(original, "/ir/energy_terms")),
        &without_zero_zeeman(pointer(rendered, "/ir/energy_terms")),
        &[],
    );
    // Magnets carry the initial magnetization (preset, seed, parameters);
    // names and generated references are compared through geometry/materials.
    check(
        "magnets and initial state",
        pointer(original, "/ir/magnets"),
        pointer(rendered, "/ir/magnets"),
        &["name", "object_id", "region", "material"],
    );
    check(
        "regions",
        pointer(original, "/ir/regions"),
        pointer(rendered, "/ir/regions"),
        NAME_KEYS,
    );
    check(
        "object regions",
        pointer(original, "/ir/object_regions"),
        pointer(rendered, "/ir/object_regions"),
        NAME_KEYS,
    );
    check(
        "runtime request",
        &runtime_request_summary(original),
        &runtime_request_summary(rendered),
        &[],
    );
    // A shell's region operations determine its realized topology even if
    // both renderings have the same maximum size and mesh order.
    let operations = "/ir/problem_meta/runtime_metadata/mesh_workflow/operations";
    let has_shell = |value: &Value| {
        pointer(value, operations)
            .as_array()
            .is_some_and(|ops| ops.iter().any(|op| op["kind"] == "woodpile_shell"))
    };
    if has_shell(original) || has_shell(rendered) {
        check(
            "ordered shell operations",
            pointer(original, operations),
            pointer(rendered, operations),
            &[],
        );
    }
    // The FEM mesh source path is private to each evaluation; order, size and
    // demag solver policy are the authored mesh policy.
    check(
        "FEM mesh policy",
        pointer(original, "/ir/backend_policy/discretization_hints/fem"),
        pointer(rendered, "/ir/backend_policy/discretization_hints/fem"),
        &["mesh"],
    );
    if !legacy_single_stage {
        check(
            "study kind",
            pointer(original, "/ir/study/kind"),
            pointer(rendered, "/ir/study/kind"),
            &[],
        );
        check(
            "study dynamics",
            pointer(original, "/ir/study/dynamics"),
            pointer(rendered, "/ir/study/dynamics"),
            &[],
        );
    }

    let summaries = |stages: &[Value]| Value::Array(stages.iter().map(stage_summary).collect());
    let original_summary = if legacy_single_stage {
        Value::Array(vec![stage_summary(&json!({
            "default_until_seconds": original.get("default_until_seconds"),
            "action": Value::Null,
            "ir": original.get("ir"),
        }))])
    } else {
        summaries(&original_stages)
    };
    let rendered_summary = summaries(&rendered_stages);
    check("study stages", &original_summary, &rendered_summary, &[]);

    let original_physics = antenna_transport_summary(original);
    let rendered_physics = antenna_transport_summary(rendered);
    if original_physics != rendered_physics {
        notes.push(mismatch(
            "antenna and transport declarations",
            &original_physics,
            &rendered_physics,
        ));
    }
    let original_stage_physics = if legacy_single_stage {
        vec![antenna_transport_summary(&json!({"ir": original.get("ir")}))]
    } else {
        original_stages.iter().map(antenna_transport_summary).collect()
    };
    let rendered_stage_physics: Vec<Value> = rendered_stages
        .iter()
        .map(antenna_transport_summary)
        .collect();
    if original_stage_physics != rendered_stage_physics {
        notes.push(mismatch(
            "stage antenna and transport declarations",
            &Value::Array(original_stage_physics),
            &Value::Array(rendered_stage_physics),
        ));
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_script_and_stl_import_budgets_leave_the_preflight_empty() {
        let policy = LimitsPolicy::default();
        let stl = fullmag_application::OpaqueAsset::new(
            "project/assets/surface.stl",
            vec![0_u8; 8],
            None,
        )
        .unwrap();

        assert!(script_import_limit_warnings(&policy, 128, &[stl]).is_empty());
    }

    #[test]
    fn comparison_detects_lost_shell_refinement_and_changed_split_budget() {
        let ops = json!([
            {"kind": "woodpile_shell", "object_id": "ni", "params": {"cap_start": 1.9e-6}},
            {"kind": "refine_region", "object_id": "ni", "params": {"splits": 14500}}
        ]);
        let original = json!({"ir": {"problem_meta": {"runtime_metadata": {
            "mesh_workflow": {"operations": ops}
        }}}});
        assert!(compare_lowered(&original, &original).is_empty());
        for replacement in [json!([]), json!([ops[0], ops[1], ops[1]])] {
            let mut changed = original.clone();
            changed["ir"]["problem_meta"]["runtime_metadata"]["mesh_workflow"]["operations"] =
                replacement;
            assert!(!compare_lowered(&original, &changed).is_empty());
        }
        let mut changed = original.clone();
        let workflow = &mut changed["ir"]["problem_meta"]["runtime_metadata"]["mesh_workflow"];
        workflow["operations"][1]["params"]["splits"] = json!(6500);
        assert!(!compare_lowered(&original, &changed).is_empty());
    }

    #[test]
    fn comparison_checks_source_cut_and_stage_current_parameters_exactly() {
        let ir = json!({
            "antenna_port_modes": [{"id": "loop_port", "normalization": {
                "kind": "source_cut_rt0", "source_cut_ref": "inlet_cut",
                "orientation": "minus_outward"}}],
            "current_modules": [{"name": "antenna_charge", "structured_current_closure": {
                "source_cuts": [{"source_cut_id": "inlet_cut", "drive": {
                    "potential_jump_V": 0.25}}]}}]
        });
        let original = json!({"ir": ir, "stages": [{"ir": ir}]});
        assert!(compare_lowered(&original, &original).is_empty());
        let mut changed_cut = original.clone();
        changed_cut["ir"]["antenna_port_modes"][0]["normalization"]["source_cut_ref"] =
            json!("other_cut");
        assert!(compare_lowered(&original, &changed_cut)
            .iter().any(|note| note.starts_with("antenna and transport declarations differs")));
        let mut changed_stage = original.clone();
        // This is below the legacy relative float tolerance; authored intent
        // must still be preserved even when only a per-stage IR changes.
        changed_stage["stages"][0]["ir"]["current_modules"][0]
            ["structured_current_closure"]["source_cuts"][0]["drive"]["potential_jump_V"] =
            json!(0.250000000001);
        assert!(compare_lowered(&original, &changed_stage)
            .iter().any(|note| note.starts_with("stage antenna and transport declarations differs")));
    }

    #[test]
    fn comparison_checks_authoring_inventory_outside_execution_ir() {
        let original = json!({"ir": {"solved_antenna_drives": []},
            "antenna_inventory": {"solved_antenna_drives": [{
                "id": "drive", "peak_current_a": 0.001}]}});
        let mut changed = original.clone();
        changed["antenna_inventory"]["solved_antenna_drives"][0]["peak_current_a"] =
            json!(0.002);
        assert!(!compare_lowered(&original, &changed).is_empty());
        changed.as_object_mut().unwrap().remove("antenna_inventory");
        assert!(!compare_lowered(&original, &changed).is_empty());
    }

    #[test]
    fn comparison_keeps_global_inventory_out_of_legacy_stage_fallback() {
        let ir = json!({"antenna_port_modes": [], "current_modules": []});
        let inventory = json!({"solved_antenna_drives": [{
            "id": "drive", "peak_current_a": 0.001}]});
        let original = json!({"ir": ir, "antenna_inventory": inventory});
        let rendered = json!({"ir": ir, "antenna_inventory": inventory,
            "stages": [{"ir": ir}]});
        assert!(compare_lowered(&original, &rendered).is_empty());
    }

    #[test]
    fn comparison_preserves_empty_presence_and_prepared_integer_identities() {
        let absent = json!({"ir": {}});
        let null = json!({"ir": {"antenna_port_modes": null}});
        let empty = json!({"ir": {"antenna_port_modes": []}});
        for (left, right) in [(&absent, &null), (&absent, &empty), (&null, &empty)] {
            assert!(!compare_lowered(left, right).is_empty());
            assert!(!compare_lowered(right, left).is_empty());
        }
        let original = json!({"ir": {"current_modules": [{
            "name": "source", "conservative_current_view": {
                "stable_vertex_ids": [9007199254740992u64, 9007199254740996u64,
                    9007199254741000u64]}}]}});
        let mut changed = original.clone();
        changed["ir"]["current_modules"][0]["conservative_current_view"]
            ["stable_vertex_ids"][0] = json!(9007199254740993u64);
        assert!(!compare_lowered(&original, &changed).is_empty());
    }

    #[test]
    fn comparison_checks_runtime_request_of_each_stage() {
        let ir = json!({"backend_policy": {"requested_backend": "fem",
            "execution_precision": "double"}, "problem_meta": {
                "runtime_metadata": {"runtime_selection": {"device": "cpu",
                    "device_index": 0, "execution_mode": "strict"}}}});
        let original = json!({"ir": ir, "stages": [{"ir": ir}]});
        for (field, value) in [("device", json!("gpu")),
            ("execution_mode", Value::Null), ("device_index", json!(1))] {
            let mut changed = original.clone();
            changed["stages"][0]["ir"]["problem_meta"]["runtime_metadata"]
                ["runtime_selection"][field] = value;
            assert!(compare_lowered(&original, &changed)
                .iter().any(|note| note.starts_with("study stages differs")));
        }
        for (field, value) in [("requested_backend", json!("fdm")),
            ("execution_precision", json!("single"))] {
            let mut changed = original.clone();
            changed["stages"][0]["ir"]["backend_policy"][field] = value;
            assert!(compare_lowered(&original, &changed)
                .iter().any(|note| note.starts_with("study stages differs")));
        }
    }

    #[test]
    fn safe_file_name_keeps_the_stem_and_drops_unsafe_characters() {
        assert_eq!(safe_script_file_name("dir/my model.py"), "my_model.py");
        assert_eq!(safe_script_file_name("..\\..\\x.py"), "x.py");
        assert_eq!(safe_script_file_name("   "), "script.py");
        assert_eq!(safe_script_file_name("łąka.py"), "łąka.py");
    }

    #[test]
    fn exception_summary_quotes_only_the_last_traceback_line() {
        let trace = "Traceback (most recent call last):
  File \"x.py\", line 1
ValueError: no fixed timestep

";
        assert_eq!(exception_summary(trace), "ValueError: no fixed timestep");
        assert_eq!(exception_summary("  
"), "no message");
    }

    #[test]
    fn helper_json_ignores_script_prints_before_the_answer() {
        let value = parse_helper_json(b"hello\n{\"a\": 1}\n\n").unwrap();
        assert_eq!(value["a"], 1);
        assert!(parse_helper_json(b"  \n").is_err());
    }

    #[test]
    fn comparison_ignores_names_and_tiny_float_noise_but_reports_real_changes() {
        let original = json!({
            "ir": {"geometry": {"entries": [{"name": "a", "size": [1e-7, 1e-7, 1e-8]}]},
                   "materials": [{"name": "m", "Ms": 8e5}],
                   "backend_policy": {"discretization_hints": {"fdm": {"cell": [3e-9, 3e-9, 2e-9]}}},
                   "study": {"kind": "time_evolution", "dynamics": {"integrator": "rk45"}}},
            "study_pipeline": null,
            "stages": [{"default_until_seconds": 1e-9, "action": "run"}]
        });
        let mut rendered = original.clone();
        rendered["ir"]["geometry"]["entries"][0]["name"] = json!("other");
        rendered["ir"]["materials"][0]["Ms"] = json!(8e5 * (1.0 + 1e-12));
        assert!(compare_lowered(&original, &rendered).is_empty());
        rendered["ir"]["study"]["dynamics"]["integrator"] = json!("heun");
        rendered["stages"] = json!([]);
        let notes = compare_lowered(&original, &rendered);
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes[0].starts_with("study dynamics differs"));
        assert!(notes[1].starts_with("study stages differs"));
        assert!(notes[2].starts_with("stage antenna and transport declarations differs"));
    }

    fn lowered_document(
        geometry: Value,
        energy_terms: Value,
        stages: Value,
        default_until: Value,
    ) -> Value {
        json!({
            "ir": {
                "geometry": {"entries": [geometry]},
                "materials": [{"name": "m", "Ms": 8e5}],
                "backend_policy": {"discretization_hints": {"fdm": {"cell": [3e-9, 3e-9, 2e-9]}}},
                "energy_terms": energy_terms,
                "study": {"kind": "time_evolution", "dynamics": {"integrator": "rk45"}}
            },
            "default_until_seconds": default_until,
            "stages": stages
        })
    }

    fn explicit_stage(kind: &str, until: Value, energy_terms: Value) -> Value {
        json!({
            "default_until_seconds": until,
            "action": null,
            "ir": {"energy_terms": energy_terms,
                   "study": {"kind": kind, "dynamics": {"integrator": "rk45"}}}
        })
    }

    #[test]
    fn comparison_treats_a_zero_translate_wrapper_as_the_base_geometry() {
        let base = json!({"name": "a", "kind": "cylinder", "radius": 5e-8, "height": 1e-8});
        let wrapped = json!({"name": "a", "kind": "translate", "base": base, "by": [0.0, 0.0, 0.0]});
        let moved = json!({"name": "a", "kind": "translate", "base": base, "by": [0.0, 1e-9, 0.0]});
        let terms = json!([{"kind": "exchange"}]);
        let plain = lowered_document(base.clone(), terms.clone(), json!([]), Value::Null);
        let with_zero = lowered_document(wrapped, terms.clone(), json!([]), Value::Null);
        let with_shift = lowered_document(moved, terms, json!([]), Value::Null);
        assert!(compare_lowered(&with_zero, &plain).is_empty());
        let notes = compare_lowered(&with_shift, &plain);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].starts_with("geometry differs"));
    }

    #[test]
    fn comparison_treats_a_zero_zeeman_term_as_absent_but_not_a_real_field() {
        let geometry = json!({"name": "a", "kind": "box"});
        let none = json!([{"kind": "exchange"}]);
        let zero = json!([{"kind": "exchange"}, {"kind": "zeeman", "B": [0.0, 0.0, 0.0]}]);
        let real = json!([{"kind": "exchange"}, {"kind": "zeeman", "B": [2e-3, 0.0, 0.0]}]);
        let stage = |terms: &Value| {
            lowered_document(
                geometry.clone(),
                terms.clone(),
                json!([explicit_stage("time_evolution", json!(1e-9), terms.clone())]),
                Value::Null,
            )
        };
        assert!(compare_lowered(&stage(&none), &stage(&zero)).is_empty());
        let notes = compare_lowered(&stage(&real), &stage(&zero));
        assert!(notes.iter().any(|note| note.starts_with("energy terms differ")), "{notes:?}");
        assert!(notes.iter().any(|note| note.starts_with("study stages differ")), "{notes:?}");
    }

    #[test]
    fn comparison_maps_a_legacy_single_study_script_onto_one_explicit_stage() {
        let geometry = json!({"name": "a", "kind": "box"});
        let terms = json!([{"kind": "exchange"}]);
        let legacy = lowered_document(geometry.clone(), terms.clone(), json!([]), json!(5e-12));
        let scene = lowered_document(
            geometry.clone(),
            terms.clone(),
            json!([explicit_stage("time_evolution", json!(5e-12), terms.clone())]),
            Value::Null,
        );
        assert!(compare_lowered(&legacy, &scene).is_empty());
        // A different end time, study kind, or a second stage is still a difference.
        let later = lowered_document(
            geometry.clone(),
            terms.clone(),
            json!([explicit_stage("time_evolution", json!(9e-12), terms.clone())]),
            Value::Null,
        );
        assert_eq!(compare_lowered(&legacy, &later).len(), 1);
        let relax = lowered_document(
            geometry.clone(),
            terms.clone(),
            json!([explicit_stage("relaxation", json!(5e-12), terms.clone())]),
            Value::Null,
        );
        assert_eq!(compare_lowered(&legacy, &relax).len(), 1);
        let two = lowered_document(
            geometry,
            terms.clone(),
            json!([
                explicit_stage("time_evolution", json!(5e-12), terms.clone()),
                explicit_stage("time_evolution", json!(5e-12), terms)
            ]),
            Value::Null,
        );
        assert!(!compare_lowered(&legacy, &two).is_empty());
    }
}
