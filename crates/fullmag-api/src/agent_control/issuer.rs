//! Private Unix domain socket grant control channel for `observer.v1` (P03).
//!
//! Enforces dual local operator authentication on every connection:
//! 1. Kernel `SO_PEERCRED` (`uid == geteuid()`, `gid == getegid()`, `pid > 1`)
//!    plus tri-state `/proc/<pid>/stat` PPID-chain & `starttime` verification
//!    rejecting `self_pid`, every descendant of `fullmag-api`, and any
//!    `Indeterminate` ancestry (unreadable `/proc`, cycle, depth limit, or PID
//!    reuse), while cleanly admitting external container-exec peers (`ppid=0`
//!    or `ppid=1` in rootless Podman/Docker PID namespaces).
//! 2. Constant-time SHA-256 verification of the non-inherited 256-bit
//!    `control_token` against the digest loaded at startup.
//!
//! Security hardening (R01–R04):
//! - Previews pin normalized `(principal_id, ttl_seconds, permissions)` and
//!   `issue` inherits omitted preview fields or rejects any mismatch
//!   (`preview_mismatch`); preview-less `issue` requires explicit `principal_id`
//!   plus all three live session pins.
//! - Live session resolution re-verifies registry presence, `context_id`,
//!   `closed_tx`, and atomic `epoch_counter` AFTER awaiting the read lock.
//! - Socket directory ownership is anchored via `O_DIRECTORY | O_NOFOLLOW` +
//!   `fstat` / `fstatat` / `unlinkat` across bind and `0600` setup.
//! - Requests require a terminating `\n`, share ONE unified `2 s` deadline
//!   across read + dispatch + write, volatile-zeroize secret-bearing buffers,
//!   and distinguish operation acceptance vs response delivery failure in audit.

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
    zeroize_bytes, ApprovedBinding, AuthError, GrantMetadata, GrantStore, ZeroizingString,
    DEFAULT_GRANT_TTL_SECONDS, DEFAULT_POLICY_REVISION, MAX_GRANT_TTL_SECONDS,
    MIN_GRANT_TTL_SECONDS,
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

/// Volatile-zeroized byte buffer for intermediate control IPC reads.
struct ZeroizingBytes(Vec<u8>);

impl ZeroizingBytes {
    fn with_capacity(cap: usize) -> Self {
        Self(Vec::with_capacity(cap))
    }

    fn into_zeroizing_string(mut self) -> Result<ZeroizingString, ()> {
        let taken = std::mem::take(&mut self.0);
        match String::from_utf8(taken) {
            Ok(s) => Ok(ZeroizingString::new(s)),
            Err(err) => {
                let mut bytes = err.into_bytes();
                zeroize_bytes(&mut bytes);
                Err(())
            }
        }
    }
}

impl Drop for ZeroizingBytes {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.0);
    }
}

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
    control_token: ZeroizingString,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum RawControlRequest {
    Preview {
        #[allow(dead_code)]
        v: u32,
        #[allow(dead_code)]
        control_token: ZeroizingString,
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
        control_token: ZeroizingString,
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
        control_token: ZeroizingString,
    },
    Revoke {
        #[allow(dead_code)]
        v: u32,
        #[allow(dead_code)]
        control_token: ZeroizingString,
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
struct IssueResponse<'a> {
    ok: bool,
    grant: GrantMetadata,
    bearer_token: &'a str,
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

/// Process identity tuple extracted from Linux `/proc/<pid>/stat` (fields 4 & 22).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ProcIdentity {
    pub ppid: u32,
    pub starttime: u64,
}

/// Tri-state peer process ancestry verification (R03). Only
/// [`PeerLineage::VerifiedNotDescendant`] is admitted; both `DescendantOfApi`
/// and `Indeterminate` fail closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PeerLineage {
    VerifiedNotDescendant,
    DescendantOfApi,
    Indeterminate,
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

/// Parse `(ppid, starttime)` (fields 4 and 22) from Linux `/proc/<pid>/stat`,
/// safely skipping process `comm` names that may contain spaces or parentheses.
pub(crate) fn parse_proc_stat_identity(stat_contents: &str) -> Option<ProcIdentity> {
    let close_paren = stat_contents.rfind(')')?;
    let after_comm = stat_contents.get(close_paren + 1..)?.trim_start();
    // Fields after `(comm)`:
    // [0]=state(3), [1]=ppid(4), ..., [19]=starttime(22).
    let mut fields = after_comm.split_whitespace();
    let _state = fields.next()?;
    let ppid = fields.next()?.parse::<u32>().ok()?;
    let starttime = fields.nth(17)?.parse::<u64>().ok()?;
    Some(ProcIdentity { ppid, starttime })
}

/// Backwards-compatible helper exposing just PPID parsing.
#[cfg(test)]
pub(crate) fn parse_proc_stat_ppid(stat_contents: &str) -> Option<u32> {
    let close_paren = stat_contents.rfind(')')?;
    let after_comm = stat_contents.get(close_paren + 1..)?.trim_start();
    let mut fields = after_comm.split_whitespace();
    let _state = fields.next()?;
    fields.next()?.parse::<u32>().ok()
}

/// Tri-state process ancestry check with PID-reuse stability verification (R03).
///
/// - Rejects `self_pid` (unless `allow_self`) and any descendant of `self_pid`
///   with [`PeerLineage::DescendantOfApi`].
/// - Fails closed with [`PeerLineage::Indeterminate`] on invalid PID (`<= 1`),
///   unreadable/unparseable `/proc/<pid>/stat`, cycle, depth overflow, or a
///   change in `(ppid, starttime)` for `peer_pid` between start and end of walk.
/// - Admits external container-exec peers whose `/proc/<pid>/stat` reaches PID
///   namespace root (`ppid == 0` in rootless Podman/Docker `exec`, or `ppid == 1`
///   when `self_pid != 1`) without passing through `self_pid`.
pub(crate) fn classify_peer_lineage_with_lookup<F>(
    peer_pid: u32,
    self_pid: u32,
    allow_self: bool,
    lookup: F,
) -> PeerLineage
where
    F: Fn(u32) -> Option<ProcIdentity>,
{
    if peer_pid == self_pid {
        return if allow_self {
            PeerLineage::VerifiedNotDescendant
        } else {
            PeerLineage::DescendantOfApi
        };
    }
    if peer_pid <= 1 {
        return PeerLineage::Indeterminate;
    }

    let Some(peer_before) = lookup(peer_pid) else {
        return PeerLineage::Indeterminate;
    };

    let mut current = peer_pid;
    let mut visited = HashSet::with_capacity(16);
    visited.insert(current);

    for _ in 0..MAX_PPID_WALK_DEPTH {
        let Some(identity) = lookup(current) else {
            return PeerLineage::Indeterminate;
        };
        if identity.ppid == self_pid {
            return PeerLineage::DescendantOfApi;
        }
        if identity.ppid == 0 || identity.ppid == 1 {
            // Re-verify peer process identity stability to catch PID reuse.
            return match lookup(peer_pid) {
                Some(peer_after) if peer_after == peer_before => {
                    PeerLineage::VerifiedNotDescendant
                }
                _ => PeerLineage::Indeterminate,
            };
        }
        if !visited.insert(identity.ppid) {
            return PeerLineage::Indeterminate;
        }
        current = identity.ppid;
    }

    PeerLineage::Indeterminate
}

#[cfg(unix)]
fn read_proc_identity(pid: u32) -> Option<ProcIdentity> {
    let stat_path = format!("/proc/{pid}/stat");
    let raw = fs::read_to_string(stat_path).ok()?;
    parse_proc_stat_identity(&raw)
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
    match classify_peer_lineage_with_lookup(peer_pid, self_pid, allow_self_pid, read_proc_identity)
    {
        PeerLineage::VerifiedNotDescendant => {
            // Re-check socket peer cred after walk to ensure connection stability.
            let cred_after = stream.peer_cred().map_err(|_| "peer_cred_unavailable")?;
            if cred_after.pid() != Some(raw_pid)
                || cred_after.uid() != expected_uid
                || cred_after.gid() != expected_gid
            {
                return Err("peer_lineage_indeterminate");
            }
            Ok(())
        }
        PeerLineage::DescendantOfApi => Err("peer_is_descendant_or_self"),
        PeerLineage::Indeterminate => Err("peer_lineage_indeterminate"),
    }
}

#[cfg(unix)]
struct VerifiedSocketDir {
    fd: std::os::fd::OwnedFd,
    dev: libc::dev_t,
    ino: libc::ino_t,
}

#[cfg(unix)]
fn open_and_verify_private_socket_dir(parent: &Path) -> Result<VerifiedSocketDir, String> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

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

    let c_parent = CString::new(parent.as_os_str().as_bytes())
        .map_err(|_| "MCP control directory path contains NUL".to_string())?;
    let raw_fd = unsafe {
        libc::open(
            c_parent.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw_fd < 0 {
        return Err(format!(
            "cannot open MCP control directory safely: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: `raw_fd` was just returned as a valid owned file descriptor by `libc::open`.
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    let (dev, ino) = verify_dir_fd_stat(fd.as_raw_fd())?;
    Ok(VerifiedSocketDir { fd, dev, ino })
}

#[cfg(unix)]
fn verify_dir_fd_stat(dir_fd: std::os::fd::RawFd) -> Result<(libc::dev_t, libc::ino_t), String> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(dir_fd, &mut st) } != 0 {
        return Err(format!(
            "cannot fstat MCP control directory: {}",
            std::io::Error::last_os_error()
        ));
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFDIR {
        return Err("MCP control parent path is not a directory".to_string());
    }
    let expected_uid = unsafe { libc::geteuid() };
    let expected_gid = unsafe { libc::getegid() };
    if st.st_uid != expected_uid || st.st_gid != expected_gid {
        return Err("MCP control directory is not owned by the API UID/GID".to_string());
    }
    let mode = st.st_mode & 0o777;
    if mode != 0o700 {
        return Err(format!(
            "MCP control directory must have mode 0700 (found 0{mode:o})"
        ));
    }
    Ok((st.st_dev, st.st_ino))
}

#[cfg(unix)]
fn verify_and_unlink_stale_socket_at(
    dir_fd: std::os::fd::RawFd,
    c_file_name: &std::ffi::CStr,
) -> Result<(), String> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::fstatat(dir_fd, c_file_name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ENOENT) {
            return Ok(());
        }
        return Err(format!("cannot inspect MCP control socket entry: {err}"));
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFSOCK {
        return Err("refusing to replace non-socket entry at MCP control socket path".to_string());
    }
    if unsafe { libc::unlinkat(dir_fd, c_file_name.as_ptr(), 0) } != 0 {
        return Err(format!(
            "failed removing stale MCP control socket: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn verify_bound_socket_at(
    dir: &VerifiedSocketDir,
    parent: &Path,
    c_file_name: &std::ffi::CStr,
) -> Result<(), String> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;

    let (dev_now, ino_now) = verify_dir_fd_stat(dir.fd.as_raw_fd())?;
    let parent_meta = fs::symlink_metadata(parent)
        .map_err(|e| format!("cannot re-verify MCP control directory: {e}"))?;
    if dev_now != dir.dev
        || ino_now != dir.ino
        || parent_meta.dev() != dir.dev
        || parent_meta.ino() != dir.ino
    {
        return Err("MCP control directory changed during socket bind".to_string());
    }

    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatat(dir.fd.as_raw_fd(), c_file_name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(format!(
            "cannot fstatat bound MCP control socket: {}",
            std::io::Error::last_os_error()
        ));
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFSOCK {
        return Err("bound MCP control entry is not a Unix socket".to_string());
    }
    let expected_uid = unsafe { libc::geteuid() };
    let expected_gid = unsafe { libc::getegid() };
    if st.st_uid != expected_uid || st.st_gid != expected_gid {
        return Err("bound MCP control socket has wrong owner".to_string());
    }
    let mode = st.st_mode & 0o777;
    if mode != 0o600 {
        return Err(format!(
            "bound MCP control socket must have mode 0600 (found 0{mode:o})"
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
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    validate_socket_path(&config.socket_path)?;
    let parent = config
        .socket_path
        .parent()
        .ok_or_else(|| "control socket path has no parent".to_string())?;
    let file_name = config
        .socket_path
        .file_name()
        .ok_or_else(|| "control socket path has no file name".to_string())?;
    let c_file_name = CString::new(file_name.as_bytes())
        .map_err(|_| "control socket file name contains NUL".to_string())?;

    // Hold verified O_DIRECTORY | O_NOFOLLOW fd across unlink, bind, chmod, and post-check (R04).
    let verified_dir = open_and_verify_private_socket_dir(parent)?;
    verify_and_unlink_stale_socket_at(verified_dir.fd.as_raw_fd(), &c_file_name)?;

    let listener = tokio::net::UnixListener::bind(&config.socket_path)
        .map_err(|e| format!("failed binding MCP control socket: {e}"))?;
    if let Err(e) = fs::set_permissions(&config.socket_path, fs::Permissions::from_mode(0o600)) {
        drop(listener);
        remove_socket_if_socket(&config.socket_path);
        return Err(format!("failed setting 0600 on MCP control socket: {e}"));
    }
    if let Err(e) = verify_bound_socket_at(&verified_dir, parent, &c_file_name) {
        drop(listener);
        remove_socket_if_socket(&config.socket_path);
        return Err(e);
    }
    drop(verified_dir);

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
    // ONE unified deadline covering peer check + read + dispatch + write (R04).
    let deadline = tokio::time::Instant::now() + IO_TIMEOUT;
    let req_id = format!("ctl-{}", uuid::Uuid::new_v4());

    if let Err(reason) = verify_peer_credentials(&stream, allow_self_pid) {
        let reply = error_json("unauthorized", "control peer verification failed");
        let delivered = write_bounded_line_until(&mut stream, reply.as_str(), deadline)
            .await
            .is_ok();
        let outcome = if delivered {
            reason
        } else {
            "error_response_delivery_failed"
        };
        audit.record(
            &req_id,
            None,
            "control.peer",
            DEFAULT_POLICY_REVISION,
            outcome,
            None,
            started.elapsed().as_millis() as u64,
            reply.len() as u64,
        );
        return;
    }

    let line = match read_bounded_line_until(&mut stream, deadline).await {
        Ok(line) => line,
        Err(code) => {
            let reply = error_json(code, "malformed, unterminated, timed-out, or oversized control request");
            let delivered = write_bounded_line_until(&mut stream, reply.as_str(), deadline)
                .await
                .is_ok();
            let outcome = if delivered {
                code
            } else {
                "error_response_delivery_failed"
            };
            audit.record(
                &req_id,
                None,
                "control.read",
                DEFAULT_POLICY_REVISION,
                outcome,
                None,
                started.elapsed().as_millis() as u64,
                reply.len() as u64,
            );
            return;
        }
    };

    let envelope: AuthEnvelope = match serde_json::from_str(line.as_str()) {
        Ok(env) => env,
        Err(_) => {
            let reply = error_json("invalid_request", "invalid control request schema");
            let delivered = write_bounded_line_until(&mut stream, reply.as_str(), deadline)
                .await
                .is_ok();
            audit.record(
                &req_id,
                None,
                "control.parse",
                DEFAULT_POLICY_REVISION,
                if delivered {
                    "invalid_request"
                } else {
                    "error_response_delivery_failed"
                },
                None,
                started.elapsed().as_millis() as u64,
                reply.len() as u64,
            );
            return;
        }
    };

    if envelope.v != PROTOCOL_VERSION {
        let reply = error_json("invalid_request", "unsupported control protocol version");
        let delivered = write_bounded_line_until(&mut stream, reply.as_str(), deadline)
            .await
            .is_ok();
        audit.record(
            &req_id,
            None,
            "control.version",
            DEFAULT_POLICY_REVISION,
            if delivered {
                "invalid_request"
            } else {
                "error_response_delivery_failed"
            },
            None,
            started.elapsed().as_millis() as u64,
            reply.len() as u64,
        );
        return;
    }

    if !verify_control_token(envelope.control_token.as_str(), &expected_token_sha256) {
        let reply = error_json("unauthorized", "control authentication failed");
        let delivered = write_bounded_line_until(&mut stream, reply.as_str(), deadline)
            .await
            .is_ok();
        audit.record(
            &req_id,
            None,
            "control.auth",
            DEFAULT_POLICY_REVISION,
            if delivered {
                "unauthorized"
            } else {
                "error_response_delivery_failed"
            },
            None,
            started.elapsed().as_millis() as u64,
            reply.len() as u64,
        );
        return;
    }
    drop(envelope);

    let parsed: RawControlRequest = match serde_json::from_str(line.as_str()) {
        Ok(req) => req,
        Err(_) => {
            let reply = error_json("invalid_request", "invalid control operation payload");
            let delivered = write_bounded_line_until(&mut stream, reply.as_str(), deadline)
                .await
                .is_ok();
            audit.record(
                &req_id,
                None,
                "control.parse",
                DEFAULT_POLICY_REVISION,
                if delivered {
                    "invalid_request"
                } else {
                    "error_response_delivery_failed"
                },
                None,
                started.elapsed().as_millis() as u64,
                reply.len() as u64,
            );
            return;
        }
    };
    // Wipe raw request line containing `control_token` immediately after parsing.
    drop(line);

    let dispatched =
        tokio::time::timeout_at(deadline, dispatch_control_op(&state, &grants, parsed)).await;
    let (action_name, outcome, grant_id, scope_material, reply) = match dispatched {
        Ok(result) => result,
        Err(_) => (
            "control.dispatch",
            "timeout",
            None,
            None,
            error_json("invalid_request", "control request timed out"),
        ),
    };

    let reply_bytes = reply.len() as u64;
    let delivered = write_bounded_line_until(&mut stream, reply.as_str(), deadline)
        .await
        .is_ok();
    // Volatile-zeroize response buffer (which may carry one-shot `bearer_token`).
    drop(reply);

    let final_outcome = classify_audit_delivery_outcome(action_name, outcome, delivered);

    audit.record(
        &req_id,
        grant_id.as_deref(),
        action_name,
        DEFAULT_POLICY_REVISION,
        final_outcome,
        scope_material.as_deref(),
        started.elapsed().as_millis() as u64,
        reply_bytes,
    );
}

pub(crate) fn classify_audit_delivery_outcome(
    action_name: &str,
    outcome: &'static str,
    delivered: bool,
) -> &'static str {
    if delivered {
        outcome
    } else if action_name == "control.issue" && outcome == "ok" {
        "issue_accepted_delivery_failed"
    } else if outcome == "ok" {
        "ok_response_delivery_failed"
    } else {
        "error_response_delivery_failed"
    }
}

#[cfg(unix)]
async fn read_bounded_line_until(
    stream: &mut tokio::net::UnixStream,
    deadline: tokio::time::Instant,
) -> Result<ZeroizingString, &'static str> {
    let mut reader = BufReader::new(stream);
    let mut buf = ZeroizingBytes::with_capacity(512);
    let mut found_newline = false;
    let read_res = tokio::time::timeout_at(deadline, async {
        loop {
            let chunk = reader.fill_buf().await.map_err(|_| "invalid_request")?;
            if chunk.is_empty() {
                // Reject EOF without a terminating '\n' (R04).
                return Err("invalid_request");
            }
            if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
                if buf.0.len() + pos > MAX_REQUEST_BYTES {
                    return Err("invalid_request");
                }
                buf.0.extend_from_slice(&chunk[..pos]);
                reader.consume(pos + 1);
                found_newline = true;
                break;
            }
            if buf.0.len() + chunk.len() > MAX_REQUEST_BYTES {
                return Err("invalid_request");
            }
            let len = chunk.len();
            buf.0.extend_from_slice(chunk);
            reader.consume(len);
        }
        Ok::<(), &'static str>(())
    })
    .await;

    match read_res {
        Ok(Ok(())) => {}
        Ok(Err(code)) => return Err(code),
        Err(_) => return Err("timeout"),
    }
    if !found_newline || buf.0.is_empty() {
        return Err("invalid_request");
    }
    buf.into_zeroizing_string().map_err(|_| "invalid_request")
}

#[cfg(unix)]
async fn write_bounded_line_until(
    stream: &mut tokio::net::UnixStream,
    payload: &str,
    deadline: tokio::time::Instant,
) -> Result<(), ()> {
    if payload.len() + 1 > MAX_RESPONSE_BYTES {
        let fallback = error_json("invalid_request", "control response exceeded size bound");
        let _ = tokio::time::timeout_at(deadline, async {
            stream.write_all(fallback.as_str().as_bytes()).await?;
            stream.write_all(b"\n").await?;
            stream.flush().await
        })
        .await;
        return Err(());
    }
    tokio::time::timeout_at(deadline, async {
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

fn error_json(code: &'static str, message: impl Into<String>) -> ZeroizingString {
    let raw = serde_json::to_string(&ErrorResponse {
        ok: false,
        code,
        message: message.into(),
    })
    .unwrap_or_else(|_| {
        r#"{"ok":false,"code":"invalid_request","message":"serialization error"}"#.to_string()
    });
    ZeroizingString::new(raw)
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LiveSessionIdentity {
    pub context_id: u64,
    pub pin: SessionPin,
    pub session_status: String,
    pub run_id: Option<String>,
}

/// Resolve an explicit live session by `session_id` (NEVER falling back to
/// `current` or `bound_session`) and re-verify registry presence, `context_id`,
/// `closed_tx`, and atomic `epoch_counter` AFTER awaiting the read lock (R02).
pub(crate) async fn resolve_exact_live_session(
    state: &AppState,
    session_id: &str,
) -> Option<LiveSessionIdentity> {
    resolve_exact_live_session_inner(
        state,
        session_id,
        #[cfg(test)]
        None,
    )
    .await
}

#[cfg(test)]
pub(crate) async fn resolve_exact_live_session_with_barrier(
    state: &AppState,
    session_id: &str,
    entered: Arc<tokio::sync::Barrier>,
    release: Arc<tokio::sync::Barrier>,
) -> Option<LiveSessionIdentity> {
    resolve_exact_live_session_inner(state, session_id, Some((entered, release))).await
}

async fn resolve_exact_live_session_inner(
    state: &AppState,
    session_id: &str,
    #[cfg(test)] mid_await_barrier: Option<(Arc<tokio::sync::Barrier>, Arc<tokio::sync::Barrier>)>,
) -> Option<LiveSessionIdentity> {
    if session_id.trim().is_empty() {
        return None;
    }
    // Strictly look up the explicitly requested session in live_sessions;
    // NEVER fall back to `current` or `bound_session`.
    let ctx = state.get_live_session(session_id)?;
    if *ctx.closed_tx.borrow() {
        return None;
    }

    #[cfg(test)]
    if let Some((entered, release)) = mid_await_barrier {
        entered.wait().await;
        release.wait().await;
    }

    let guard = ctx.current_live_state.read().await;
    // Post-await re-verification matching P04 `context.rs` (R02): confirm this
    // exact context is still registered, open, and owns the snapshot.
    let still_registered = state
        .get_live_session(session_id)
        .is_some_and(|live| live.context_id == ctx.context_id);
    if !still_registered || *ctx.closed_tx.borrow() {
        return None;
    }
    let snapshot = guard.as_ref()?;
    if snapshot.session.session_id != session_id {
        return None;
    }
    // Read `epoch_counter` atomically inside the same snapshot read lock.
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
) -> (
    &'static str,
    &'static str,
    Option<String>,
    Option<String>,
    ZeroizingString,
) {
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
            let preview_id = match grants.store_preview(
                live.context_id,
                live.pin.clone(),
                principal.clone(),
                ttl,
                ordered_perms.clone(),
                now,
            ) {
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
            .map(ZeroizingString::new)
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
            // Consume and enforce preview bindings (R01): when `preview_id` is
            // supplied, `principal_id`, `ttl_seconds`, and `permissions` MUST
            // either be omitted (inheriting the approved preview) or match the
            // approved preview identically — preventing escalation to wider
            // defaults. Direct preview-less issuance requires explicit
            // `principal_id` and all three live session pins.
            let (principal, perm_set, ttl, consumed_preview) = if let Some(ref pid) = preview_id {
                let Some(preview) = grants.consume_preview(pid, now) else {
                    return (
                        "control.issue",
                        "preview_invalid",
                        None,
                        None,
                        error_json("preview_invalid", "preview_id is invalid or expired"),
                    );
                };
                let resolved_principal = match principal_id {
                    Some(raw) => match PrincipalId::parse(raw) {
                        Ok(parsed) if parsed == preview.principal_id => parsed,
                        Ok(_) => {
                            return (
                                "control.issue",
                                "preview_mismatch",
                                None,
                                None,
                                error_json(
                                    "preview_mismatch",
                                    "principal_id does not match approved preview",
                                ),
                            );
                        }
                        Err(_) => {
                            return (
                                "control.issue",
                                "invalid_request",
                                None,
                                None,
                                error_json("invalid_request", "invalid principal_id"),
                            );
                        }
                    },
                    None => preview.principal_id.clone(),
                };
                let resolved_ttl = match ttl_seconds {
                    Some(req_ttl) => {
                        if !(MIN_GRANT_TTL_SECONDS..=MAX_GRANT_TTL_SECONDS).contains(&req_ttl) {
                            return (
                                "control.issue",
                                "invalid_request",
                                None,
                                None,
                                error_json(
                                    "invalid_request",
                                    format!(
                                        "ttl_seconds must be in {MIN_GRANT_TTL_SECONDS}..={MAX_GRANT_TTL_SECONDS}"
                                    ),
                                ),
                            );
                        }
                        if req_ttl != preview.ttl_seconds {
                            return (
                                "control.issue",
                                "preview_mismatch",
                                None,
                                None,
                                error_json(
                                    "preview_mismatch",
                                    "ttl_seconds does not match approved preview",
                                ),
                            );
                        }
                        req_ttl
                    }
                    None => preview.ttl_seconds,
                };
                let resolved_perm_set: BTreeSet<ObserverPermission> = match permissions {
                    Some(req_perms) => {
                        let (set, ordered, _) = match resolve_permissions_and_ttl(
                            Some(req_perms),
                            Some(resolved_ttl),
                        ) {
                            Ok(v) => v,
                            Err((code, msg)) => {
                                return ("control.issue", code, None, None, error_json(code, msg));
                            }
                        };
                        if ordered != preview.permissions {
                            return (
                                "control.issue",
                                "preview_mismatch",
                                None,
                                None,
                                error_json(
                                    "preview_mismatch",
                                    "permissions do not match approved preview",
                                ),
                            );
                        }
                        set
                    }
                    None => preview.permissions.iter().copied().collect(),
                };
                (
                    resolved_principal,
                    resolved_perm_set,
                    resolved_ttl,
                    Some(preview),
                )
            } else {
                let Some(raw_principal) = principal_id else {
                    return (
                        "control.issue",
                        "invalid_request",
                        None,
                        None,
                        error_json(
                            "invalid_request",
                            "principal_id is required for direct issuance without preview_id",
                        ),
                    );
                };
                let Ok(parsed_principal) = PrincipalId::parse(raw_principal) else {
                    return (
                        "control.issue",
                        "invalid_request",
                        None,
                        None,
                        error_json("invalid_request", "invalid principal_id"),
                    );
                };
                let (perm_set, _, ttl) = match resolve_permissions_and_ttl(permissions, ttl_seconds)
                {
                    Ok(v) => v,
                    Err((code, msg)) => {
                        return ("control.issue", code, None, None, error_json(code, msg));
                    }
                };
                (parsed_principal, perm_set, ttl, None)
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
                    let token_str = issued.bearer_token.expose_str().unwrap_or_default();
                    let resp = serde_json::to_string(&IssueResponse {
                        ok: true,
                        grant: issued.metadata,
                        bearer_token: token_str,
                    })
                    .map(ZeroizingString::new)
                    .unwrap_or_else(|_| error_json("invalid_request", "serialization failed"));
                    // `issued` (and its `Secret` bearer_token) drops and volatile-zeroizes here.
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
            .map(ZeroizingString::new)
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
                        .map(ZeroizingString::new)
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
                .map(ZeroizingString::new)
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
