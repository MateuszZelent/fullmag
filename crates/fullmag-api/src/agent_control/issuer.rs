//! Private Unix domain socket grant control channel for `observer.v1` (P03).
//!
//! Enforces dual local operator authentication on every connection:
//! 1. Kernel `SO_PEERCRED` (`uid == geteuid()`, `gid == getegid()`, `pid > 1`)
//!    plus `/proc/<pid>/stat` PPID-chain walk rejecting `self_pid` and every
//!    descendant of `fullmag-api` (blocks solver workers and Python scripts).
//! 2. Constant-time SHA-256 verification of the non-inherited 256-bit
//!    `control_token` against the digest loaded at startup.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fullmag_application::agent_control::{
    DecimalU64, GrantId, GrantProfile, ObserverPermission, PrincipalId, SessionPin,
    OBSERVER_AUDIENCE,
};
use ring::constant_time::verify_slices_are_equal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;

use crate::agent_control::audit::AuditRing;
use crate::agent_control::auth::{
    ApprovedBinding, AuthError, GrantMetadata, GrantStore, DEFAULT_GRANT_TTL_SECONDS,
    DEFAULT_POLICY_REVISION, MAX_GRANT_TTL_SECONDS, MIN_GRANT_TTL_SECONDS,
};
use crate::agent_control::config::assert_no_symlinks_or_traversal;
use crate::router_v2::middleware::version;
use crate::types::AppState;

const PROTOCOL_VERSION: u32 = 1;
const MAX_REQUEST_BYTES: usize = 8 * 1024;
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_CONCURRENT_CONNECTIONS: usize = 4;
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_SUN_PATH_BYTES: usize = 104;
const MAX_PPID_WALK_DEPTH: usize = 64;

pub(crate) struct ControlSocketHandle {
    pub socket_path: PathBuf,
    pub task: JoinHandle<()>,
}

impl ControlSocketHandle {
    pub(crate) async fn shutdown(self) {
        self.task.abort();
        let _ = self.task.await;
        remove_socket_if_socket(&self.socket_path);
    }
}

#[derive(Clone)]
pub(crate) struct ControlServerConfig {
    pub socket_path: PathBuf,
    pub control_token_sha256: [u8; 32],
    #[cfg(test)]
    pub allow_self_pid_for_test: bool,
}

#[derive(Deserialize)]
struct AuthEnvelope {
    v: u32,
    control_token: String,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum RawControlRequest {
    Preview {
        #[allow(dead_code)]
        v: u32,
        #[allow(dead_code)]
        control_token: String,
        session_id: String,
        #[serde(default)]
        principal_id: Option<String>,
        #[serde(default)]
        ttl_seconds: Option<u64>,
        #[serde(default)]
        permissions: Option<Vec<ObserverPermission>>,
    },
    Issue {
        #[allow(dead_code)]
        v: u32,
        #[allow(dead_code)]
        control_token: String,
        #[serde(default)]
        preview_id: Option<String>,
        #[serde(default)]
        principal_id: Option<String>,
        session_id: String,
        expected_api_instance_id: String,
        expected_session_epoch: String,
        expected_request_scope_epoch: String,
        #[serde(default)]
        ttl_seconds: Option<u64>,
        #[serde(default)]
        permissions: Option<Vec<ObserverPermission>>,
    },
    List {
        #[allow(dead_code)]
        v: u32,
        #[allow(dead_code)]
        control_token: String,
    },
    Revoke {
        #[allow(dead_code)]
        v: u32,
        #[allow(dead_code)]
        control_token: String,
        #[serde(default)]
        grant_id: Option<String>,
        #[serde(default)]
        all: Option<bool>,
    },
}

#[derive(Serialize)]
struct ErrorResponse {
    ok: bool,
    code: &'static str,
    message: String,
}

#[derive(Serialize)]
struct PreviewPayload {
    preview_id: String,
    api_instance_id: String,
    session_id: String,
    session_epoch: String,
    request_scope_epoch: String,
    profile: GrantProfile,
    audience: &'static str,
    policy_revision: DecimalU64,
    principal_id: PrincipalId,
    permissions: Vec<ObserverPermission>,
    ttl_seconds: u64,
    session_status: String,
    run_id: Option<String>,
}

#[derive(Serialize)]
struct PreviewResponse {
    ok: bool,
    preview: PreviewPayload,
}

#[derive(Serialize)]
struct IssueResponse {
    ok: bool,
    grant: GrantMetadata,
    bearer_token: String,
}

#[derive(Serialize)]
struct ListResponse {
    ok: bool,
    api_instance_id: String,
    profile: GrantProfile,
    grants: Vec<GrantMetadata>,
}

#[derive(Serialize)]
struct RevokeResponse {
    ok: bool,
    revoked_grant_ids: Vec<GrantId>,
}

pub(crate) fn validate_socket_path(path: &Path) -> Result<(), String> {
    assert_no_symlinks_or_traversal(path)?;
    let Some(parent) = path.parent() else {
        return Err("control socket path must have a parent directory".to_string());
    };
    if parent.as_os_str().is_empty() || path.file_name().is_none() {
        return Err("control socket path must name a file inside a directory".to_string());
    }
    let byte_len = path.as_os_str().as_encoded_bytes().len();
    if byte_len >= MAX_SUN_PATH_BYTES {
        return Err(format!(
            "control socket path exceeds Unix sun_path safety limit ({byte_len} >= {MAX_SUN_PATH_BYTES})"
        ));
    }
    Ok(())
}

/// Parse PPID (field 4) from Linux `/proc/<pid>/stat`, safely skipping process
/// `comm` names that may contain spaces or parentheses.
pub(crate) fn parse_proc_stat_ppid(stat_contents: &str) -> Option<u32> {
    let close_paren = stat_contents.rfind(')')?;
    let after_comm = stat_contents.get(close_paren + 1..)?.trim_start();
    // Fields after `(comm)`: [0]=state, [1]=ppid, [2]=pgrp, ...
    let mut fields = after_comm.split_whitespace();
    let _state = fields.next()?;
    let ppid_str = fields.next()?;
    ppid_str.parse::<u32>().ok()
}

/// Returns `true` when `peer_pid` is `self_pid` (unless `allow_self`) or any
/// descendant of `self_pid`, or when the PID is invalid (`<= 1`).
pub(crate) fn is_pid_self_or_descendant_with_lookup<F>(
    peer_pid: u32,
    self_pid: u32,
    allow_self: bool,
    parent_of: F,
) -> bool
where
    F: Fn(u32) -> Option<u32>,
{
    if peer_pid <= 1 {
        return true;
    }
    if peer_pid == self_pid {
        return !allow_self;
    }
    let mut current = peer_pid;
    let mut visited = HashSet::with_capacity(16);
    visited.insert(current);
    for _ in 0..MAX_PPID_WALK_DEPTH {
        let Some(parent) = parent_of(current) else {
            return false;
        };
        if parent == self_pid {
            return true;
        }
        if parent <= 1 || !visited.insert(parent) {
            return false;
        }
        current = parent;
    }
    // Deep/ambiguous ancestry fails closed.
    true
}

#[cfg(unix)]
fn read_proc_ppid(pid: u32) -> Option<u32> {
    let stat_path = format!("/proc/{pid}/stat");
    let raw = fs::read_to_string(stat_path).ok()?;
    parse_proc_stat_ppid(&raw)
}

#[cfg(unix)]
fn verify_peer_credentials(
    stream: &tokio::net::UnixStream,
    allow_self_pid: bool,
) -> Result<(), &'static str> {
    let cred = stream.peer_cred().map_err(|_| "peer_cred_unavailable")?;
    let expected_uid = unsafe { libc::geteuid() };
    let expected_gid = unsafe { libc::getegid() };
    if cred.uid() != expected_uid || cred.gid() != expected_gid {
        return Err("peer_uid_gid_mismatch");
    }
    let Some(raw_pid) = cred.pid() else {
        return Err("peer_pid_unavailable");
    };
    if raw_pid <= 1 {
        return Err("peer_pid_invalid");
    }
    let peer_pid = raw_pid as u32;
    let self_pid = std::process::id();
    if is_pid_self_or_descendant_with_lookup(peer_pid, self_pid, allow_self_pid, read_proc_ppid) {
        return Err("peer_is_descendant_or_self");
    }
    Ok(())
}

#[cfg(unix)]
fn prepare_private_socket_dir(parent: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

    assert_no_symlinks_or_traversal(parent)?;
    if !parent.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|e| format!("failed creating MCP control directory: {e}"))?;
        // Ensure exact 0700 independent of umask.
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("failed setting 0700 on MCP control directory: {e}"))?;
    }
    assert_no_symlinks_or_traversal(parent)?;
    let meta = fs::symlink_metadata(parent)
        .map_err(|e| format!("cannot inspect MCP control directory: {e}"))?;
    if !meta.is_dir() {
        return Err("MCP control parent path is not a directory".to_string());
    }
    let expected_uid = unsafe { libc::geteuid() };
    let expected_gid = unsafe { libc::getegid() };
    if meta.uid() != expected_uid || meta.gid() != expected_gid {
        return Err("MCP control directory is not owned by the API UID/GID".to_string());
    }
    let mode = meta.mode() & 0o777;
    if mode != 0o700 {
        return Err(format!(
            "MCP control directory must have mode 0700 (found 0{mode:o})"
        ));
    }
    Ok(())
}

fn remove_socket_if_socket(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        if let Ok(meta) = fs::symlink_metadata(path) {
            if meta.file_type().is_socket() {
                let _ = fs::remove_file(path);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

#[cfg(unix)]
pub(crate) fn bind_and_spawn(
    state: Arc<AppState>,
    grants: Arc<GrantStore>,
    audit: Arc<AuditRing>,
    config: ControlServerConfig,
) -> Result<ControlSocketHandle, String> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};

    validate_socket_path(&config.socket_path)?;
    let parent = config
        .socket_path
        .parent()
        .ok_or_else(|| "control socket path has no parent".to_string())?;
    prepare_private_socket_dir(parent)?;

    if let Ok(existing) = fs::symlink_metadata(&config.socket_path) {
        if !existing.file_type().is_socket() {
            return Err(
                "refusing to replace non-socket entry at MCP control socket path".to_string(),
            );
        }
        fs::remove_file(&config.socket_path)
            .map_err(|e| format!("failed removing stale MCP control socket: {e}"))?;
    }

    let listener = tokio::net::UnixListener::bind(&config.socket_path)
        .map_err(|e| format!("failed binding MCP control socket: {e}"))?;
    fs::set_permissions(&config.socket_path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("failed setting 0600 on MCP control socket: {e}"))?;

    let socket_path = config.socket_path.clone();
    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTIONS));
    #[cfg(test)]
    let allow_self = config.allow_self_pid_for_test;
    #[cfg(not(test))]
    let allow_self = false;
    let expected_token_sha256 = config.control_token_sha256;

    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _addr)) = listener.accept().await else {
                break;
            };
            let Ok(permit) = semaphore.clone().try_acquire_owned() else {
                drop(stream);
                continue;
            };
            let state = state.clone();
            let grants = grants.clone();
            let audit = audit.clone();
            tokio::spawn(async move {
                let _permit = permit;
                handle_connection(
                    stream,
                    state,
                    grants,
                    audit,
                    expected_token_sha256,
                    allow_self,
                )
                .await;
            });
        }
    });

    Ok(ControlSocketHandle { socket_path, task })
}

#[cfg(not(unix))]
pub(crate) fn bind_and_spawn(
    _state: Arc<AppState>,
    _grants: Arc<GrantStore>,
    _audit: Arc<AuditRing>,
    _config: ControlServerConfig,
) -> Result<ControlSocketHandle, String> {
    Err("MCP Unix control socket is supported on Unix hosts only".to_string())
}

#[cfg(unix)]
async fn handle_connection(
    mut stream: tokio::net::UnixStream,
    state: Arc<AppState>,
    grants: Arc<GrantStore>,
    audit: Arc<AuditRing>,
    expected_token_sha256: [u8; 32],
    allow_self_pid: bool,
) {
    let started = Instant::now();
    let req_id = format!("ctl-{}", uuid::Uuid::new_v4());

    if let Err(reason) = verify_peer_credentials(&stream, allow_self_pid) {
        let reply = error_json("unauthorized", "control peer verification failed");
        let _ = write_bounded_line(&mut stream, &reply).await;
        audit.record(
            &req_id,
            None,
            "control.peer",
            DEFAULT_POLICY_REVISION,
            reason,
            None,
            started.elapsed().as_millis() as u64,
            reply.len() as u64,
        );
        return;
    }

    let line = match tokio::time::timeout(IO_TIMEOUT, read_bounded_line(&mut stream)).await {
        Ok(Ok(line)) => line,
        Ok(Err(code)) => {
            let reply = error_json(code, "malformed or oversized control request");
            let _ = write_bounded_line(&mut stream, &reply).await;
            audit.record(
                &req_id,
                None,
                "control.read",
                DEFAULT_POLICY_REVISION,
                code,
                None,
                started.elapsed().as_millis() as u64,
                reply.len() as u64,
            );
            return;
        }
        Err(_) => {
            let reply = error_json("invalid_request", "control request timed out");
            let _ = write_bounded_line(&mut stream, &reply).await;
            return;
        }
    };

    let envelope: AuthEnvelope = match serde_json::from_str(&line) {
        Ok(env) => env,
        Err(_) => {
            let reply = error_json("invalid_request", "invalid control request schema");
            let _ = write_bounded_line(&mut stream, &reply).await;
            audit.record(
                &req_id,
                None,
                "control.parse",
                DEFAULT_POLICY_REVISION,
                "invalid_request",
                None,
                started.elapsed().as_millis() as u64,
                reply.len() as u64,
            );
            return;
        }
    };

    if envelope.v != PROTOCOL_VERSION {
        let reply = error_json("invalid_request", "unsupported control protocol version");
        let _ = write_bounded_line(&mut stream, &reply).await;
        return;
    }

    if !verify_control_token(&envelope.control_token, &expected_token_sha256) {
        let reply = error_json("unauthorized", "control authentication failed");
        let _ = write_bounded_line(&mut stream, &reply).await;
        audit.record(
            &req_id,
            None,
            "control.auth",
            DEFAULT_POLICY_REVISION,
            "unauthorized",
            None,
            started.elapsed().as_millis() as u64,
            reply.len() as u64,
        );
        return;
    }

    let parsed: RawControlRequest = match serde_json::from_str(&line) {
        Ok(req) => req,
        Err(_) => {
            let reply = error_json("invalid_request", "invalid control operation payload");
            let _ = write_bounded_line(&mut stream, &reply).await;
            audit.record(
                &req_id,
                None,
                "control.parse",
                DEFAULT_POLICY_REVISION,
                "invalid_request",
                None,
                started.elapsed().as_millis() as u64,
                reply.len() as u64,
            );
            return;
        }
    };

    let (action_name, outcome, grant_id, scope_material, reply) =
        dispatch_control_op(&state, &grants, parsed).await;

    let _ = write_bounded_line(&mut stream, &reply).await;
    audit.record(
        &req_id,
        grant_id.as_deref(),
        action_name,
        DEFAULT_POLICY_REVISION,
        outcome,
        scope_material.as_deref(),
        started.elapsed().as_millis() as u64,
        reply.len() as u64,
    );
}

#[cfg(unix)]
async fn read_bounded_line(stream: &mut tokio::net::UnixStream) -> Result<String, &'static str> {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::with_capacity(512);
    loop {
        let chunk = reader
            .fill_buf()
            .await
            .map_err(|_| "invalid_request")?;
        if chunk.is_empty() {
            break;
        }
        if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
            if buf.len() + pos > MAX_REQUEST_BYTES {
                return Err("invalid_request");
            }
            buf.extend_from_slice(&chunk[..pos]);
            reader.consume(pos + 1);
            break;
        }
        if buf.len() + chunk.len() > MAX_REQUEST_BYTES {
            return Err("invalid_request");
        }
        let len = chunk.len();
        buf.extend_from_slice(chunk);
        reader.consume(len);
    }
    if buf.is_empty() {
        return Err("invalid_request");
    }
    String::from_utf8(buf).map_err(|_| "invalid_request")
}

#[cfg(unix)]
async fn write_bounded_line(
    stream: &mut tokio::net::UnixStream,
    payload: &str,
) -> Result<(), ()> {
    if payload.len() + 1 > MAX_RESPONSE_BYTES {
        let fallback = error_json("invalid_request", "control response exceeded size bound");
        let _ = tokio::time::timeout(IO_TIMEOUT, async {
            stream.write_all(fallback.as_bytes()).await?;
            stream.write_all(b"\n").await?;
            stream.flush().await
        })
        .await;
        return Err(());
    }
    tokio::time::timeout(IO_TIMEOUT, async {
        stream.write_all(payload.as_bytes()).await?;
        stream.write_all(b"\n").await?;
        stream.flush().await
    })
    .await
    .map_err(|_| ())?
    .map_err(|_| ())
}

fn verify_control_token(raw: &str, expected_sha256: &[u8; 32]) -> bool {
    if raw.len() != 64 || !raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return false;
    }
    let digest = Sha256::digest(raw.as_bytes());
    verify_slices_are_equal(digest.as_slice(), expected_sha256).is_ok()
}

fn error_json(code: &'static str, message: impl Into<String>) -> String {
    serde_json::to_string(&ErrorResponse {
        ok: false,
        code,
        message: message.into(),
    })
    .unwrap_or_else(|_| {
        r#"{"ok":false,"code":"invalid_request","message":"serialization error"}"#.to_string()
    })
}

fn resolve_permissions_and_ttl(
    permissions: Option<Vec<ObserverPermission>>,
    ttl_seconds: Option<u64>,
) -> Result<(BTreeSet<ObserverPermission>, Vec<ObserverPermission>, u64), (&'static str, String)> {
    let ttl = ttl_seconds.unwrap_or(DEFAULT_GRANT_TTL_SECONDS);
    if !(MIN_GRANT_TTL_SECONDS..=MAX_GRANT_TTL_SECONDS).contains(&ttl) {
        return Err((
            "invalid_request",
            format!("ttl_seconds must be in {MIN_GRANT_TTL_SECONDS}..={MAX_GRANT_TTL_SECONDS}"),
        ));
    }
    let set: BTreeSet<ObserverPermission> = match permissions {
        Some(list) => list.into_iter().collect(),
        None => ObserverPermission::ALL.into_iter().collect(),
    };
    if !set.contains(&ObserverPermission::SessionRead) {
        return Err((
            "invalid_request",
            "observer.v1 grant must include session.read".to_string(),
        ));
    }
    let ordered: Vec<ObserverPermission> = ObserverPermission::ALL
        .into_iter()
        .filter(|p| set.contains(p))
        .collect();
    Ok((set, ordered, ttl))
}

struct LiveSessionIdentity {
    context_id: u64,
    pin: SessionPin,
    session_status: String,
    run_id: Option<String>,
}

async fn resolve_exact_live_session(
    state: &AppState,
    session_id: &str,
) -> Option<LiveSessionIdentity> {
    if session_id.trim().is_empty() || state.is_session_id_retired(session_id) {
        return None;
    }
    // Strictly look up the explicitly requested session in live_sessions;
    // NEVER fall back to `current` or `bound_session`.
    let ctx = state.get_live_session(session_id)?;
    let guard = ctx.current_live_state.read().await;
    let snapshot = guard.as_ref()?;
    if snapshot.session.session_id != session_id {
        return None;
    }
    let epoch_counter = ctx.current_live_session_epoch.load(Ordering::Acquire);
    let session_epoch = crate::router_v2::handlers::sessions::current_live_session_epoch(snapshot);
    let request_scope_epoch = format!("{}:{epoch_counter}", state.request_scope_instance_id);
    let run_id = snapshot
        .run
        .as_ref()
        .map(|r| r.run_id.clone())
        .filter(|r| !r.trim().is_empty());
    Some(LiveSessionIdentity {
        context_id: ctx.context_id,
        pin: SessionPin {
            api_instance_id: version::instance_id().to_string(),
            session_id: snapshot.session.session_id.clone(),
            session_epoch,
            request_scope_epoch,
        },
        session_status: snapshot.session.status.clone(),
        run_id,
    })
}

async fn dispatch_control_op(
    state: &Arc<AppState>,
    grants: &Arc<GrantStore>,
    op: RawControlRequest,
) -> (&'static str, &'static str, Option<String>, Option<String>, String) {
    let now = Instant::now();
    match op {
        RawControlRequest::Preview {
            session_id,
            principal_id,
            ttl_seconds,
            permissions,
            ..
        } => {
            let principal = match PrincipalId::parse(
                principal_id.unwrap_or_else(|| "local-operator-client".to_string()),
            ) {
                Ok(p) => p,
                Err(_) => {
                    return (
                        "control.preview",
                        "invalid_request",
                        None,
                        None,
                        error_json("invalid_request", "invalid principal_id"),
                    );
                }
            };
            let (_, ordered_perms, ttl) = match resolve_permissions_and_ttl(permissions, ttl_seconds)
            {
                Ok(v) => v,
                Err((code, msg)) => {
                    return ("control.preview", code, None, None, error_json(code, msg));
                }
            };
            let Some(live) = resolve_exact_live_session(state, &session_id).await else {
                return (
                    "control.preview",
                    "session_not_found",
                    None,
                    None,
                    error_json("session_not_found", "requested live session was not found"),
                );
            };
            let preview_id = match grants.store_preview(live.context_id, live.pin.clone(), now) {
                Ok(id) => id,
                Err(AuthError::Disabled) => {
                    return (
                        "control.preview",
                        "disabled",
                        None,
                        None,
                        error_json("disabled", "MCP observer profile is disabled"),
                    );
                }
                Err(_) => {
                    return (
                        "control.preview",
                        "invalid_request",
                        None,
                        None,
                        error_json("invalid_request", "failed to allocate preview nonce"),
                    );
                }
            };
            let scope_material = format!(
                "{}|{}|{}",
                live.pin.session_id, live.pin.session_epoch, live.pin.request_scope_epoch
            );
            let resp = serde_json::to_string(&PreviewResponse {
                ok: true,
                preview: PreviewPayload {
                    preview_id,
                    api_instance_id: live.pin.api_instance_id,
                    session_id: live.pin.session_id,
                    session_epoch: live.pin.session_epoch,
                    request_scope_epoch: live.pin.request_scope_epoch,
                    profile: GrantProfile::ObserverV1,
                    audience: OBSERVER_AUDIENCE,
                    policy_revision: DecimalU64::new(DEFAULT_POLICY_REVISION),
                    principal_id: principal,
                    permissions: ordered_perms,
                    ttl_seconds: ttl,
                    session_status: live.session_status,
                    run_id: live.run_id,
                },
            })
            .unwrap_or_else(|_| error_json("invalid_request", "serialization failed"));
            ("control.preview", "ok", None, Some(scope_material), resp)
        }
        RawControlRequest::Issue {
            preview_id,
            principal_id,
            session_id,
            expected_api_instance_id,
            expected_session_epoch,
            expected_request_scope_epoch,
            ttl_seconds,
            permissions,
            ..
        } => {
            let principal = match PrincipalId::parse(
                principal_id.unwrap_or_else(|| "local-operator-client".to_string()),
            ) {
                Ok(p) => p,
                Err(_) => {
                    return (
                        "control.issue",
                        "invalid_request",
                        None,
                        None,
                        error_json("invalid_request", "invalid principal_id"),
                    );
                }
            };
            let (perm_set, _, ttl) = match resolve_permissions_and_ttl(permissions, ttl_seconds) {
                Ok(v) => v,
                Err((code, msg)) => {
                    return ("control.issue", code, None, None, error_json(code, msg));
                }
            };

            let consumed_preview = if let Some(ref pid) = preview_id {
                match grants.consume_preview(pid, now) {
                    Some(preview) => Some(preview),
                    None => {
                        return (
                            "control.issue",
                            "preview_invalid",
                            None,
                            None,
                            error_json("preview_invalid", "preview_id is invalid or expired"),
                        );
                    }
                }
            } else {
                None
            };

            let Some(live) = resolve_exact_live_session(state, &session_id).await else {
                return (
                    "control.issue",
                    "session_not_found",
                    None,
                    None,
                    error_json("session_not_found", "requested live session was not found"),
                );
            };

            let expected_pin = SessionPin {
                api_instance_id: expected_api_instance_id,
                session_id: session_id.clone(),
                session_epoch: expected_session_epoch,
                request_scope_epoch: expected_request_scope_epoch,
            };

            let preview_matches = consumed_preview
                .as_ref()
                .is_none_or(|p| p.context_id == live.context_id && p.session_pin == live.pin);

            if !preview_matches || live.pin != expected_pin {
                return (
                    "control.issue",
                    "session_changed",
                    None,
                    None,
                    error_json(
                        "session_changed",
                        "live session identity or epoch changed since preview; re-preview before issuing",
                    ),
                );
            }

            match grants.issue(ApprovedBinding {
                principal_id: principal,
                audience: OBSERVER_AUDIENCE.to_string(),
                session_pin: live.pin.clone(),
                permissions: perm_set,
                ttl: Duration::from_secs(ttl),
            }) {
                Ok(issued) => {
                    let grant_id = issued.metadata.grant_id.as_str().to_string();
                    let scope_material = format!(
                        "{}|{}|{}",
                        live.pin.session_id, live.pin.session_epoch, live.pin.request_scope_epoch
                    );
                    let token_str = issued
                        .bearer_token
                        .expose_str()
                        .unwrap_or_default()
                        .to_string();
                    let resp = serde_json::to_string(&IssueResponse {
                        ok: true,
                        grant: issued.metadata,
                        bearer_token: token_str,
                    })
                    .unwrap_or_else(|_| error_json("invalid_request", "serialization failed"));
                    (
                        "control.issue",
                        "ok",
                        Some(grant_id),
                        Some(scope_material),
                        resp,
                    )
                }
                Err(AuthError::Disabled) => (
                    "control.issue",
                    "disabled",
                    None,
                    None,
                    error_json("disabled", "MCP observer profile is disabled"),
                ),
                Err(AuthError::CapacityExceeded) => (
                    "control.issue",
                    "capacity_exceeded",
                    None,
                    None,
                    error_json("capacity_exceeded", "active grant capacity exceeded"),
                ),
                Err(_) => (
                    "control.issue",
                    "invalid_request",
                    None,
                    None,
                    error_json("invalid_request", "failed to issue observer grant"),
                ),
            }
        }
        RawControlRequest::List { .. } => {
            let list = grants.list(now);
            let resp = serde_json::to_string(&ListResponse {
                ok: true,
                api_instance_id: grants.api_instance_id().to_string(),
                profile: GrantProfile::ObserverV1,
                grants: list,
            })
            .unwrap_or_else(|_| error_json("invalid_request", "serialization failed"));
            ("control.list", "ok", None, None, resp)
        }
        RawControlRequest::Revoke { grant_id, all, .. } => match (grant_id, all.unwrap_or(false)) {
            (Some(raw_id), false) => {
                let Ok(gid) = GrantId::parse(raw_id) else {
                    return (
                        "control.revoke",
                        "invalid_request",
                        None,
                        None,
                        error_json("invalid_request", "invalid grant_id"),
                    );
                };
                match grants.revoke(&gid) {
                    Ok(_) => {
                        let resp = serde_json::to_string(&RevokeResponse {
                            ok: true,
                            revoked_grant_ids: vec![gid.clone()],
                        })
                        .unwrap_or_else(|_| error_json("invalid_request", "serialization failed"));
                        (
                            "control.revoke",
                            "ok",
                            Some(gid.as_str().to_string()),
                            None,
                            resp,
                        )
                    }
                    Err(AuthError::GrantNotFound) => (
                        "control.revoke",
                        "grant_not_found",
                        None,
                        None,
                        error_json("grant_not_found", "grant_id was not found"),
                    ),
                    Err(AuthError::Disabled) => (
                        "control.revoke",
                        "disabled",
                        None,
                        None,
                        error_json("disabled", "MCP observer profile is disabled"),
                    ),
                    Err(_) => (
                        "control.revoke",
                        "invalid_request",
                        None,
                        None,
                        error_json("invalid_request", "grant revoke failed"),
                    ),
                }
            }
            (None, true) => {
                let revoked_grant_ids = grants.revoke_all();
                let resp = serde_json::to_string(&RevokeResponse {
                    ok: true,
                    revoked_grant_ids,
                })
                .unwrap_or_else(|_| error_json("invalid_request", "serialization failed"));
                ("control.revoke", "ok", None, None, resp)
            }
            _ => (
                "control.revoke",
                "invalid_request",
                None,
                None,
                error_json(
                    "invalid_request",
                    "revoke requires exactly one of grant_id or all=true",
                ),
            ),
        },
    }
}
