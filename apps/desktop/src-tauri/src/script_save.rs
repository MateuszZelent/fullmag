//! "Create script from template" and "Save translated script" (docs/design/
//! start-screen/docs/08-script-open.md, template and .mx3 flows).
//!
//! The renderer supplies the script text and where it came from; the host owns
//! the path. The native Save dialog is the only source of the target, the file
//! is never replaced unless that dialog was the one that confirmed the
//! replacement, and creating a file never executes it: running stays behind the
//! separate native consent of `script_run`. All behaviour lives in plain
//! functions so it is testable without an `AppHandle`.

use crate::commands::{AppConfigState, LocalComputeOperatorCapability, LocalWindowBridgeRegistry};
use crate::workspace_commands::{self, WorkspaceHost, WorkspaceItem};
use fullmag_workspace::{
    now_rfc3339, Actor, EventKind, ItemKind, RecordEvent, Workspace, MAX_SCRIPT_BYTES,
};
use serde::Deserialize;
use serde_json::json;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const MAX_NAME_CHARS: usize = 96;
const MAX_ORIGIN_ID_CHARS: usize = 160;
/// Canonical `x-fullmag-session-scope` header values (`session=...&epoch=...:tombstone:...&request_scope_epoch=instance:...`)
/// routinely exceed 160 characters; bound them generously without relying on `MAX_ORIGIN_ID_CHARS`.
const MAX_SESSION_SCOPE_KEY_CHARS: usize = 1024;
const DEFAULT_FILE_NAME: &str = "script.py";

#[derive(Debug, Clone, Deserialize)]
pub struct ScriptSaveRequest {
    /// File name proposed in the dialog; reduced to a safe leaf name here.
    pub suggested_name: String,
    pub text: String,
    /// `template` or `mx3`.
    pub origin: String,
    /// The template id, or the name of the translated `.mx3` file.
    pub origin_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptOrigin {
    Template,
    Mx3,
}

impl ScriptOrigin {
    fn parse(text: &str) -> Result<Self, String> {
        match text {
            "template" => Ok(Self::Template),
            "mx3" => Ok(Self::Mx3),
            other => Err(format!("unknown script origin: {other:?}")),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Template => "template",
            Self::Mx3 => "mx3",
        }
    }

    fn event(self) -> EventKind {
        match self {
            Self::Template => EventKind::Create,
            Self::Mx3 => EventKind::Import,
        }
    }
}

/// A request that passed validation: the dialog may now be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedSave {
    pub origin: ScriptOrigin,
    pub origin_id: String,
    pub file_name: String,
    pub text: String,
}

fn is_reserved_windows_stem(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && upper.as_bytes()[3].is_ascii_digit()
            && upper.as_bytes()[3] != b'0')
}

/// A leaf file name ending in `.py`: no directories, no characters Windows or
/// POSIX reject, no reserved device names, bounded length.
pub fn sanitize_file_name(suggested: &str) -> String {
    let leaf = suggested.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = leaf
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    let stem = match cleaned.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("py") => stem,
        _ => cleaned,
    };
    let stem: String = stem.trim().trim_end_matches('.').chars().take(MAX_NAME_CHARS).collect();
    if stem.is_empty() {
        return DEFAULT_FILE_NAME.to_string();
    }
    let stem = if is_reserved_windows_stem(&stem) {
        format!("_{stem}")
    } else {
        stem
    };
    format!("{stem}.py")
}

/// The first line the host writes, so a script says where it came from. The id
/// is reduced to one printable line first: it must never end the comment.
pub fn provenance_line(origin: ScriptOrigin, origin_id: &str, created: &str) -> String {
    let id: String = origin_id
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    match origin {
        ScriptOrigin::Template => format!(
            "# Created by Fullmag from the template \"{id}\" on {created}. Edit it freely; nothing runs until you run it."
        ),
        ScriptOrigin::Mx3 => format!(
            "# Created by Fullmag as a translation of the mumax3 file \"{id}\" on {created}. Statements that could not be translated are listed in the header below."
        ),
    }
}

/// `provenance line + text`, as UTF-8 text without a byte order mark.
pub fn compose_script(origin: ScriptOrigin, origin_id: &str, created: &str, text: &str) -> String {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    format!("{}\n{body}", provenance_line(origin, origin_id, created))
}

/// Checks everything the host can check before the dialog is shown.
pub fn prepare_save(request: &ScriptSaveRequest, created: &str) -> Result<PreparedSave, String> {
    let origin = ScriptOrigin::parse(request.origin.trim())?;
    let origin_id = request.origin_id.trim();
    if origin_id.is_empty() {
        return Err("the script origin id is empty".to_string());
    }
    if origin_id.chars().count() > MAX_ORIGIN_ID_CHARS {
        return Err("the script origin id is too long".to_string());
    }
    if request.text.trim().is_empty() {
        return Err("the script is empty".to_string());
    }
    if request.text.contains('\0') {
        return Err("the script contains a NUL character".to_string());
    }
    let text = compose_script(origin, origin_id, created, &request.text);
    if text.len() as u64 > MAX_SCRIPT_BYTES {
        return Err("the script is larger than 1 MiB".to_string());
    }
    Ok(PreparedSave {
        origin,
        origin_id: origin_id.to_string(),
        file_name: sanitize_file_name(&request.suggested_name),
        text,
    })
}

/// The path to write for the one the dialog returned, and whether the dialog
/// itself confirmed replacing it. A file name without the `.py` extension gets
/// it appended; that path was never shown to the person, so an existing file
/// there is not covered by the dialog's replacement prompt.
pub fn resolve_target(chosen: &Path) -> Result<(PathBuf, bool), String> {
    let name = chosen
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "the chosen path has no file name".to_string())?;
    let has_py = chosen
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("py"));
    if has_py {
        return Ok((chosen.to_path_buf(), true));
    }
    Ok((chosen.with_file_name(format!("{name}.py")), false))
}

fn temp_path_for(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("script");
    target.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()))
}

/// Writes `text` next to `target` and moves it into place, so a reader never
/// sees half a script. An existing file is replaced only with
/// `replace_confirmed`; without it the move fails when the name is taken.
pub fn write_script_atomic(
    target: &Path,
    text: &str,
    replace_confirmed: bool,
) -> Result<(), String> {
    let shown = workspace_commands::display_path(&target.display().to_string());
    match std::fs::symlink_metadata(target) {
        Ok(meta) if !meta.is_file() => {
            return Err(format!("{shown} exists and is not a regular file"));
        }
        Ok(_) if !replace_confirmed => {
            return Err(format!(
                "{shown} already exists and the Save dialog did not confirm replacing it; nothing was written"
            ));
        }
        _ => {}
    }
    let parent_ok = target
        .parent()
        .is_some_and(|parent| parent.as_os_str().is_empty() || parent.is_dir());
    if !parent_ok {
        return Err(format!("the folder of {shown} does not exist"));
    }
    let temp = temp_path_for(target);
    let written = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("cannot write {shown}: {error}"));
    }
    let moved = if replace_confirmed {
        std::fs::rename(&temp, target)
    } else {
        // A hard link fails when the name exists, which makes the check atomic.
        match std::fs::hard_link(&temp, target) {
            Ok(()) => std::fs::remove_file(&temp),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(error),
            // No hard links on this file system: fall back to the checked rename.
            Err(_) if !target.exists() => std::fs::rename(&temp, target),
            Err(error) => Err(error),
        }
    };
    if let Err(error) = moved {
        let _ = std::fs::remove_file(&temp);
        return Err(if error.kind() == std::io::ErrorKind::AlreadyExists {
            format!("{shown} already exists; nothing was written")
        } else {
            format!("cannot write {shown}: {error}")
        });
    }
    Ok(())
}

/// Records `create` (template) or `import` (.mx3) and then `open` for the new
/// file, and returns the item as the list shows it.
pub fn record_created_script(
    workspace: &Workspace,
    path: &Path,
    origin: ScriptOrigin,
    origin_id: &str,
) -> Result<WorkspaceItem, String> {
    let meta = json!({ "origin": origin.as_str(), "origin_id": origin_id });
    workspace
        .record(
            &RecordEvent::new(ItemKind::Script, path, origin.event(), Actor::Desktop)
                .with_detail(meta.clone())
                .with_meta_patch(meta),
        )
        .map_err(|error| format!("the workspace database refused the new script: {error}"))?;
    workspace_commands::record_script_open(workspace, path)
}

/// Writes the prepared script to the dialog's choice and records it. A script
/// that was written but could not be recorded is reported as such: the file is
/// there, the list is not.
pub fn save_and_record(
    workspace: &Workspace,
    chosen: &Path,
    prepared: &PreparedSave,
) -> Result<WorkspaceItem, String> {
    let (target, replace_confirmed) = resolve_target(chosen)?;
    write_script_atomic(&target, &prepared.text, replace_confirmed)?;
    record_created_script(workspace, &target, prepared.origin, &prepared.origin_id).map_err(
        |error| {
            format!(
                "the script was saved to {} but is not in the recent list: {error}",
                workspace_commands::display_path(&target.display().to_string())
            )
        },
    )
}

/// The folder the Save dialog opens in: the user's documents, else home.
fn default_folder(app: &AppHandle) -> Option<PathBuf> {
    let resolver = app.path();
    resolver
        .document_dir()
        .ok()
        .filter(|dir| dir.is_dir())
        .or_else(|| resolver.home_dir().ok().filter(|dir| dir.is_dir()))
}

/// Shows the native Save dialog and writes the script the person names.
/// Resolves to `None` when the dialog is cancelled. The renderer never names
/// a path, and the script is not executed.
#[tauri::command]
pub async fn script_save_new(
    app: AppHandle,
    workspace: State<'_, WorkspaceHost>,
    request: ScriptSaveRequest,
) -> Result<Option<WorkspaceItem>, String> {
    let prepared = prepare_save(&request, &now_rfc3339()[..10])?;
    let mut dialog = app
        .dialog()
        .file()
        .set_title("Save Fullmag script")
        .add_filter("Python script", &["py"])
        .set_file_name(prepared.file_name.clone());
    if let Some(folder) = default_folder(&app) {
        dialog = dialog.set_directory(folder);
    }
    let Some(picked) = dialog.blocking_save_file() else {
        return Ok(None);
    };
    let chosen = picked
        .into_path()
        .map_err(|_| "the chosen path is not available on this platform".to_string())?;
    workspace_commands::run(
        workspace.inner().clone(),
        workspace_commands::legacy_index_path(&app),
        move |ws, _| save_and_record(ws, &chosen, &prepared).map(|item| Some(item)),
    )
    .await
}

/// Request for R2-compliant `script_save_and_bind`: the renderer proposes at most
/// a safe leaf filename and the UTF-8 script text. Any unknown field (such as a
/// renderer-supplied filesystem `path` or `target_path`) is rejected at deserialization.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptSaveAndBindRequest {
    /// Leaf file name proposed in the native Save dialog; path separators and `..`
    /// traversal are rejected strictly before any dialog is shown.
    pub suggested_name: String,
    /// Full UTF-8 script source text. Leading UTF-8 BOM is stripped; CRLF/LF line
    /// endings are preserved verbatim without injecting extra lines.
    pub text: String,
    /// Optional opaque session scope metadata recorded in workspace provenance
    /// (never interpreted as a filesystem path).
    #[serde(default)]
    pub session_scope_key: Option<String>,
}

/// Validated `script_save_and_bind` payload ready for the native OS Save dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedSaveAndBind {
    pub file_name: String,
    pub text: String,
    pub session_scope_key: Option<String>,
}

/// Strictly validates a renderer-suggested leaf file name for `script_save_and_bind`.
/// Rejects path separators, parent traversal (`..`), drive/ADS colons, NUL bytes,
/// and control characters before normalizing to a safe `.py` leaf name.
pub fn validate_suggested_leaf_name(suggested: &str) -> Result<String, String> {
    if suggested.contains('\0') {
        return Err("the suggested file name contains a NUL character".to_string());
    }
    if suggested.chars().any(char::is_control) {
        return Err("the suggested file name contains control characters".to_string());
    }
    if suggested.contains('/') || suggested.contains('\\') {
        return Err(
            "the suggested file name must be a plain leaf name without path separators".to_string(),
        );
    }
    if suggested.contains(':') {
        return Err(
            "the suggested file name must not contain a drive or stream separator (':')"
                .to_string(),
        );
    }
    if suggested.contains("..") {
        return Err(
            "the suggested file name must not contain parent directory traversal ('..')".to_string(),
        );
    }
    let trimmed = suggested.trim();
    if trimmed.is_empty() {
        return Ok(DEFAULT_FILE_NAME.to_string());
    }
    if trimmed == "." {
        return Err("the suggested file name must be a valid leaf file name".to_string());
    }
    Ok(sanitize_file_name(trimmed))
}

/// Validates a `script_save_and_bind` request before any Save dialog is shown.
/// Strips a leading UTF-8 BOM while preserving exact CRLF (`\r\n`) or LF (`\n`) bytes.
pub fn prepare_save_and_bind(
    request: &ScriptSaveAndBindRequest,
) -> Result<PreparedSaveAndBind, String> {
    let file_name = validate_suggested_leaf_name(&request.suggested_name)?;
    if request.text.contains('\0') {
        return Err("the script contains a NUL character".to_string());
    }
    let text = request
        .text
        .strip_prefix('\u{feff}')
        .unwrap_or(&request.text)
        .to_string();
    if text.trim().is_empty() {
        return Err("the script is empty".to_string());
    }
    if text.len() as u64 > MAX_SCRIPT_BYTES {
        return Err("the script is larger than 1 MiB".to_string());
    }
    let session_scope_key = match request.session_scope_key.as_deref() {
        None => None,
        Some(raw) => {
            if raw.contains('\0') || raw.chars().any(char::is_control) {
                return Err("the session scope key contains control characters".to_string());
            }
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.chars().count() > MAX_SESSION_SCOPE_KEY_CHARS {
                return Err("the session scope key is too long".to_string());
            } else {
                Some(trimmed.to_string())
            }
        }
    };
    Ok(PreparedSaveAndBind {
        file_name,
        text,
        session_scope_key,
    })
}

/// Records `save` and `open` for a script saved via `script_save_and_bind` and
/// returns the registered opaque `WorkspaceItem`.
pub fn record_saved_and_bound_script(
    workspace: &Workspace,
    path: &Path,
    session_scope_key: Option<&str>,
) -> Result<WorkspaceItem, String> {
    let mut detail = serde_json::Map::new();
    detail.insert("origin".to_string(), json!("script_editor"));
    detail.insert("bound_via_save_dialog".to_string(), json!(true));
    if let Some(scope_key) = session_scope_key {
        detail.insert("session_scope_key".to_string(), json!(scope_key));
    }
    let detail_val = serde_json::Value::Object(detail);
    let meta_patch = json!({
        "origin": "script_editor",
        "bound_via_save_dialog": true,
    });
    workspace
        .record(
            &RecordEvent::new(ItemKind::Script, path, EventKind::Save, Actor::Desktop)
                .with_detail(detail_val)
                .with_meta_patch(meta_patch),
        )
        .map_err(|error| format!("the workspace database refused the saved script: {error}"))?;
    workspace_commands::record_script_open(workspace, path)
}

const ACTIVE_SESSION_BIND_TIMEOUT: Duration = Duration::from_secs(5);
const ACTIVE_SESSION_BIND_PATH: &str = "/v2/sessions/current/model/script/bind";
const AUTHORING_PIN_HEADER: &str = "X-Fullmag-Authoring-Pin";
const SESSION_SCOPE_HEADER: &str = "x-fullmag-session-scope";

fn parse_loopback_bind_endpoint(api_base: &str) -> Result<(SocketAddr, String, String), String> {
    let parsed = url::Url::parse(api_base)
        .map_err(|error| format!("invalid API base URL `{api_base}`: {error}"))?;
    if parsed.scheme() != "http" {
        return Err(format!(
            "refusing active-session bind to non-http API base `{api_base}`"
        ));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| format!("API base URL `{api_base}` has no host"))?;
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| format!("API base URL `{api_base}` has no port"))?;
    let (ip, host_header) = match host {
        "127.0.0.1" | "localhost" => (
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            format!("{host}:{port}"),
        ),
        "::1" | "[::1]" => (
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            format!("[::1]:{port}"),
        ),
        other => {
            return Err(format!(
                "refusing active-session bind to non-loopback host `{other}`"
            ));
        }
    };
    let prefix = parsed.path().trim_end_matches('/');
    let path = format!("{prefix}{ACTIVE_SESSION_BIND_PATH}");
    Ok((SocketAddr::new(ip, port), host_header, path))
}

fn bridge_bearer_header_for_api_base(
    bootstrap: Option<&fullmag_runtime_control::window_bridge::WindowBridgeSessionBootstrap>,
    api_base: &str,
) -> Option<String> {
    let bootstrap = bootstrap?;
    bootstrap
        .validate_for_url(api_base)
        .ok()
        .map(|()| bootstrap.to_bearer_header_value())
}

/// Calls the loopback `fullmag-api` R2 bind endpoint (`POST /v2/sessions/current/model/script/bind`)
/// with the opaque `workspace_item_id`, active `x-fullmag-session-scope`, and desktop
/// authoring pin (`X-Fullmag-Authoring-Pin`). Never sends a filesystem path and never
/// executes Python.
pub fn confirm_active_session_script_bind(
    api_base: &str,
    operator_pin: Option<&str>,
    session_scope_key: &str,
    workspace_item_id: i64,
) -> Result<(), String> {
    confirm_active_session_script_bind_with_bearer(
        api_base,
        operator_pin,
        None,
        session_scope_key,
        workspace_item_id,
    )
}

/// Same as `confirm_active_session_script_bind`, attaching a Rust-owned local
/// window-bridge `Authorization: Bearer <api_capability_token>` header when
/// `api_base` targets the calling window's `LocalAuthorizedWindowBridge`.
pub fn confirm_active_session_script_bind_with_bearer(
    api_base: &str,
    operator_pin: Option<&str>,
    bridge_bearer_header: Option<&str>,
    session_scope_key: &str,
    workspace_item_id: i64,
) -> Result<(), String> {
    let trimmed_scope = session_scope_key.trim();
    if trimmed_scope.is_empty()
        || trimmed_scope.contains('\r')
        || trimmed_scope.contains('\n')
    {
        return Err("invalid session_scope_key for active-session script bind".to_string());
    }
    if let Some(pin) = operator_pin {
        if pin.contains('\r') || pin.contains('\n') {
            return Err("invalid desktop authoring pin header value".to_string());
        }
    }
    if let Some(bearer) = bridge_bearer_header {
        if bearer.contains('\r') || bearer.contains('\n') {
            return Err("invalid window bridge capability authorization header value".to_string());
        }
    }
    let (addr, host_header, path) = parse_loopback_bind_endpoint(api_base)?;
    let body = serde_json::to_string(&json!({
        "workspace_item_id": workspace_item_id.to_string(),
    }))
    .map_err(|error| format!("failed to serialize script bind payload: {error}"))?;

    let mut stream = TcpStream::connect_timeout(&addr, ACTIVE_SESSION_BIND_TIMEOUT)
        .map_err(|error| format!("failed to connect to Fullmag API at {addr}: {error}"))?;
    let _ = stream.set_read_timeout(Some(ACTIVE_SESSION_BIND_TIMEOUT));
    let _ = stream.set_write_timeout(Some(ACTIVE_SESSION_BIND_TIMEOUT));

    let mut request = format!(
        "POST {path} HTTP/1.1\r\n\
         Host: {host_header}\r\n\
         Content-Type: application/json\r\n\
         {SESSION_SCOPE_HEADER}: {trimmed_scope}\r\n"
    );
    if let Some(pin) = operator_pin.filter(|value| !value.is_empty()) {
        request.push_str(&format!("{AUTHORING_PIN_HEADER}: {pin}\r\n"));
    }
    if let Some(bearer) = bridge_bearer_header.filter(|value| !value.is_empty()) {
        request.push_str(&format!("Authorization: {bearer}\r\n"));
    }
    request.push_str(&format!(
        "Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {body}",
        body.len()
    ));

    stream
        .write_all(request.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|error| format!("failed to send active-session script bind request: {error}"))?;

    let mut response = Vec::new();
    stream
        .take(64 * 1024)
        .read_to_end(&mut response)
        .map_err(|error| format!("failed to read active-session script bind response: {error}"))?;
    let text = String::from_utf8_lossy(&response);
    let status_line = text
        .lines()
        .next()
        .ok_or_else(|| "empty HTTP response from active-session script bind".to_string())?;
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("malformed HTTP response status line: {status_line}"))?;
    if !(200..=299).contains(&status_code) {
        let body_snippet = text
            .split_once("\r\n\r\n")
            .map(|(_, b)| b.trim())
            .unwrap_or("");
        return Err(format!(
            "active-session script bind rejected with HTTP {status_code}: {body_snippet}"
        ));
    }
    Ok(())
}

/// Executes the host side of `script_save_and_bind` given the native dialog's result
/// and an active-session bind confirmation callback.
/// Returns `Ok(None)` when the dialog was cancelled (`chosen == None`), writing nothing,
/// leaving the workspace untouched, and skipping the active-session binder so any
/// previous binding stays intact.
pub fn save_and_bind_choice_with_session_binder<F>(
    workspace: &Workspace,
    chosen: Option<&Path>,
    prepared: &PreparedSaveAndBind,
    bind_active_session: F,
) -> Result<Option<WorkspaceItem>, String>
where
    F: FnOnce(&WorkspaceItem, &str) -> Result<(), String>,
{
    let Some(chosen) = chosen else {
        return Ok(None);
    };
    let (target, replace_confirmed) = resolve_target(chosen)?;
    write_script_atomic(&target, &prepared.text, replace_confirmed)?;
    let item = record_saved_and_bound_script(
        workspace,
        &target,
        prepared.session_scope_key.as_deref(),
    )
    .map_err(|error| {
        format!(
            "the script was saved to {} but could not be registered in the workspace: {error}",
            workspace_commands::display_path(&target.display().to_string())
        )
    })?;
    if let Some(scope_key) = prepared.session_scope_key.as_deref() {
        bind_active_session(&item, scope_key).map_err(|error| {
            format!(
                "the script was saved to {} and registered as workspace item {}, but binding the active session failed: {error}",
                workspace_commands::display_path(&target.display().to_string()),
                item.id
            )
        })?;
    }
    Ok(Some(item))
}

/// Executes the host side of `script_save_and_bind` given the native dialog's result.
/// Returns `Ok(None)` when the dialog was cancelled (`chosen == None`), writing nothing
/// and leaving the workspace untouched.
pub fn save_and_bind_choice(
    workspace: &Workspace,
    chosen: Option<&Path>,
    prepared: &PreparedSaveAndBind,
) -> Result<Option<WorkspaceItem>, String> {
    save_and_bind_choice_with_session_binder(workspace, chosen, prepared, |_, _| Ok(()))
}

/// Shows the native Save dialog, atomically writes the active script text as
/// UTF-8 without BOM (preserving CRLF/LF), registers the chosen path in the
/// desktop workspace database, confirms the active-session bind over loopback
/// (`POST /v2/sessions/current/model/script/bind` with opaque `workspace_item_id`),
/// and returns the resulting `WorkspaceItem`.
/// Resolves to `None` when the person cancels the dialog (preserving any prior
/// active session binding). The renderer never supplies a destination filesystem
/// path, and the script is never executed.
#[tauri::command]
pub async fn script_save_and_bind(
    app: AppHandle,
    window: WebviewWindow,
    workspace: State<'_, WorkspaceHost>,
    config: State<'_, AppConfigState>,
    operator_cap: State<'_, LocalComputeOperatorCapability>,
    bridge_registry: State<'_, LocalWindowBridgeRegistry>,
    request: ScriptSaveAndBindRequest,
) -> Result<Option<WorkspaceItem>, String> {
    let prepared = prepare_save_and_bind(&request)?;
    let mut dialog = app
        .dialog()
        .file()
        .set_title("Save and bind Fullmag script")
        .add_filter("Python script", &["py"])
        .set_file_name(prepared.file_name.clone());
    if let Some(folder) = default_folder(&app) {
        dialog = dialog.set_directory(folder);
    }
    let Some(picked) = dialog.blocking_save_file() else {
        return Ok(None);
    };
    let chosen = picked
        .into_path()
        .map_err(|_| "the chosen path is not available on this platform".to_string())?;
    let api_base = config
        .get()
        .ok_or_else(|| "Application configuration is not ready yet".to_string())?
        .api_base;
    let operator_pin = operator_cap.get();
    let window_bootstrap = bridge_registry.get(window.label());
    let bridge_bearer = bridge_bearer_header_for_api_base(window_bootstrap.as_ref(), &api_base);
    let session_scope_key = prepared.session_scope_key.clone();
    let Some(item) = workspace_commands::run(
        workspace.inner().clone(),
        workspace_commands::legacy_index_path(&app),
        move |ws, _| save_and_bind_choice(ws, Some(&chosen), &prepared),
    )
    .await?
    else {
        return Ok(None);
    };
    // Release the WorkspaceHost lock completely before calling loopback `fullmag-api`,
    // which opens `workspace.db` to resolve the opaque `workspace_item_id` (R2).
    if let Some(scope_key) = session_scope_key {
        let item_id = item.id;
        tauri::async_runtime::spawn_blocking(move || {
            confirm_active_session_script_bind_with_bearer(
                &api_base,
                operator_pin.as_deref(),
                bridge_bearer.as_deref(),
                &scope_key,
                item_id,
            )
        })
        .await
        .map_err(|error| format!("active-session script bind task failed: {error}"))?
        .map_err(|error| {
            format!(
                "the script was saved and registered as workspace item {item_id}, but binding the active session failed: {error}"
            )
        })?;
    }
    Ok(Some(item))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const DAY: &str = "2026-10-05";

    fn request(origin: &str, id: &str, text: &str) -> ScriptSaveRequest {
        ScriptSaveRequest {
            suggested_name: "umag-sp4.py".into(),
            text: text.into(),
            origin: origin.into(),
            origin_id: id.into(),
        }
    }

    fn workspace(dir: &Path) -> Workspace {
        Workspace::open(dir.join("workspace.db")).unwrap().0
    }

    #[test]
    fn file_names_are_reduced_to_a_safe_python_leaf() {
        assert_eq!(sanitize_file_name("umag-sp4.py"), "umag-sp4.py");
        assert_eq!(sanitize_file_name("umag-sp4"), "umag-sp4.py");
        assert_eq!(sanitize_file_name("..\\..\\evil/Edge.v2.PY"), "Edge.v2.py");
        assert_eq!(sanitize_file_name("a:b*c?.py"), "a_b_c_.py");
        assert_eq!(sanitize_file_name("   "), "script.py");
        assert_eq!(sanitize_file_name("..."), "script.py");
        assert_eq!(sanitize_file_name("CON.py"), "_CON.py");
        assert_eq!(sanitize_file_name("com1"), "_com1.py");
        assert_eq!(sanitize_file_name("com0"), "com0.py");
        assert!(sanitize_file_name(&"x".repeat(500)).chars().count() <= MAX_NAME_CHARS + 3);
    }

    #[test]
    fn the_first_line_names_the_origin_and_cannot_be_broken_by_the_id() {
        let line = provenance_line(ScriptOrigin::Template, "umag-sp4", DAY);
        assert!(line.starts_with("# Created by Fullmag from the template \"umag-sp4\" on 2026-10-05."));
        let hostile = provenance_line(ScriptOrigin::Mx3, "a.mx3\nimport os\r\nos.system('x')", DAY);
        assert_eq!(hostile.lines().count(), 1);
        assert!(hostile.contains("mumax3 file"));
        let text = compose_script(ScriptOrigin::Template, "t", DAY, "\u{feff}\"\"\"Doc.\"\"\"\nx = 1\n");
        assert!(text.starts_with("# Created by Fullmag"));
        assert!(!text.contains('\u{feff}'));
        assert!(text.ends_with("\"\"\"Doc.\"\"\"\nx = 1\n"));
    }

    #[test]
    fn requests_are_validated_before_any_dialog() {
        let ok = prepare_save(&request("template", "umag-sp4", "x = 1\n"), DAY).unwrap();
        assert_eq!(ok.origin, ScriptOrigin::Template);
        assert_eq!(ok.file_name, "umag-sp4.py");
        assert!(ok.text.ends_with("x = 1\n"));
        assert!(prepare_save(&request("mx3", "a.mx3", "x = 1\n"), DAY).is_ok());
        for (origin, id, text, needle) in [
            ("fms", "a", "x\n", "unknown script origin"),
            ("template", "  ", "x\n", "origin id is empty"),
            ("template", "a", "  \n", "empty"),
            ("template", "a", "x\0", "NUL"),
        ] {
            let error = prepare_save(&request(origin, id, text), DAY).unwrap_err();
            assert!(error.contains(needle), "{error}");
        }
        let long_id = "i".repeat(MAX_ORIGIN_ID_CHARS + 1);
        assert!(prepare_save(&request("template", &long_id, "x\n"), DAY).is_err());
        let huge = "x".repeat(MAX_SCRIPT_BYTES as usize + 1);
        assert!(prepare_save(&request("template", "a", &huge), DAY)
            .unwrap_err()
            .contains("1 MiB"));
    }

    #[test]
    fn the_target_keeps_a_py_choice_and_appends_the_extension_otherwise() {
        let (path, confirmed) = resolve_target(Path::new("C:/docs/a.py")).unwrap();
        assert_eq!(path, PathBuf::from("C:/docs/a.py"));
        assert!(confirmed);
        let (path, confirmed) = resolve_target(Path::new("C:/docs/a.v2")).unwrap();
        assert_eq!(path, PathBuf::from("C:/docs/a.v2.py"));
        assert!(!confirmed, "the appended name was never shown to the person");
        assert!(resolve_target(Path::new("")).is_err());
    }

    #[test]
    fn a_new_file_is_written_as_utf8_without_bom_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("sp4.py");
        write_script_atomic(&target, "# \u{b5}MAG \u{3b1}\nx = 1\n", false).unwrap();
        let bytes = fs::read(&target).unwrap();
        assert_ne!(&bytes[..3.min(bytes.len())], &[0xEF, 0xBB, 0xBF]);
        assert_eq!(String::from_utf8(bytes).unwrap(), "# \u{b5}MAG \u{3b1}\nx = 1\n");
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(leftovers, vec!["sp4.py".to_string()]);
    }

    #[test]
    fn an_existing_file_is_never_replaced_without_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("mine.py");
        fs::write(&target, "precious\n").unwrap();
        let error = write_script_atomic(&target, "new\n", false).unwrap_err();
        assert!(error.contains("already exists"), "{error}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "precious\n");
        // A confirmed replacement does replace, and still leaves nothing behind.
        write_script_atomic(&target, "new\n", true).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "new\n");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_folder_or_missing_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("sub.py");
        fs::create_dir(&folder).unwrap();
        assert!(write_script_atomic(&folder, "x\n", true)
            .unwrap_err()
            .contains("not a regular file"));
        let missing = dir.path().join("nope").join("a.py");
        assert!(write_script_atomic(&missing, "x\n", false)
            .unwrap_err()
            .contains("does not exist"));
    }

    #[test]
    fn saving_records_create_then_open_and_returns_the_list_item() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let prepared = prepare_save(
            &request("template", "umag-sp4", "\"\"\"SP4.\"\"\"\nimport fullmag as fm\n"),
            DAY,
        )
        .unwrap();
        let chosen = dir.path().join("umag-sp4.py");
        let item = save_and_record(&ws, &chosen, &prepared).unwrap();
        assert_eq!(item.kind, "script");
        assert_eq!(item.name, "umag-sp4");
        assert_eq!(item.meta["origin"], "template");
        assert_eq!(item.meta["origin_id"], "umag-sp4");
        assert_eq!(item.meta["uses_fullmag"], true);
        let history = workspace_commands::item_history(&ws, item.id, None).unwrap();
        let kinds: Vec<_> = history.events.iter().map(|event| (event.kind, event.actor)).collect();
        assert!(kinds.contains(&("create", "desktop")), "{kinds:?}");
        assert!(kinds.contains(&("open", "desktop")), "{kinds:?}");
        assert!(fs::read_to_string(&chosen).unwrap().starts_with("# Created by Fullmag"));
    }

    #[test]
    fn a_translated_mx3_is_recorded_as_an_import() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let prepared = prepare_save(&request("mx3", "Edge.mx3", "import fullmag as fm\n"), DAY).unwrap();
        let item = save_and_record(&ws, &dir.path().join("Edge.py"), &prepared).unwrap();
        assert_eq!(item.meta["origin"], "mx3");
        let history = workspace_commands::item_history(&ws, item.id, None).unwrap();
        assert!(history.events.iter().any(|event| event.kind == "import"));
        assert!(!history.events.iter().any(|event| event.kind == "create"));
    }

    #[test]
    fn a_name_that_exists_after_appending_py_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        fs::write(dir.path().join("note.py"), "mine\n").unwrap();
        let prepared = prepare_save(&request("template", "t", "x = 1\n"), DAY).unwrap();
        let error = save_and_record(&ws, &dir.path().join("note"), &prepared).unwrap_err();
        assert!(error.contains("already exists"), "{error}");
        assert_eq!(fs::read_to_string(dir.path().join("note.py")).unwrap(), "mine\n");
    }

    #[test]
    fn save_and_bind_rejects_unknown_path_fields_and_traversal_suggested_names() {
        // R2: renderer must never supply a destination filesystem path field.
        let path_injection = serde_json::from_value::<ScriptSaveAndBindRequest>(json!({
            "suggested_name": "study.py",
            "text": "import fullmag as fm\n",
            "path": "/tmp/attacker.py"
        }));
        assert!(
            path_injection.is_err(),
            "unknown path field must be rejected by deny_unknown_fields"
        );

        for bad_name in [
            "../escape.py",
            "..\\escape.py",
            "sub/dir/study.py",
            "sub\\study.py",
            "C:study.py",
            "study.py:stream",
            "bad\0name.py",
            "bad\nname.py",
            ".",
            "..",
        ] {
            let req = ScriptSaveAndBindRequest {
                suggested_name: bad_name.to_string(),
                text: "import fullmag as fm\n".to_string(),
                session_scope_key: None,
            };
            assert!(
                prepare_save_and_bind(&req).is_err(),
                "invalid suggested_name `{bad_name:?}` must be rejected"
            );
        }

        // Empty / BOM-only / NUL / oversized text and control-char scope keys are rejected.
        for bad_text in ["", "   \n", "\u{feff}  \r\n", "x = 1\0"] {
            assert!(
                prepare_save_and_bind(&ScriptSaveAndBindRequest {
                    suggested_name: "ok.py".to_string(),
                    text: bad_text.to_string(),
                    session_scope_key: None,
                })
                .is_err(),
                "invalid script text `{bad_text:?}` must be rejected"
            );
        }
        let oversized = "x".repeat(MAX_SCRIPT_BYTES as usize + 1);
        assert!(prepare_save_and_bind(&ScriptSaveAndBindRequest {
            suggested_name: "ok.py".to_string(),
            text: oversized,
            session_scope_key: None,
        })
        .unwrap_err()
        .contains("1 MiB"));
        assert!(prepare_save_and_bind(&ScriptSaveAndBindRequest {
            suggested_name: "ok.py".to_string(),
            text: "x = 1\n".to_string(),
            session_scope_key: Some("bad\nscope".to_string()),
        })
        .is_err());

        // Valid leaf names and empty fallback normalize safely.
        let empty = prepare_save_and_bind(&ScriptSaveAndBindRequest {
            suggested_name: "   ".to_string(),
            text: "x = 1\n".to_string(),
            session_scope_key: Some("sess-1:epoch-2:rev-3".to_string()),
        })
        .unwrap();
        assert_eq!(empty.file_name, "script.py");
        assert_eq!(
            empty.session_scope_key.as_deref(),
            Some("sess-1:epoch-2:rev-3")
        );

        let reserved = prepare_save_and_bind(&ScriptSaveAndBindRequest {
            suggested_name: "CON.py".to_string(),
            text: "x = 1\n".to_string(),
            session_scope_key: None,
        })
        .unwrap();
        assert_eq!(reserved.file_name, "_CON.py");
    }

    #[test]
    fn save_and_bind_preserves_crlf_and_lf_without_bom_writes_atomically_and_registers_workspace_item() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());

        // 1. CRLF + leading BOM -> BOM stripped, CRLF preserved byte-for-byte, no banner injected.
        let crlf_req = ScriptSaveAndBindRequest {
            suggested_name: "win_study.py".to_string(),
            text: "\u{feff}import fullmag as fm\r\nMS = 800e3\r\n".to_string(),
            session_scope_key: Some("scope:1:2".to_string()),
        };
        let crlf_prepared = prepare_save_and_bind(&crlf_req).unwrap();
        assert_eq!(crlf_prepared.file_name, "win_study.py");
        let crlf_target = dir.path().join("win_study.py");
        let crlf_item = save_and_bind_choice(&ws, Some(&crlf_target), &crlf_prepared)
            .unwrap()
            .expect("confirmed dialog choice must return WorkspaceItem");
        let crlf_bytes = fs::read(&crlf_target).unwrap();
        assert!(!crlf_bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        assert_eq!(crlf_bytes, b"import fullmag as fm\r\nMS = 800e3\r\n");

        // Verify opaque WorkspaceItem registration + Save & Open events.
        assert!(crlf_item.id > 0);
        assert_eq!(crlf_item.kind, "script");
        assert_eq!(crlf_item.name, "win_study");
        assert_eq!(crlf_item.meta["origin"], "script_editor");
        assert_eq!(crlf_item.meta["bound_via_save_dialog"], true);
        assert_eq!(crlf_item.meta["uses_fullmag"], true);
        let history = workspace_commands::item_history(&ws, crlf_item.id, None).unwrap();
        let kinds: Vec<_> = history.events.iter().map(|e| (e.kind, e.actor)).collect();
        assert!(kinds.contains(&("save", "desktop")), "{kinds:?}");
        assert!(kinds.contains(&("open", "desktop")), "{kinds:?}");
        let reopened = workspace_commands::open_script_by_id(&ws, crlf_item.id).unwrap();
        assert_eq!(reopened.id, crlf_item.id);
        assert_eq!(reopened.kind, "script");

        // 2. LF preserved verbatim, no leftover .tmp files in directory.
        let lf_req = ScriptSaveAndBindRequest {
            suggested_name: "unix_study".to_string(),
            text: "import fullmag as fm\nMS = 900e3\n".to_string(),
            session_scope_key: None,
        };
        let lf_prepared = prepare_save_and_bind(&lf_req).unwrap();
        assert_eq!(lf_prepared.file_name, "unix_study.py");
        let lf_target = dir.path().join("unix_study.py");
        let lf_item = save_and_bind_choice(&ws, Some(&lf_target), &lf_prepared)
            .unwrap()
            .expect("LF save returns WorkspaceItem");
        assert_eq!(
            fs::read(&lf_target).unwrap(),
            b"import fullmag as fm\nMS = 900e3\n"
        );
        assert_ne!(lf_item.id, crlf_item.id);

        let entries: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert!(
            !entries.iter().any(|name| name.ends_with(".tmp")),
            "no temporary files may remain after atomic rename: {entries:?}"
        );
    }

    #[test]
    fn save_and_bind_returns_none_on_dialog_cancel_and_refuses_unconfirmed_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let existing = dir.path().join("existing.py");
        fs::write(&existing, b"original_bytes\n").unwrap();

        let prepared = prepare_save_and_bind(&ScriptSaveAndBindRequest {
            suggested_name: "existing.py".to_string(),
            text: "replacement_bytes\n".to_string(),
            session_scope_key: None,
        })
        .unwrap();

        // 1. Dialog cancelled (`None`) -> returns Ok(None), writes nothing, records nothing.
        let cancelled = save_and_bind_choice(&ws, None, &prepared).unwrap();
        assert!(cancelled.is_none());
        assert_eq!(fs::read(&existing).unwrap(), b"original_bytes\n");
        let items = workspace_commands::list_items(
            &ws,
            &workspace_commands::WorkspaceListQuery {
                kind: workspace_commands::KindFilter::Script,
                sort: None,
                search: None,
                limit: None,
                include_missing: None,
            },
        )
        .unwrap();
        assert!(items.is_empty(), "cancelled dialog must not register workspace items");

        // 2. Chosen path without `.py` that maps to existing `existing.py` -> refused (unconfirmed).
        let unconfirmed_err =
            save_and_bind_choice(&ws, Some(&dir.path().join("existing")), &prepared).unwrap_err();
        assert!(
            unconfirmed_err.contains("already exists"),
            "unexpected error: {unconfirmed_err}"
        );
        assert_eq!(fs::read(&existing).unwrap(), b"original_bytes\n");
    }

    #[test]
    fn save_and_bind_confirms_active_session_binding_over_loopback_and_rejects_non_loopback() {
        use std::net::TcpListener;
        use std::sync::mpsc;

        // Non-loopback API base must be rejected before dialing.
        let non_loopback_err = confirm_active_session_script_bind(
            "http://example.com:8081/",
            Some("pin-123"),
            "sess-1:1:1",
            42,
        )
        .unwrap_err();
        assert!(
            non_loopback_err.contains("non-loopback"),
            "unexpected error: {non_loopback_err}"
        );

        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let target = dir.path().join("bound_study.py");
        let prepared = prepare_save_and_bind(&ScriptSaveAndBindRequest {
            suggested_name: "bound_study.py".to_string(),
            text: "import fullmag as fm\nMS = 800e3\n".to_string(),
            session_scope_key: Some("sess-9:3:7".to_string()),
        })
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel::<String>();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            tx.send(req).unwrap();
            let body = r#"{"script_binding_id":"b1","binding_revision":2,"script_revision":3,"disk_sha256":"abc","disk_write_policy":{"writable":true,"reason":"ok"}}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
        });

        let api_base = format!("http://127.0.0.1:{port}/");
        let bound_item = save_and_bind_choice_with_session_binder(
            &ws,
            Some(&target),
            &prepared,
            |item, scope| {
                confirm_active_session_script_bind(&api_base, Some("desktop-pin-42"), scope, item.id)
            },
        )
        .unwrap()
        .expect("confirmed save and bind must return WorkspaceItem");
        server.join().unwrap();

        let captured = rx.recv().unwrap();
        let first_line = captured.lines().next().unwrap_or("");
        assert_eq!(first_line, "POST /v2/sessions/current/model/script/bind HTTP/1.1");
        let lower = captured.to_ascii_lowercase();
        assert!(
            lower.contains("x-fullmag-session-scope: sess-9:3:7"),
            "missing session scope header: {captured}"
        );
        assert!(
            lower.contains("x-fullmag-authoring-pin: desktop-pin-42"),
            "missing authoring pin header: {captured}"
        );
        let expected_body = format!(r#"{{"workspace_item_id":"{}"}}"#, bound_item.id);
        assert!(
            captured.ends_with(&expected_body),
            "expected opaque workspace_item_id body `{expected_body}`, got: {captured}"
        );
        assert!(
            !captured.contains("bound_study.py"),
            "bind HTTP request must never send filesystem paths (R2): {captured}"
        );
    }

    #[test]
    fn save_and_bind_cancel_skips_active_session_binder_and_preserves_previous_binding() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let prepared = prepare_save_and_bind(&ScriptSaveAndBindRequest {
            suggested_name: "new_target.py".to_string(),
            text: "import fullmag as fm\n".to_string(),
            session_scope_key: Some("sess-9:3:7".to_string()),
        })
        .unwrap();

        let mut binder_called = false;
        let cancelled = save_and_bind_choice_with_session_binder(&ws, None, &prepared, |_, _| {
            binder_called = true;
            Ok(())
        })
        .unwrap();
        assert!(cancelled.is_none());
        assert!(
            !binder_called,
            "cancelling Save As must never invoke the active-session binder"
        );
    }

    #[test]
    fn save_and_bind_accepts_realistic_canonical_session_scope_header_over_180_chars() {
        let realistic_scope = "session=session-550e8400-e29b-41d4-a716-446655440000&epoch=session-550e8400-e29b-41d4-a716-446655440000%402026-12-02T12%3A00%3A00Z%3Atombstone%3A2026-12-02T11%3A59%3A00Z&request_scope_epoch=instance%3A42";
        assert!(
            realistic_scope.chars().count() > 180,
            "test fixture must exceed legacy 160-char cap: len={}",
            realistic_scope.chars().count()
        );
        let prepared = prepare_save_and_bind(&ScriptSaveAndBindRequest {
            suggested_name: "canonical_scope_study.py".to_string(),
            text: "import fullmag as fm\n".to_string(),
            session_scope_key: Some(realistic_scope.to_string()),
        })
        .expect("realistic canonical x-fullmag-session-scope header must be accepted");
        assert_eq!(
            prepared.session_scope_key.as_deref(),
            Some(realistic_scope)
        );

        let oversized = "x".repeat(MAX_SESSION_SCOPE_KEY_CHARS + 1);
        let err = prepare_save_and_bind(&ScriptSaveAndBindRequest {
            suggested_name: "canonical_scope_study.py".to_string(),
            text: "import fullmag as fm\n".to_string(),
            session_scope_key: Some(oversized),
        })
        .unwrap_err();
        assert!(err.contains("too long"), "{err}");
    }

    #[test]
    fn active_session_script_bind_attaches_bridge_bearer_only_for_matching_origin() {
        use fullmag_runtime_control::window_bridge::{
            WindowBridgeSessionBootstrap, WINDOW_BRIDGE_BOOTSTRAP_SCHEMA,
        };
        use std::io::Read as _;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let bootstrap = WindowBridgeSessionBootstrap {
            schema: WINDOW_BRIDGE_BOOTSTRAP_SCHEMA.to_string(),
            origin: format!("http://127.0.0.1:{port}"),
            static_cookie_name: format!("fullmag_window_static_{port}"),
            static_cookie_value:
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            api_capability_token:
                "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210".to_string(),
        };
        let matching_base = format!("http://127.0.0.1:{port}/");
        let foreign_base = format!("http://127.0.0.1:{}/", port.saturating_add(1));

        let bearer_hdr = bridge_bearer_header_for_api_base(Some(&bootstrap), &matching_base)
            .expect("matching bridge origin must yield Authorization Bearer header");
        assert_eq!(bearer_hdr, bootstrap.to_bearer_header_value());
        assert!(
            bridge_bearer_header_for_api_base(Some(&bootstrap), &foreign_base).is_none(),
            "bridge capability token MUST NOT be attached to a mismatched API base origin"
        );

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            let raw = String::from_utf8_lossy(&buf[..n]).into_owned();
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
            );
            raw
        });

        confirm_active_session_script_bind_with_bearer(
            &matching_base,
            Some("desktop-pin-77"),
            Some(&bearer_hdr),
            "s1|s1@1|api:1",
            42,
        )
        .expect("script bind with matching bridge Bearer capability must succeed");

        let captured = server.join().unwrap();
        assert!(
            captured.contains(&format!("Authorization: {bearer_hdr}\r\n")),
            "script bind request must carry the bridge Bearer capability: {captured}"
        );
        assert!(
            !captured.to_ascii_lowercase().contains("cookie:"),
            "script bind request must NOT send Cookie auth: {captured}"
        );
        assert!(captured.contains("X-Fullmag-Authoring-Pin: desktop-pin-77\r\n"));
    }
}
