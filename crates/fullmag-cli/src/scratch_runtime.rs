use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::control_room::verified_loopback_http::{
    send_verified_api_request_with_client, VerifiedApiResponse, VerifiedLoopbackHttpClient,
    DEFAULT_MAX_API_RESPONSE_BYTES,
};

const POLL_INTERVAL: Duration = Duration::from_millis(250);
const COMMAND_SETTLE_GRACE: Duration = Duration::from_secs(2);
const API_INSTANCE_HEADER: &str = "x-fullmag-api-instance";
const MAX_BOOTSTRAP_ATTEMPTS: u8 = 3;
const MAX_BOOTSTRAP_ERROR_BYTES: usize = 4 * 1024;
const DEFAULT_MAX_CONCURRENT_WORKERS: usize = 4;
const SCRATCH_POLL_TIMEOUT: Duration = Duration::from_secs(2);
const SCRATCH_SYNC_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Clone, PartialEq, Eq)]
struct BootstrapOwner {
    session_id: String,
    session_scope: Option<String>,
    backend: String,
    scene_revision: Option<u64>,
    command_id: String,
}

#[derive(Default)]
struct BootstrapRetryState {
    owner: Option<BootstrapOwner>,
    failures: u8,
    terminal_error: Option<String>,
}

impl BootstrapRetryState {
    fn select_owner(&mut self, owner: BootstrapOwner) {
        if self.owner.as_ref() != Some(&owner) {
            *self = Self {
                owner: Some(owner),
                ..Self::default()
            };
        }
    }

    fn record_failure(&mut self, error: &anyhow::Error, retryable: bool) {
        self.failures = self.failures.saturating_add(1);
        if !retryable || self.failures >= MAX_BOOTSTRAP_ATTEMPTS {
            let mut reason = format!(
                "scratch runtime bootstrap failed after {} attempt(s): {error:#}",
                self.failures,
            );
            if reason.len() > MAX_BOOTSTRAP_ERROR_BYTES {
                let mut end = MAX_BOOTSTRAP_ERROR_BYTES;
                while !reason.is_char_boundary(end) {
                    end -= 1;
                }
                reason.truncate(end);
            }
            self.terminal_error = Some(reason);
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct GridSessionScope {
    api_instance_id: String,
    session_id: String,
    session_epoch: String,
    request_scope_epoch: String,
}

impl GridSessionScope {
    fn started_at_unix_ms(&self) -> anyhow::Result<u128> {
        let prefix = format!("{}@", self.session_id);
        let timestamp = self.session_epoch.strip_prefix(&prefix)
            .ok_or_else(|| anyhow::anyhow!("attached session epoch does not match its session ID"))?;
        let value = timestamp.parse::<u128>()?;
        anyhow::ensure!(value > 0 && value.to_string() == timestamp, "invalid attached session timestamp");
        Ok(value)
    }

    fn header_value(&self) -> String {
        crate::control_room::live_publisher_scope::ExpectedSessionScope {
            session_id: self.session_id.clone(),
            session_epoch: self.session_epoch.clone(),
            request_scope_epoch: self.request_scope_epoch.clone(),
        }
        .header()
    }
}

#[cfg(test)]
mod session_scope_tests {
    use super::GridSessionScope;

    #[test]
    fn attached_timestamp_requires_exact_session_and_canonical_positive_time() {
        let mut scope = GridSessionScope {
            api_instance_id: "api".into(), session_id: "session-a".into(),
            session_epoch: "session-a@1700000000000".into(), request_scope_epoch: "api:1".into(),
        };
        assert_eq!(scope.started_at_unix_ms().unwrap(), 1_700_000_000_000);
        for invalid in ["session-b@1700000000000", "session-a@0", "session-a@01",
                        "session-a@+1", "session-a@invalid"] {
            scope.session_epoch = invalid.into();
            assert!(scope.started_at_unix_ms().is_err(), "{invalid}");
        }
    }
}

struct GridCommandCustody {
    command_id: String,
    scope: GridSessionScope,
}

struct ScratchChildProof {
    pid: u32,
    command_id: String,
    command_kind: String,
    scope: GridSessionScope,
}

fn emit_scratch_child_proof(proof: &ScratchChildProof, state: &str, exit_code: Option<i32>, killed: bool) {
    let Ok(nonce) = std::env::var("FULLMAG_SCRATCH_PROOF_NONCE") else { return; };
    if !canonical_non_nil_uuid(&nonce) { return; }
    let value = serde_json::json!({
        "schema": "fullmag.development-browser-scratch-child.v1", "nonce": nonce,
        "state": state, "pid": proof.pid, "command_id": proof.command_id,
        "command_kind": proof.command_kind, "api_instance_id": proof.scope.api_instance_id,
        "session_id": proof.scope.session_id, "session_epoch": proof.scope.session_epoch,
        "request_scope_epoch": proof.scope.request_scope_epoch,
        "waited": state == "waited", "exit_code": exit_code, "kill_requested": killed,
    });
    use std::io::Write;
    let mut output = std::io::stdout().lock();
    let _ = writeln!(output, "{value}");
    let _ = output.flush();
}

enum CurrentSession {
    NoActive,
    Active {
        session_id: String,
        backend: String,
        scene_revision: Option<u64>,
        session_scope: Option<String>,
    },
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DiscoveredLiveSession {
    session_id: String,
    session_scope: Option<String>,
    current: bool,
}

enum DiscoveredSessions {
    Live(Vec<DiscoveredLiveSession>),
    Unavailable,
}

#[derive(Default)]
struct SessionWorkerState {
    attached_session: Option<String>,
    owner_session_scope: Option<String>,
    attached_backend: Option<String>,
    attached_scene_revision: Option<u64>,
    handled_command_id: Option<String>,
    settling_command: Option<(String, bool, Instant)>,
    pending_failure: Option<(String, String)>,
    child: Option<Child>,
    bootstrap_retry: BootstrapRetryState,
    grid_command: Option<GridCommandCustody>,
    child_proof: Option<ScratchChildProof>,
    // A lost synchronization response cannot prove that its writer stopped.
    // Retain ownership until explicit workspace recovery, without replaying it.
    synchronization_unknown: bool,
}

impl SessionWorkerState {
    fn is_idle(&self) -> bool {
        self.child.is_none()
            && self.handled_command_id.is_none()
            && self.settling_command.is_none()
            && self.pending_failure.is_none()
            && self.grid_command.is_none()
            && !self.synchronization_unknown
    }

    fn scope_differs(&self, observed_scope: Option<&str>) -> bool {
        let Some(observed) = observed_scope.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        if self
            .owner_session_scope
            .as_deref()
            .is_some_and(|active| active != observed)
        {
            return true;
        }
        if self
            .grid_command
            .as_ref()
            .is_some_and(|grid| grid.scope.header_value() != observed)
        {
            return true;
        }
        if self
            .bootstrap_retry
            .owner
            .as_ref()
            .and_then(|owner| owner.session_scope.as_deref())
            .is_some_and(|active| active != observed)
        {
            return true;
        }
        false
    }

    fn reset_and_terminate(&mut self) {
        terminate_child(&mut self.child, &mut self.child_proof);
        self.attached_session = None;
        self.owner_session_scope = None;
        self.attached_backend = None;
        self.attached_scene_revision = None;
        self.handled_command_id = None;
        self.settling_command = None;
        self.pending_failure = None;
        self.grid_command = None;
        self.bootstrap_retry = BootstrapRetryState::default();
        self.synchronization_unknown = false;
    }
}

pub(crate) fn spawn(
    api_port: u16,
    executable: PathBuf,
    ignored_session: Option<String>,
    expected_api_instance_id: String,
) -> ScratchRuntimeHandle {
    let api_endpoint = crate::control_room::try_api_endpoint()
        .filter(|endpoint| endpoint.port == api_port)
        .unwrap_or_else(|| crate::control_room::ApiEndpoint {
            scheme: "http".to_string(),
            host: "127.0.0.1".to_string(),
            port: api_port,
        });
    spawn_for_endpoint(
        api_endpoint,
        executable,
        ignored_session,
        expected_api_instance_id,
    )
}

pub(crate) fn spawn_for_endpoint(
    api_endpoint: crate::control_room::ApiEndpoint,
    executable: PathBuf,
    ignored_session: Option<String>,
    expected_api_instance_id: String,
) -> ScratchRuntimeHandle {
    let control = PauseControl::new();
    let worker = if canonical_non_nil_uuid(&expected_api_instance_id) {
        Some(
            spawn_supervised_thread(
                Arc::clone(&control),
                "fullmag-scratch-runtime-supervisor",
                move |worker_control| {
                    run(
                        worker_control,
                        api_endpoint,
                        executable,
                        ignored_session,
                        expected_api_instance_id,
                    )
                },
            )
            .expect("scratch runtime supervisor thread should spawn"),
        )
    } else {
        eprintln!("[fullmag] scratch runtime supervisor disabled: invalid API instance pin");
        control.publish_stopped();
        None
    };
    ScratchRuntimeHandle { control, worker }
}

pub(crate) struct ScratchRuntimeHandle {
    control: Arc<PauseControl>,
    worker: Option<JoinHandle<()>>,
}

impl ScratchRuntimeHandle {
    pub(crate) fn pause_if_idle(
        &self,
        timeout: Duration,
    ) -> anyhow::Result<ScratchRuntimePauseGuard> {
        self.control.begin_pause(timeout)?.wait_for_ack()
    }

    pub(crate) fn shutdown_paused(
        &mut self,
        mut guard: ScratchRuntimePauseGuard,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            Arc::ptr_eq(&self.control, &guard.control),
            "pause guard belongs to a different scratch runtime"
        );
        anyhow::ensure!(
            self.worker
                .as_ref()
                .is_some_and(|worker| worker.thread().id() != thread::current().id()),
            "scratch runtime worker is unavailable or cannot join itself"
        );

        {
            let mut state = self.control.lock_state();
            anyhow::ensure!(
                matches!(state.pause, PausePhase::Paused { token } if token == guard.token),
                "pause guard no longer owns the scratch runtime pause"
            );
            state.stopping = true;
            state.pause = PausePhase::None;
            guard.armed = false;
            self.control.changed.notify_all();
        }

        let worker = self
            .worker
            .take()
            .expect("worker presence was checked before shutdown");
        worker
            .join()
            .map_err(|_| anyhow::anyhow!("scratch runtime supervisor panicked during shutdown"))?;
        Ok(())
    }
}

impl Drop for ScratchRuntimeHandle {
    fn drop(&mut self) {
        self.control.request_stop();
        let Some(worker) = self.worker.take() else {
            return;
        };
        if worker.thread().id() != thread::current().id() {
            let _ = worker.join();
        }
    }
}

#[derive(Clone, Copy)]
enum PauseRefusal {
    Busy,
    TimedOut,
}

#[derive(Clone, Copy)]
enum PausePhase {
    None,
    Requested { token: u64, deadline: Instant },
    Paused { token: u64 },
    Refused { token: u64, reason: PauseRefusal },
}

struct PauseState {
    next_token: u64,
    pause: PausePhase,
    stopping: bool,
    stopped: bool,
}

struct PauseControl {
    state: Mutex<PauseState>,
    changed: Condvar,
}

impl PauseControl {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(PauseState {
                next_token: 1,
                pause: PausePhase::None,
                stopping: false,
                stopped: false,
            }),
            changed: Condvar::new(),
        })
    }

    fn lock_state(&self) -> MutexGuard<'_, PauseState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn begin_pause(self: &Arc<Self>, timeout: Duration) -> anyhow::Result<PauseRequestTicket> {
        let now = Instant::now();
        let deadline = now
            .checked_add(timeout)
            .ok_or_else(|| anyhow::anyhow!("scratch runtime pause timeout is too large"))?;
        let token = {
            let mut state = self.lock_state();
            anyhow::ensure!(
                !state.stopping && !state.stopped,
                "scratch runtime supervisor is stopped"
            );
            anyhow::ensure!(
                matches!(state.pause, PausePhase::None),
                "scratch runtime already has a pause request or guard"
            );
            let token = state.next_token;
            state.next_token = state
                .next_token
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("scratch runtime pause token space exhausted"))?;
            state.pause = PausePhase::Requested { token, deadline };
            token
        };
        self.changed.notify_all();
        Ok(PauseRequestTicket {
            control: Arc::clone(self),
            token,
            deadline,
            armed: true,
        })
    }

    fn wait_before_iteration(&self, idle: bool) -> bool {
        let mut state = self.lock_state();
        loop {
            if state.stopping || state.stopped {
                return false;
            }
            match state.pause {
                PausePhase::Requested { token, deadline } => {
                    let reason = if Instant::now() >= deadline {
                        Some(PauseRefusal::TimedOut)
                    } else if !idle {
                        Some(PauseRefusal::Busy)
                    } else {
                        state.pause = PausePhase::Paused { token };
                        self.changed.notify_all();
                        continue;
                    };
                    state.pause = PausePhase::Refused {
                        token,
                        reason: reason.expect("non-idle or expired request has a refusal reason"),
                    };
                    self.changed.notify_all();
                    return true;
                }
                PausePhase::Paused { token } => {
                    state = self
                        .changed
                        .wait(state)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if matches!(state.pause, PausePhase::Paused { token: active } if active == token)
                    {
                        continue;
                    }
                }
                PausePhase::None | PausePhase::Refused { .. } => return true,
            }
        }
    }

    fn wait_poll_interval(&self, interval: Duration) {
        let deadline = Instant::now().checked_add(interval);
        let Some(deadline) = deadline else {
            return;
        };
        let mut state = self.lock_state();
        while !state.stopping && !state.stopped && matches!(state.pause, PausePhase::None) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return;
            }
            let (next_state, result) = self
                .changed
                .wait_timeout(state, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = next_state;
            if result.timed_out() {
                return;
            }
        }
    }

    fn request_stop(&self) {
        let mut state = self.lock_state();
        state.stopping = true;
        state.pause = PausePhase::None;
        self.changed.notify_all();
    }

    fn is_stopping(&self) -> bool {
        let state = self.lock_state();
        state.stopping || state.stopped
    }

    fn publish_stopped(&self) {
        let mut state = self.lock_state();
        state.stopping = true;
        state.stopped = true;
        if !matches!(state.pause, PausePhase::Paused { .. }) {
            state.pause = PausePhase::None;
        }
        self.changed.notify_all();
    }

    fn cancel_pause(&self, token: u64) {
        let mut state = self.lock_state();
        let owns_phase = matches!(
            state.pause,
            PausePhase::Requested { token: active, .. }
                | PausePhase::Paused { token: active }
                | PausePhase::Refused { token: active, .. }
                if active == token
        );
        if owns_phase {
            state.pause = PausePhase::None;
            self.changed.notify_all();
        }
    }
}

struct PauseRequestTicket {
    control: Arc<PauseControl>,
    token: u64,
    deadline: Instant,
    armed: bool,
}

impl PauseRequestTicket {
    fn wait_for_ack(mut self) -> anyhow::Result<ScratchRuntimePauseGuard> {
        loop {
            let mut state = self.control.lock_state();
            if state.stopping || state.stopped {
                anyhow::bail!("scratch runtime supervisor stopped before acknowledging pause");
            }
            if matches!(state.pause, PausePhase::Paused { token } if token == self.token) {
                self.armed = false;
                return Ok(ScratchRuntimePauseGuard {
                    control: Arc::clone(&self.control),
                    token: self.token,
                    armed: true,
                });
            }
            match state.pause {
                PausePhase::Refused { token, reason } if token == self.token => {
                    state.pause = PausePhase::None;
                    self.control.changed.notify_all();
                    self.armed = false;
                    match reason {
                        PauseRefusal::Busy => anyhow::bail!(
                            "scratch runtime has active or pending work and cannot pause"
                        ),
                        PauseRefusal::TimedOut => {
                            anyhow::bail!("scratch runtime pause request timed out")
                        }
                    }
                }
                PausePhase::Requested { token, .. } if token == self.token => {
                    let remaining = self.deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        state.pause = PausePhase::None;
                        self.control.changed.notify_all();
                        self.armed = false;
                        anyhow::bail!("scratch runtime pause request timed out");
                    }
                    let (state, _) = self
                        .control
                        .changed
                        .wait_timeout(state, remaining)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    drop(state);
                }
                PausePhase::None
                | PausePhase::Requested { .. }
                | PausePhase::Paused { .. }
                | PausePhase::Refused { .. } => {
                    anyhow::bail!("scratch runtime pause request was revoked or replaced")
                }
            }
        }
    }
}

impl Drop for PauseRequestTicket {
    fn drop(&mut self) {
        if self.armed {
            self.control.cancel_pause(self.token);
        }
    }
}

pub(crate) struct ScratchRuntimePauseGuard {
    control: Arc<PauseControl>,
    token: u64,
    armed: bool,
}

impl Drop for ScratchRuntimePauseGuard {
    fn drop(&mut self) {
        if self.armed {
            self.control.cancel_pause(self.token);
            self.armed = false;
        }
    }
}

fn spawn_supervised_thread<F>(
    control: Arc<PauseControl>,
    thread_name: &str,
    worker: F,
) -> std::io::Result<JoinHandle<()>>
where
    F: FnOnce(Arc<PauseControl>) + Send + 'static,
{
    let thread_control = Arc::clone(&control);
    thread::Builder::new()
        .name(thread_name.to_string())
        .spawn(move || {
            let terminal_control = Arc::clone(&thread_control);
            let _ = catch_unwind(AssertUnwindSafe(|| worker(thread_control)));
            terminal_control.publish_stopped();
        })
}

fn canonical_non_nil_uuid(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok_and(|parsed| !parsed.is_nil() && parsed.to_string() == value)
}

fn max_concurrent_workers() -> usize {
    std::env::var("FULLMAG_SCRATCH_MAX_WORKERS")
        .ok()
        .and_then(|raw| raw.trim().parse::<usize>().ok())
        .filter(|limit| *limit > 0)
        .unwrap_or(DEFAULT_MAX_CONCURRENT_WORKERS)
}

fn session_api_url(api_base: &str, session_id: &str, suffix: &str) -> String {
    let encoded = crate::control_room::live_publisher_scope::encode_uri_component(session_id);
    format!(
        "{}/v2/sessions/{encoded}/{}",
        api_base.trim_end_matches('/'),
        suffix.trim_start_matches('/')
    )
}

fn session_scope_headers(session_scope: Option<&str>) -> Vec<(String, String)> {
    session_scope
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|scope| {
            vec![(
                crate::control_room::live_publisher_scope::HEADER_NAME.to_string(),
                scope.to_string(),
            )]
        })
        .unwrap_or_default()
}

fn scratch_send(
    client: &VerifiedLoopbackHttpClient,
    method: &str,
    url: &str,
    extra_headers: &[(String, String)],
    body: Option<&[u8]>,
    expected_api_instance_id: &str,
    timeout: Duration,
) -> anyhow::Result<VerifiedApiResponse> {
    anyhow::ensure!(
        canonical_non_nil_uuid(expected_api_instance_id),
        "invalid API instance pin"
    );
    send_verified_api_request_with_client(
        client,
        method,
        url,
        extra_headers,
        body,
        Some(expected_api_instance_id),
        timeout,
        DEFAULT_MAX_API_RESPONSE_BYTES,
    )
}

fn discover_live_sessions(
    client: &VerifiedLoopbackHttpClient,
    api_base: &str,
    expected_api_instance_id: &str,
    ignored_session: Option<&str>,
) -> DiscoveredSessions {
    let list_url = format!("{}/v2/sessions", api_base.trim_end_matches('/'));
    match scratch_send(
        client,
        "GET",
        &list_url,
        &[],
        None,
        expected_api_instance_id,
        SCRATCH_POLL_TIMEOUT,
    ) {
        Ok(response) if response.is_success() => {
            let Ok(body) = response.json::<Value>() else {
                return DiscoveredSessions::Unavailable;
            };
            let Some(entries) = body.get("sessions").and_then(Value::as_array) else {
                return DiscoveredSessions::Unavailable;
            };
            let mut seen = HashSet::new();
            let mut discovered = Vec::new();
            for entry in entries {
                let status = entry
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if status.eq_ignore_ascii_case("preview") {
                    continue;
                }
                let Some(session_id) = entry
                    .get("session_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                else {
                    continue;
                };
                if ignored_session == Some(session_id) {
                    continue;
                }
                if !seen.insert(session_id.to_string()) {
                    continue;
                }
                let session_scope = entry
                    .get("session_scope")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|scope| !scope.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        entry
                            .get("session_epoch")
                            .and_then(Value::as_str)
                            .zip(entry.get("request_scope_epoch").and_then(Value::as_str))
                            .filter(|(epoch, rse)| !epoch.is_empty() && !rse.is_empty())
                            .map(|(epoch, rse)| {
                                GridSessionScope {
                                    api_instance_id: expected_api_instance_id.to_string(),
                                    session_id: session_id.to_string(),
                                    session_epoch: epoch.to_string(),
                                    request_scope_epoch: rse.to_string(),
                                }
                                .header_value()
                            })
                    });
                let current = entry
                    .get("current")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                discovered.push(DiscoveredLiveSession {
                    session_id: session_id.to_string(),
                    session_scope,
                    current,
                });
            }
            DiscoveredSessions::Live(discovered)
        }
        // Fallback ONLY if GET /v2/sessions is absent on an older mock.
        Ok(response) if matches!(response.status, 404 | 405 | 501) => {
            let status_url = format!("{}/v2/sessions/current/status", api_base.trim_end_matches('/'));
            let Ok(status_resp) = scratch_send(
                client,
                "GET",
                &status_url,
                &[],
                None,
                expected_api_instance_id,
                SCRATCH_POLL_TIMEOUT,
            ) else {
                return DiscoveredSessions::Unavailable;
            };
            if status_resp.status == 404 {
                return DiscoveredSessions::Live(Vec::new());
            }
            if !status_resp.is_success() {
                return DiscoveredSessions::Unavailable;
            }
            let Ok(body) = status_resp.json::<Value>() else {
                return DiscoveredSessions::Unavailable;
            };
            let Some(session) = body.get("session") else {
                return DiscoveredSessions::Live(Vec::new());
            };
            let Some(session_id) = session
                .get("session_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
            else {
                return DiscoveredSessions::Live(Vec::new());
            };
            if ignored_session == Some(session_id) {
                return DiscoveredSessions::Live(Vec::new());
            }
            let session_scope = session
                .get("session_epoch")
                .and_then(Value::as_str)
                .zip(session.get("request_scope_epoch").and_then(Value::as_str))
                .filter(|(epoch, rse)| !epoch.is_empty() && !rse.is_empty())
                .map(|(epoch, rse)| {
                    GridSessionScope {
                        api_instance_id: expected_api_instance_id.to_string(),
                        session_id: session_id.to_string(),
                        session_epoch: epoch.to_string(),
                        request_scope_epoch: rse.to_string(),
                    }
                    .header_value()
                });
            DiscoveredSessions::Live(vec![DiscoveredLiveSession {
                session_id: session_id.to_string(),
                session_scope,
                current: true,
            }])
        }
        _ => DiscoveredSessions::Unavailable,
    }
}

fn run(
    control: Arc<PauseControl>,
    api_endpoint: crate::control_room::ApiEndpoint,
    executable: PathBuf,
    ignored_session: Option<String>,
    expected_api_instance_id: String,
) {
    if !canonical_non_nil_uuid(&expected_api_instance_id) {
        eprintln!("[fullmag] scratch runtime supervisor disabled: invalid API instance pin");
        return;
    }
    let client = VerifiedLoopbackHttpClient::new();
    let api_base = api_endpoint.base_url();
    let max_workers = max_concurrent_workers();
    let mut sessions: BTreeMap<String, SessionWorkerState> = BTreeMap::new();

    loop {
        let idle = sessions.values().all(SessionWorkerState::is_idle);
        if !control.wait_before_iteration(idle) {
            break;
        }

        // 1. Reap exited children across ALL tracked sessions.
        for slot in sessions.values_mut() {
            if let Some(active_child) = slot.child.as_mut() {
                match active_child.try_wait() {
                    Ok(Some(status)) => {
                        if let Some(proof) = slot.child_proof.take() {
                            emit_scratch_child_proof(&proof, "waited", status.code(), false);
                        }
                        eprintln!("[fullmag] scratch attached runtime exited with status {status}");
                        slot.child = None;
                        if let Some(command_id) = slot.handled_command_id.take() {
                            slot.settling_command = Some((
                                command_id,
                                status.success(),
                                Instant::now() + COMMAND_SETTLE_GRACE,
                            ));
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        eprintln!(
                            "[fullmag] scratch attached runtime status check failed: {error}"
                        );
                    }
                }
            }
        }

        // 2. Discover ALL live scratch sessions via GET /v2/sessions (falling back
        //    to /v2/sessions/current/status only on legacy mocks).
        let discovered = match discover_live_sessions(
            &client,
            &api_base,
            &expected_api_instance_id,
            ignored_session.as_deref(),
        ) {
            DiscoveredSessions::Live(list) => list,
            DiscoveredSessions::Unavailable => {
                control.wait_poll_interval(POLL_INTERVAL);
                continue;
            }
        };

        let live_ids: HashSet<&str> = discovered
            .iter()
            .map(|entry| entry.session_id.as_str())
            .collect();

        // Clean up tracked workers for sessions that are no longer live.
        let stale_ids: Vec<String> = sessions
            .keys()
            .filter(|id| !live_ids.contains(id.as_str()))
            .cloned()
            .collect();
        for stale_id in stale_ids {
            if let Some(mut slot) = sessions.remove(&stale_id) {
                slot.reset_and_terminate();
            }
        }

        // 3. Process EVERY live session using explicit /v2/sessions/{id}/... routes
        //    and its exact session_scope while enforcing per-session and global worker caps.
        for entry in discovered {
            let mut active_workers = sessions.values().filter(|s| s.child.is_some()).count();
            let slot = sessions.entry(entry.session_id.clone()).or_default();
            // Detect a delete + re-import generation/epoch change for the same
            // session_id BEFORE grid custody or sync-unknown gates so stale
            // workers are terminated immediately and retry state is reset.
            if slot.scope_differs(entry.session_scope.as_deref()) {
                let had_child = slot.child.is_some();
                slot.reset_and_terminate();
                if had_child {
                    active_workers = active_workers.saturating_sub(1);
                }
            }
            if slot.synchronization_unknown {
                continue;
            }

            if let Some(grid) = slot.grid_command.as_ref() {
                // Grid-only custody is independent of later scene edits. The child
                // never accepts a solver command and must finish with its own wait.
                if slot.child.is_some() {
                    continue;
                }
                let grid_scope_hdr = grid.scope.header_value();
                if grid_command_is_terminal(&client, &api_base, grid) == Some(true) {
                    slot.grid_command = None;
                    slot.settling_command = None;
                    slot.handled_command_id = None;
                    slot.attached_session = None;
                    slot.owner_session_scope = None;
                    slot.attached_backend = None;
                    slot.attached_scene_revision = None;
                } else {
                    if slot
                        .settling_command
                        .as_ref()
                        .is_some_and(|(_, _, deadline)| Instant::now() >= *deadline)
                        && current_grid_scope(
                            &client,
                            &api_base,
                            &expected_api_instance_id,
                            &grid.scope.session_id,
                            Some(&grid_scope_hdr),
                        )
                        .as_ref()
                            == Some(&grid.scope)
                    {
                        let _ = report_command_failure(
                            &client,
                            &api_base,
                            &expected_api_instance_id,
                            &grid.scope.session_id,
                            Some(&grid_scope_hdr),
                            &grid.command_id,
                            "grid-only attached runtime exited before an exact terminal receipt",
                        );
                    }
                    // Missing/foreign receipts remain unknown; do not acknowledge
                    // observer pause or attach another runtime for this session.
                    continue;
                }
            }

            let session = current_session(
                &client,
                &api_base,
                &expected_api_instance_id,
                &entry.session_id,
                entry.session_scope.as_deref(),
            );
            match session {
                CurrentSession::NoActive => {
                    slot.reset_and_terminate();
                }
                CurrentSession::Unavailable => {}
                CurrentSession::Active {
                    session_id,
                    backend,
                    scene_revision,
                    session_scope,
                } => {
                    let effective_scope = session_scope
                        .as_deref()
                        .or(entry.session_scope.as_deref());
                    let session_changed = slot
                        .attached_session
                        .as_deref()
                        .is_some_and(|active| active != session_id);
                    let scope_changed = slot.scope_differs(effective_scope);
                    let generation_changed = session_changed || scope_changed;
                    let backend_changed = matches!(backend.as_str(), "fdm" | "fem")
                        && slot
                            .attached_backend
                            .as_deref()
                            .is_some_and(|active| active != backend);
                    let scene_changed = slot
                        .attached_scene_revision
                        .zip(scene_revision)
                        .is_some_and(|(active, current)| active != current);
                    if generation_changed || backend_changed || scene_changed {
                        let had_child = slot.child.is_some();
                        if generation_changed {
                            slot.reset_and_terminate();
                        } else {
                            terminate_child(&mut slot.child, &mut slot.child_proof);
                            if let Some(command_id) = slot.handled_command_id.take() {
                                slot.pending_failure = Some((
                                    command_id,
                                    "scratch runtime ownership changed while a command was active"
                                        .to_string(),
                                ));
                            }
                            if let Some((command_id, _, _)) = slot.settling_command.take() {
                                slot.pending_failure = Some((
                                    command_id,
                                    "scratch runtime ownership changed before command acknowledgement"
                                        .to_string(),
                                ));
                            }
                            slot.attached_session = None;
                            slot.owner_session_scope = None;
                            slot.attached_backend = None;
                            slot.attached_scene_revision = None;
                        }
                        if had_child && slot.child.is_none() {
                            active_workers = active_workers.saturating_sub(1);
                        }
                    }

                    if let Some((command_id, exited_cleanly, deadline)) =
                        slot.settling_command.take()
                    {
                        let terminal = command_is_terminal(
                            &client,
                            &api_base,
                            &expected_api_instance_id,
                            &session_id,
                            effective_scope,
                            &command_id,
                        );
                        if terminal != Some(true) && Instant::now() < deadline {
                            slot.settling_command = Some((command_id, exited_cleanly, deadline));
                            continue;
                        }
                        if terminal != Some(true) {
                            let reason = if exited_cleanly {
                                "attached scratch runtime exited before command acknowledgement"
                                    .to_string()
                            } else {
                                "attached scratch runtime exited with a non-zero status before command acknowledgement"
                                    .to_string()
                            };
                            slot.pending_failure = Some((command_id, reason));
                        }
                    }

                    if let Some((command_id, error)) = slot.pending_failure.as_ref() {
                        if report_command_failure(
                            &client,
                            &api_base,
                            &expected_api_instance_id,
                            &session_id,
                            effective_scope,
                            command_id,
                            error,
                        ) {
                            slot.pending_failure = None;
                        } else {
                            continue;
                        }
                    }

                    if slot.child.is_none()
                        && active_workers < max_workers
                        && matches!(backend.as_str(), "fdm" | "fem")
                    {
                        if let Some((command_id, grid_refresh_only, command_kind)) = pending_compute_command(
                            &client,
                            &api_base,
                            &expected_api_instance_id,
                            &session_id,
                            effective_scope,
                        ) {
                            let owner = BootstrapOwner {
                                session_id: session_id.clone(),
                                session_scope: effective_scope.map(str::to_string),
                                backend: backend.clone(),
                                scene_revision,
                                command_id: command_id.clone(),
                            };
                            slot.bootstrap_retry.select_owner(owner.clone());
                            if let Some(error) = slot.bootstrap_retry.terminal_error.as_deref() {
                                if bootstrap_owner_is_current(
                                    &client,
                                    &api_base,
                                    &expected_api_instance_id,
                                    &owner,
                                    effective_scope,
                                ) && current_grid_scope(
                                    &client,
                                    &api_base,
                                    &expected_api_instance_id,
                                    &session_id,
                                    effective_scope,
                                )
                                .is_some_and(|scope| scope.session_id == owner.session_id)
                                {
                                    if report_command_failure(
                                        &client,
                                        &api_base,
                                        &expected_api_instance_id,
                                        &session_id,
                                        effective_scope,
                                        &command_id,
                                        error,
                                    ) {
                                        slot.bootstrap_retry = BootstrapRetryState::default();
                                    }
                                }
                                continue;
                            }
                            let proof_scope = current_grid_scope(
                                &client,
                                &api_base,
                                &expected_api_instance_id,
                                &session_id,
                                effective_scope,
                            )
                            .filter(|scope| scope.session_id == session_id);
                            let Some(attached_scope) = proof_scope.as_ref() else {
                                continue;
                            };
                            let pinned_scope_header = attached_scope.header_value();
                            let grid_scope = if grid_refresh_only {
                                Some(attached_scope.clone())
                            } else {
                                None
                            };
                            if current_session_matches(
                                &client,
                                &api_base,
                                &expected_api_instance_id,
                                &session_id,
                                Some(&pinned_scope_header),
                                &backend,
                                scene_revision,
                            ) && pending_compute_command(
                                &client,
                                &api_base,
                                &expected_api_instance_id,
                                &session_id,
                                Some(&pinned_scope_header),
                            )
                            .as_ref()
                            .map(|(id, _, _)| id.as_str())
                                == Some(command_id.as_str())
                            {
                                match render_current_scene(
                                    &client,
                                    &api_base,
                                    &expected_api_instance_id,
                                    &session_id,
                                    Some(&pinned_scope_header),
                                ) {
                                    Ok((script_path, publisher_scope)) => {
                                        if current_session_matches(
                                            &client,
                                            &api_base,
                                            &expected_api_instance_id,
                                            &session_id,
                                            Some(&pinned_scope_header),
                                            &backend,
                                            scene_revision,
                                        ) && pending_compute_command(
                                            &client,
                                            &api_base,
                                            &expected_api_instance_id,
                                            &session_id,
                                            Some(&pinned_scope_header),
                                        )
                                        .as_ref()
                                        .map(|(id, _, _)| id.as_str())
                                            == Some(command_id.as_str())
                                            && current_grid_scope(
                                                &client,
                                                &api_base,
                                                &expected_api_instance_id,
                                                &session_id,
                                                Some(&pinned_scope_header),
                                            )
                                            .as_ref()
                                                == Some(attached_scope)
                                        {
                                            match spawn_attached_runtime(
                                                &executable,
                                                &api_endpoint,
                                                &session_id,
                                                &backend,
                                                &script_path,
                                                &publisher_scope,
                                                grid_refresh_only.then_some(command_id.as_str()),
                                                attached_scope,
                                            ) {
                                                Ok(next_child) => {
                                                    slot.child_proof =
                                                        proof_scope.map(|scope| ScratchChildProof {
                                                            pid: next_child.id(),
                                                            command_id: command_id.clone(),
                                                            command_kind,
                                                            scope,
                                                        });
                                                    if let Some(proof) = slot.child_proof.as_ref() {
                                                        emit_scratch_child_proof(
                                                            proof, "started", None, false,
                                                        );
                                                    }
                                                    eprintln!(
                                                        "[fullmag] attached scratch runtime started for {backend} session {session_id} command {command_id}"
                                                    );
                                                    slot.attached_session = Some(session_id);
                                                    slot.owner_session_scope =
                                                        Some(pinned_scope_header);
                                                    slot.attached_backend = Some(backend);
                                                    slot.attached_scene_revision = scene_revision;
                                                    slot.grid_command = grid_scope.map(|scope| {
                                                        GridCommandCustody {
                                                            command_id: command_id.clone(),
                                                            scope,
                                                        }
                                                    });
                                                    slot.handled_command_id = Some(command_id);
                                                    slot.child = Some(next_child);
                                                    slot.bootstrap_retry =
                                                        BootstrapRetryState::default();
                                                }
                                                Err(error) => {
                                                    eprintln!("[fullmag] failed to start attached scratch runtime: {error:#}");
                                                    slot.bootstrap_retry
                                                        .record_failure(&error, false);
                                                }
                                            }
                                        } else {
                                            eprintln!(
                                                "[fullmag] scratch session changed during model sync; refusing to start stale runtime"
                                            );
                                        }
                                    }
                                    Err(error) => {
                                        if error.is_unknown() {
                                            slot.owner_session_scope = Some(pinned_scope_header);
                                            slot.synchronization_unknown = true;
                                            eprintln!("[fullmag] model synchronization outcome is unknown for session {session_id}; automatic replay and runtime attachment are fenced until workspace recovery: {error}");
                                            continue;
                                        }
                                        eprintln!(
                                            "[fullmag] scratch runtime bootstrap sync failed: {error:#}"
                                        );
                                        let retryable = matches!(
                                            error,
                                            SceneSynchronizationError::Rejected(429)
                                        );
                                        slot.bootstrap_retry
                                            .record_failure(&anyhow::anyhow!("{error}"), retryable);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        control.wait_poll_interval(POLL_INTERVAL);
    }

    for slot in sessions.values_mut() {
        terminate_child(&mut slot.child, &mut slot.child_proof);
    }
}

fn current_session(
    client: &VerifiedLoopbackHttpClient,
    api_base: &str,
    expected_api_instance_id: &str,
    target_session_id: &str,
    session_scope: Option<&str>,
) -> CurrentSession {
    let status_url = session_api_url(api_base, target_session_id, "status");
    let headers = session_scope_headers(session_scope);
    let status_response = match scratch_send(
        client,
        "GET",
        &status_url,
        &headers,
        None,
        expected_api_instance_id,
        SCRATCH_POLL_TIMEOUT,
    ) {
        Ok(response) => response,
        Err(_) => return CurrentSession::Unavailable,
    };
    if status_response.status == 404 {
        return CurrentSession::NoActive;
    }
    if !status_response.is_success() {
        return CurrentSession::Unavailable;
    }
    let Ok(status) = status_response.json::<Value>() else {
        return CurrentSession::Unavailable;
    };
    let Some(session_obj) = status.get("session") else {
        return CurrentSession::NoActive;
    };
    let Some(session_id) = session_obj
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|id| *id == target_session_id)
    else {
        return CurrentSession::NoActive;
    };
    let resolved_scope = session_obj
        .get("session_epoch")
        .and_then(Value::as_str)
        .zip(session_obj.get("request_scope_epoch").and_then(Value::as_str))
        .filter(|(epoch, rse)| !epoch.is_empty() && !rse.is_empty())
        .map(|(epoch, rse)| {
            GridSessionScope {
                api_instance_id: expected_api_instance_id.to_string(),
                session_id: session_id.to_string(),
                session_epoch: epoch.to_string(),
                request_scope_epoch: rse.to_string(),
            }
            .header_value()
        })
        .or_else(|| {
            session_obj
                .get("session_scope")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .or_else(|| session_scope.map(str::to_string));

    let scene_url = session_api_url(api_base, session_id, "model/scene");
    let scene_headers = session_scope_headers(resolved_scope.as_deref());
    let scene_response = match scratch_send(
        client,
        "GET",
        &scene_url,
        &scene_headers,
        None,
        expected_api_instance_id,
        SCRATCH_POLL_TIMEOUT,
    ) {
        Ok(response) => response,
        Err(_) => {
            return CurrentSession::Active {
                session_id: session_id.to_string(),
                backend: "unknown".to_string(),
                scene_revision: None,
                session_scope: resolved_scope,
            }
        }
    };
    let (backend, scene_revision) = if scene_response.is_success() {
        match scene_response.json::<Value>() {
            Ok(scene) => {
                let backend = scene
                    .get("study")
                    .and_then(|study| study.get("requested_backend"))
                    .and_then(Value::as_str)
                    .and_then(normalize_backend)
                    .or_else(|| {
                        scene
                            .get("study")
                            .and_then(|study| study.get("backend"))
                            .and_then(Value::as_str)
                            .and_then(normalize_backend)
                    })
                    .unwrap_or_else(|| "unknown".to_string());
                let scene_revision = scene
                    .get("revision")
                    .or_else(|| scene.get("scene_revision"))
                    .and_then(Value::as_u64);
                (backend, scene_revision)
            }
            Err(_) => ("unknown".to_string(), None),
        }
    } else {
        ("unknown".to_string(), None)
    };
    CurrentSession::Active {
        session_id: session_id.to_string(),
        backend,
        scene_revision,
        session_scope: resolved_scope,
    }
}

fn current_session_matches(
    client: &VerifiedLoopbackHttpClient,
    api_base: &str,
    expected_api_instance_id: &str,
    expected_session_id: &str,
    session_scope: Option<&str>,
    expected_backend: &str,
    expected_scene_revision: Option<u64>,
) -> bool {
    matches!(
        current_session(
            client,
            api_base,
            expected_api_instance_id,
            expected_session_id,
            session_scope,
        ),
        CurrentSession::Active {
            session_id,
            backend,
            scene_revision,
            session_scope: active_scope,
        } if session_id == expected_session_id
            && backend == expected_backend
            && scene_revision == expected_scene_revision
            && (session_scope.is_none() || active_scope.as_deref() == session_scope)
    )
}

fn report_command_failure(
    client: &VerifiedLoopbackHttpClient,
    api_base: &str,
    expected_api_instance_id: &str,
    session_id: &str,
    session_scope: Option<&str>,
    command_id: &str,
    error: &str,
) -> bool {
    let encoded_cmd = crate::control_room::live_publisher_scope::encode_uri_component(command_id);
    let url = session_api_url(
        api_base,
        session_id,
        &format!("simulation/commands/{encoded_cmd}/failure"),
    );
    let mut headers = session_scope_headers(session_scope);
    headers.push(("Content-Type".to_string(), "application/json".to_string()));
    let Ok(body) = serde_json::to_vec(&serde_json::json!({"error": error})) else {
        return false;
    };
    scratch_send(
        client,
        "POST",
        &url,
        &headers,
        Some(&body),
        expected_api_instance_id,
        SCRATCH_POLL_TIMEOUT,
    )
    .is_ok_and(|response| response.is_success())
}

fn command_is_terminal(
    client: &VerifiedLoopbackHttpClient,
    api_base: &str,
    expected_api_instance_id: &str,
    session_id: &str,
    session_scope: Option<&str>,
    command_id: &str,
) -> Option<bool> {
    let encoded_cmd = crate::control_room::live_publisher_scope::encode_uri_component(command_id);
    let url = session_api_url(
        api_base,
        session_id,
        &format!("simulation/commands/{encoded_cmd}"),
    );
    let headers = session_scope_headers(session_scope);
    let response = scratch_send(
        client,
        "GET",
        &url,
        &headers,
        None,
        expected_api_instance_id,
        SCRATCH_POLL_TIMEOUT,
    )
    .ok()?;
    if response.status == 404 {
        return Some(true);
    }
    if !response.is_success() {
        return None;
    }
    let body = response.json::<Value>().ok()?;
    Some(matches!(
        body.get("status").and_then(Value::as_str),
        Some("completed" | "failed" | "rejected")
    ))
}

fn normalize_backend(value: &str) -> Option<String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "fdm" | "cpu-fdm" | "fdm_cpu_reference" => Some("fdm".to_string()),
        "fem" | "cpu-fem" | "fem_cpu" => Some("fem".to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod bootstrap_tests {
    use super::*;

    fn owner() -> BootstrapOwner {
        BootstrapOwner {
            session_id: "session-A".to_string(),
            session_scope: Some("session-A|session-A@1700000000001|api:1".to_string()),
            backend: "fdm".to_string(),
            scene_revision: Some(7),
            command_id: "command-A".to_string(),
        }
    }

    #[test]
    fn transient_budget_is_retained_across_polls_and_terminal_ack_retries() {
        let mut retry = BootstrapRetryState::default();
        for attempt in 1..=MAX_BOOTSTRAP_ATTEMPTS {
            retry.select_owner(owner());
            retry.record_failure(&anyhow::anyhow!("timeout"), true);
            assert_eq!(retry.failures, attempt);
            assert_eq!(
                retry.terminal_error.is_some(),
                attempt == MAX_BOOTSTRAP_ATTEMPTS
            );
        }
        let reason = retry.terminal_error.clone();
        retry.select_owner(owner());
        assert_eq!(retry.failures, MAX_BOOTSTRAP_ATTEMPTS);
        assert_eq!(retry.terminal_error, reason);
    }

    #[test]
    fn deterministic_failure_is_terminal_and_reason_is_utf8_bounded() {
        let mut retry = BootstrapRetryState::default();
        retry.select_owner(owner());
        retry.record_failure(&anyhow::anyhow!("{}", "ł".repeat(5000)), false);
        assert_eq!(retry.failures, 1);
        assert!(retry.terminal_error.as_ref().unwrap().len() <= MAX_BOOTSTRAP_ERROR_BYTES);
    }

    #[test]
    fn each_ownership_dimension_starts_a_new_budget() {
        let mut variants = Vec::new();
        let mut session = owner();
        session.session_id = "session-B".to_string();
        variants.push(session);
        let mut scope = owner();
        scope.session_scope = Some("session-A|session-A@1700000000002|api:2".to_string());
        variants.push(scope);
        let mut backend = owner();
        backend.backend = "fem".to_string();
        variants.push(backend);
        let mut scene = owner();
        scene.scene_revision = Some(8);
        variants.push(scene);
        let mut command = owner();
        command.command_id = "command-B".to_string();
        variants.push(command);
        for changed in variants {
            let mut retry = BootstrapRetryState::default();
            retry.select_owner(owner());
            retry.record_failure(&anyhow::anyhow!("failed"), false);
            retry.select_owner(changed);
            assert_eq!(retry.failures, 0);
            assert!(retry.terminal_error.is_none());
        }
    }
}

fn current_grid_scope(
    client: &VerifiedLoopbackHttpClient,
    api_base: &str,
    expected_api_instance_id: &str,
    session_id: &str,
    session_scope: Option<&str>,
) -> Option<GridSessionScope> {
    let url = session_api_url(api_base, session_id, "status");
    let headers = session_scope_headers(session_scope);
    let response = scratch_send(
        client,
        "GET",
        &url,
        &headers,
        None,
        expected_api_instance_id,
        SCRATCH_POLL_TIMEOUT,
    )
    .ok()?;
    if !response.is_success() {
        return None;
    }
    if response.header(API_INSTANCE_HEADER)? != expected_api_instance_id {
        return None;
    }
    let body = response.json::<Value>().ok()?;
    let session = body.get("session")?;
    let text = |name| {
        session
            .get(name)?
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let observed_session_id = text("session_id")?;
    if observed_session_id != session_id {
        return None;
    }
    Some(GridSessionScope {
        api_instance_id: expected_api_instance_id.to_string(),
        session_id: observed_session_id,
        session_epoch: text("session_epoch")?,
        request_scope_epoch: text("request_scope_epoch")?,
    })
}

fn grid_terminal_receipt(body: &Value, command_id: &str) -> bool {
    let status = body.get("status").and_then(Value::as_str);
    let completion = body.get("completion_status").and_then(Value::as_str);
    let created = body.get("created_at_unix_ms").and_then(Value::as_u64);
    let completed = body.get("completed_at_unix_ms").and_then(Value::as_u64);
    body.get("command_id").and_then(Value::as_str) == Some(command_id)
        && body.get("kind").and_then(Value::as_str) == Some("fdm_grid_refresh")
        && matches!(status, Some("completed" | "failed" | "rejected"))
        && status == completion
        && created.zip(completed).is_some_and(|(created, completed)| completed > 0 && completed >= created)
}

fn grid_command_is_terminal(
    client: &VerifiedLoopbackHttpClient,
    api_base: &str,
    grid: &GridCommandCustody,
) -> Option<bool> {
    let scope_hdr = grid.scope.header_value();
    if current_grid_scope(
        client,
        api_base,
        &grid.scope.api_instance_id,
        &grid.scope.session_id,
        Some(&scope_hdr),
    )
    .as_ref()
        != Some(&grid.scope)
    {
        return None;
    }
    let encoded_cmd =
        crate::control_room::live_publisher_scope::encode_uri_component(&grid.command_id);
    let url = session_api_url(
        api_base,
        &grid.scope.session_id,
        &format!("simulation/commands/{encoded_cmd}"),
    );
    let headers = session_scope_headers(Some(&scope_hdr));
    let response = scratch_send(
        client,
        "GET",
        &url,
        &headers,
        None,
        &grid.scope.api_instance_id,
        SCRATCH_POLL_TIMEOUT,
    )
    .ok()?;
    if !response.is_success() {
        return None;
    }
    if response.header(API_INSTANCE_HEADER)? != grid.scope.api_instance_id {
        return None;
    }
    let body = response.json::<Value>().ok()?;
    if current_grid_scope(
        client,
        api_base,
        &grid.scope.api_instance_id,
        &grid.scope.session_id,
        Some(&scope_hdr),
    )
    .as_ref()
        != Some(&grid.scope)
    {
        return None;
    }
    Some(grid_terminal_receipt(&body, &grid.command_id))
}

fn pending_compute_command(
    client: &VerifiedLoopbackHttpClient,
    api_base: &str,
    expected_api_instance_id: &str,
    session_id: &str,
    session_scope: Option<&str>,
) -> Option<(String, bool, String)> {
    let url = session_api_url(api_base, session_id, "simulation/commands");
    let headers = session_scope_headers(session_scope);
    let Ok(response) = scratch_send(
        client,
        "GET",
        &url,
        &headers,
        None,
        expected_api_instance_id,
        SCRATCH_POLL_TIMEOUT,
    ) else {
        return None;
    };
    if !response.is_success() {
        return None;
    }
    let Ok(body) = response.json::<Value>() else {
        return None;
    };
    body.get("commands")
        .and_then(Value::as_array)
        .and_then(|commands| {
            commands.iter().find_map(|command| {
                let status = command.get("status").and_then(Value::as_str);
                // The v2 journal exposes remesh as mesh_build. Keep the internal
                // spelling in child custody receipts used by the launcher.
                let kind = match command.get("kind").and_then(Value::as_str) {
                    Some("mesh_build") => Some("remesh"),
                    other => other,
                };
                if matches!(
                    status,
                    Some("queued" | "pending" | "accepted" | "dispatched")
                ) && matches!(kind, Some("fdm_grid_refresh" | "remesh" | "relax" | "run" | "solve"))
                {
                    command
                        .get("command_id")
                        .and_then(Value::as_str)
                        .map(|id| (id.to_string(), kind == Some("fdm_grid_refresh"), kind.unwrap_or_default().to_string()))
                } else {
                    None
                }
            })
        })
}

#[derive(Debug)]
enum SceneSynchronizationError {
    Rejected(u16),
    IncompletePhysics,
    Unknown(anyhow::Error),
}

impl SceneSynchronizationError {
    fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown(_))
    }
}

impl std::fmt::Display for SceneSynchronizationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(status) => write!(formatter, "model sync returned HTTP {status}"),
            Self::IncompletePhysics => write!(formatter, "Enable an interaction or material anisotropy before preparing this model for execution"),
            Self::Unknown(error) => write!(formatter, "{error:#}"),
        }
    }
}

fn render_current_scene(
    client: &VerifiedLoopbackHttpClient,
    api_base: &str,
    expected_api_instance_id: &str,
    session_id: &str,
    session_scope: Option<&str>,
) -> Result<(PathBuf, String), SceneSynchronizationError> {
    let url = session_api_url(api_base, session_id, "model/syncs");
    let mut headers = session_scope_headers(session_scope);
    headers.push(("Content-Type".to_string(), "application/json".to_string()));
    // The server bounds and waits for its Python helper at 30 seconds.
    // Keep fast metadata polling unchanged while allowing the write to finish.
    let response = scratch_send(
        client,
        "POST",
        &url,
        &headers,
        Some(b"{}"),
        expected_api_instance_id,
        SCRATCH_SYNC_TIMEOUT,
    )
    .map_err(SceneSynchronizationError::Unknown)?;
    if !response.is_success() {
        if response.status >= 500 {
            return Err(SceneSynchronizationError::Unknown(anyhow::anyhow!(
                "model sync returned HTTP {}; helper shutdown is not confirmed",
                response.status
            )));
        }
        let status = response.status;
        if status == 400
            && response.body.len() <= 4096
            && serde_json::from_slice::<Value>(&response.body).ok().is_some_and(|value| {
                value.get("code").and_then(Value::as_str) == Some("scene_incomplete_physics")
            })
        {
            return Err(SceneSynchronizationError::IncompletePhysics);
        }
        return Err(SceneSynchronizationError::Rejected(status));
    }
    let scope = response
        .header(crate::control_room::live_publisher_scope::HEADER_NAME)
        .ok_or_else(|| {
            SceneSynchronizationError::Unknown(anyhow::anyhow!(
                "model sync did not acknowledge publisher session scope"
            ))
        })?
        .to_string();
    let parsed = crate::control_room::live_publisher_scope::parse_expected_session_scope(&scope)
        .map_err(|error| SceneSynchronizationError::Unknown(anyhow::Error::msg(error)))?;
    parsed
        .validate(session_id)
        .map_err(SceneSynchronizationError::Unknown)?;
    let body = response
        .json::<Value>()
        .map_err(SceneSynchronizationError::Unknown)?;
    let path = body
        .get("script_path")
        .and_then(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| {
            SceneSynchronizationError::Unknown(anyhow::anyhow!(
                "model sync did not return script_path"
            ))
        })?;
    Ok((PathBuf::from(path), scope))
}

fn bootstrap_owner_is_current(
    client: &VerifiedLoopbackHttpClient,
    api_base: &str,
    expected_api_instance_id: &str,
    owner: &BootstrapOwner,
    session_scope: Option<&str>,
) -> bool {
    current_session_matches(
        client,
        api_base,
        expected_api_instance_id,
        &owner.session_id,
        session_scope,
        &owner.backend,
        owner.scene_revision,
    ) && pending_compute_command(
        client,
        api_base,
        expected_api_instance_id,
        &owner.session_id,
        session_scope,
    )
    .as_ref()
    .map(|(id, _, _)| id.as_str())
        == Some(owner.command_id.as_str())
        && current_session_matches(
            client,
            api_base,
            expected_api_instance_id,
            &owner.session_id,
            session_scope,
            &owner.backend,
            owner.scene_revision,
        )
}

fn spawn_attached_runtime(
    executable: &PathBuf,
    api_endpoint: &crate::control_room::ApiEndpoint,
    session_id: &str,
    backend: &str,
    script_path: &PathBuf,
    publisher_scope: &str,
    grid_refresh_command_id: Option<&str>,
    session_scope: &GridSessionScope,
) -> anyhow::Result<Child> {
    let scope = crate::control_room::live_publisher_scope::parse_expected_session_scope(publisher_scope)
        .map_err(anyhow::Error::msg)?;
    scope.validate(session_id)?;
    anyhow::ensure!(session_scope.session_id == session_id, "attached runtime session scope mismatch");
    anyhow::ensure!(scope.session_epoch == session_scope.session_epoch
        && scope.request_scope_epoch == session_scope.request_scope_epoch,
        "model sync publisher scope differs from the attached runtime owner");
    let started_at_unix_ms = session_scope.started_at_unix_ms()?;
    let mut command = Command::new(executable);
    command
        .arg(script_path)
        .arg("--interactive")
        .arg("--backend")
        .arg(backend)
        .arg("--mode")
        .arg("strict")
        .env("FULLMAG_API_INSTANCE_ID", &session_scope.api_instance_id)
        .env("FULLMAG_ATTACHED_SESSION_ID", session_id)
        .env(crate::control_room::live_publisher_scope::ATTACHED_SCOPE_ENV, publisher_scope)
        .env("FULLMAG_ATTACHED_SESSION_STARTED_AT_UNIX_MS", started_at_unix_ms.to_string())
        .env("FULLMAG_ATTACHED_WAIT_FOR_SOLVE", "1")
        .env("FULLMAG_SKIP_CONTROL_ROOM", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    if api_endpoint.scheme.eq_ignore_ascii_case("https")
        || !crate::control_room::is_loopback_host(&api_endpoint.host)
    {
        command
            .env("FULLMAG_API_URL", api_endpoint.base_url())
            .env_remove("FULLMAG_API_PORT")
            .env_remove("FULLMAG_API_HOST");
    } else {
        command
            .env("FULLMAG_API_PORT", api_endpoint.port.to_string())
            .env("FULLMAG_API_HOST", &api_endpoint.host)
            .env_remove("FULLMAG_API_URL");
    }
    // The canonical session script owns the attached runtime's device selection.
    command.env_remove("FULLMAG_FDM_EXECUTION");
    command.env_remove("FULLMAG_ATTACHED_GRID_REFRESH_COMMAND_ID");
    if let Some(command_id) = grid_refresh_command_id {
        command.env("FULLMAG_ATTACHED_GRID_REFRESH_COMMAND_ID", command_id);
    }
    Ok(command.spawn()?)
}

fn terminate_child(child: &mut Option<Child>, proof: &mut Option<ScratchChildProof>) {
    let Some(mut child_process) = child.take() else {
        return;
    };
    let _ = child_process.kill();
    if let Ok(status) = child_process.wait() {
        if let Some(proof) = proof.take() {
            emit_scratch_child_proof(&proof, "waited", status.code(), true);
        }
    }
}

#[cfg(test)]
mod grid_receipt_tests {
    use super::grid_terminal_receipt;

    #[test]
    fn grid_receipt_requires_exact_command_and_matching_terminal_completion() {
        let good = serde_json::json!({
            "command_id": "grid-command", "kind": "fdm_grid_refresh",
            "status": "completed", "completion_status": "completed",
            "created_at_unix_ms": 10, "completed_at_unix_ms": 11
        });
        assert!(grid_terminal_receipt(&good, "grid-command"));
        assert!(!grid_terminal_receipt(&good, "different-command"));
        for (field, value) in [
            ("kind", serde_json::json!("solve")),
            ("status", serde_json::json!("running")),
            ("completion_status", serde_json::json!("failed")),
            ("completed_at_unix_ms", serde_json::json!(0)),
            ("completed_at_unix_ms", serde_json::json!(9)),
            ("completed_at_unix_ms", serde_json::Value::Null),
        ] {
            let mut invalid = good.clone();
            invalid[field] = value;
            assert!(!grid_terminal_receipt(&invalid, "grid-command"));
        }
        assert!(!grid_terminal_receipt(&serde_json::Value::Null, "grid-command"));
    }
}

#[cfg(test)]
mod multi_session_and_auth_tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;

    struct EnvAuthReset(Option<std::ffi::OsString>);
    impl Drop for EnvAuthReset {
        fn drop(&mut self) {
            crate::control_room::clear_pinned_api_auth_target_for_test();
            match &self.0 {
                Some(v) => std::env::set_var(crate::control_room::API_AUTH_TOKEN_ENV, v),
                None => std::env::remove_var(crate::control_room::API_AUTH_TOKEN_ENV),
            }
        }
    }

    fn read_mock_request(reader: &mut BufReader<&mut std::net::TcpStream>) -> Option<String> {
        let mut raw = Vec::new();
        let mut line = Vec::new();
        loop {
            line.clear();
            let n = reader.read_until(b'\n', &mut line).ok()?;
            if n == 0 {
                return None;
            }
            raw.extend_from_slice(&line);
            if raw.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let header_str = String::from_utf8_lossy(&raw).into_owned();
        let content_len = header_str
            .lines()
            .skip(1)
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        if content_len > 0 {
            let mut body = vec![0u8; content_len];
            reader.read_exact(&mut body).ok()?;
        }
        Some(header_str)
    }

    #[cfg(unix)]
    #[test]
    fn non_current_session_b_relax_command_is_discovered_dispatched_and_completed_while_session_a_stays_active()
    {
        use std::os::unix::fs::PermissionsExt;

        let _guard = crate::control_room::TEST_AUTH_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _reset = EnvAuthReset(std::env::var_os(crate::control_room::API_AUTH_TOKEN_ENV));

        let instance_id = "11111111-2222-4333-8444-555555555555";
        let secret = "scratch-multi-session-secret";
        let scope_a = GridSessionScope {
            api_instance_id: instance_id.to_string(),
            session_id: "session-a".to_string(),
            session_epoch: "session-a@1700000000001".to_string(),
            request_scope_epoch: format!("{instance_id}:1"),
        };
        let scope_b = GridSessionScope {
            api_instance_id: instance_id.to_string(),
            session_id: "session-b".to_string(),
            session_epoch: "session-b@1700000000002".to_string(),
            request_scope_epoch: format!("{instance_id}:2"),
        };
        let scope_a_hdr = scope_a.header_value();
        let scope_b_hdr = scope_b.header_value();

        let tempdir = tempfile::tempdir().expect("tempdir");
        let receipt_path = tempdir.path().join("worker-b-receipt.txt");
        let script_b_path = tempdir.path().join("session_b_model.py");
        std::fs::write(&script_b_path, "# session b script\n").unwrap();
        let fake_exe = tempdir.path().join("fake-fullmag.sh");
        let fake_exe_body = format!(
            "#!/bin/sh\nprintf 'ARG1=%s\\nSID=%s\\nSCOPE=%s\\nINST=%s\\n' \"$1\" \"$FULLMAG_ATTACHED_SESSION_ID\" \"$FULLMAG_ATTACHED_SESSION_SCOPE\" \"$FULLMAG_API_INSTANCE_ID\" > \"{}\"\nexit 0\n",
            receipt_path.display()
        );
        std::fs::write(&fake_exe, fake_exe_body).unwrap();
        let mut perms = std::fs::metadata(&fake_exe).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_exe, perms).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock multi-session API");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let captured_srv = Arc::clone(&captured);
        let b_terminal_polled = Arc::new(AtomicBool::new(false));
        let b_terminal_polled_srv = Arc::clone(&b_terminal_polled);
        let receipt_srv = receipt_path.clone();
        let script_b_srv = script_b_path.display().to_string();
        let scope_a_srv = scope_a_hdr.clone();
        let scope_b_srv = scope_b_hdr.clone();

        let server = thread::spawn(move || {
            while !stop_srv.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        let mut reader = BufReader::new(&mut stream);
                        while !stop_srv.load(Ordering::Acquire) {
                            let Some(req) = read_mock_request(&mut reader) else {
                                break;
                            };
                            captured_srv.lock().unwrap().push(req.clone());
                            let first_line = req.lines().next().unwrap_or_default();
                            let mut parts = first_line.split_whitespace();
                            let method = parts.next().unwrap_or_default();
                            let path = parts.next().unwrap_or_default();
                            let lower = req.to_ascii_lowercase();
                            let has_auth = lower
                                .contains(&format!("authorization: bearer {secret}"))
                                && lower.contains(&format!("x-fullmag-api-instance: {instance_id}"));
                            let b_done = receipt_srv.is_file();

                            let (status, extra_hdr, body) = if method == "GET" && path == "/healthz" {
                                (
                                    "200 OK",
                                    String::new(),
                                    r#"{"status":"ok","service":"fullmag-api"}"#.to_string(),
                                )
                            } else if !has_auth {
                                (
                                    "401 Unauthorized",
                                    String::new(),
                                    r#"{"code":"unauthorized"}"#.to_string(),
                                )
                            } else if method == "GET" && path == "/v2/sessions" {
                                (
                                    "200 OK",
                                    String::new(),
                                    serde_json::json!({
                                        "schema_version": "2.0.0",
                                        "sessions": [
                                            {
                                                "session_id": "session-a",
                                                "name": "Session A (current idle)",
                                                "status": "idle",
                                                "current": true,
                                                "session_epoch": 1,
                                                "session_scope": scope_a_srv,
                                            },
                                            {
                                                "session_id": "session-b",
                                                "name": "Session B (non-current queued)",
                                                "status": "idle",
                                                "current": false,
                                                "session_epoch": 2,
                                                "session_scope": scope_b_srv,
                                            },
                                            {
                                                "session_id": "preview-1",
                                                "name": "Archived preview",
                                                "status": "preview",
                                                "current": false,
                                            }
                                        ]
                                    })
                                    .to_string(),
                                )
                            } else if method == "GET" && path == "/v2/sessions/session-a/status" {
                                (
                                    "200 OK",
                                    String::new(),
                                    serde_json::json!({
                                        "session": {
                                            "session_id": "session-a",
                                            "session_epoch": "session-a@1700000000001",
                                            "request_scope_epoch": format!("{instance_id}:1"),
                                        }
                                    })
                                    .to_string(),
                                )
                            } else if method == "GET" && path == "/v2/sessions/session-b/status" {
                                (
                                    "200 OK",
                                    String::new(),
                                    serde_json::json!({
                                        "session": {
                                            "session_id": "session-b",
                                            "session_epoch": "session-b@1700000000002",
                                            "request_scope_epoch": format!("{instance_id}:2"),
                                        }
                                    })
                                    .to_string(),
                                )
                            } else if method == "GET" && path == "/v2/sessions/session-a/model/scene" {
                                (
                                    "200 OK",
                                    String::new(),
                                    serde_json::json!({
                                        "revision": 1,
                                        "study": { "backend": "fdm" }
                                    })
                                    .to_string(),
                                )
                            } else if method == "GET" && path == "/v2/sessions/session-b/model/scene" {
                                (
                                    "200 OK",
                                    String::new(),
                                    serde_json::json!({
                                        "revision": 3,
                                        "study": { "backend": "fdm" }
                                    })
                                    .to_string(),
                                )
                            } else if method == "GET"
                                && (path == "/v2/sessions/current/simulation/commands"
                                    || path == "/v2/sessions/session-a/simulation/commands")
                            {
                                (
                                    "200 OK",
                                    String::new(),
                                    r#"{"commands":[]}"#.to_string(),
                                )
                            } else if method == "GET" && path == "/v2/sessions/session-b/simulation/commands" {
                                let body = if b_done {
                                    serde_json::json!({ "commands": [] }).to_string()
                                } else {
                                    serde_json::json!({
                                        "commands": [{
                                            "command_id": "cmd-relax-b-1",
                                            "kind": "relax",
                                            "status": "queued"
                                        }]
                                    })
                                    .to_string()
                                };
                                ("200 OK", String::new(), body)
                            } else if method == "POST" && path == "/v2/sessions/session-b/model/syncs" {
                                (
                                    "200 OK",
                                    format!(
                                        "{}: {}\r\n",
                                        crate::control_room::live_publisher_scope::HEADER_NAME,
                                        scope_b_srv
                                    ),
                                    serde_json::json!({ "script_path": script_b_srv }).to_string(),
                                )
                            } else if method == "GET"
                                && path == "/v2/sessions/session-b/simulation/commands/cmd-relax-b-1"
                            {
                                if b_done {
                                    b_terminal_polled_srv.store(true, Ordering::Release);
                                    (
                                        "200 OK",
                                        String::new(),
                                        serde_json::json!({
                                            "command_id": "cmd-relax-b-1",
                                            "kind": "relax",
                                            "status": "completed",
                                            "completion_status": "completed"
                                        })
                                        .to_string(),
                                    )
                                } else {
                                    (
                                        "200 OK",
                                        String::new(),
                                        serde_json::json!({
                                            "command_id": "cmd-relax-b-1",
                                            "kind": "relax",
                                            "status": "running"
                                        })
                                        .to_string(),
                                    )
                                }
                            } else {
                                ("404 Not Found", String::new(), "{}".to_string())
                            };

                            let resp = format!(
                                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {instance_id}\r\n{extra_hdr}Content-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                body.len()
                            );
                            if reader.get_mut().write_all(resp.as_bytes()).is_err()
                                || reader.get_mut().flush().is_err()
                            {
                                break;
                            }
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        std::env::set_var(crate::control_room::API_AUTH_TOKEN_ENV, secret);
        crate::control_room::pin_verified_api_auth_target_for_test(
            "http",
            "127.0.0.1",
            port,
            instance_id,
        );

        let handle = spawn_for_endpoint(
            crate::control_room::ApiEndpoint {
                scheme: "http".to_string(),
                host: "127.0.0.1".to_string(),
                port,
            },
            fake_exe,
            None,
            instance_id.to_string(),
        );

        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if receipt_path.is_file() && b_terminal_polled.load(Ordering::Acquire) {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }

        // Wait until supervisor returns to idle after B's completion is observed.
        let pause_guard = handle
            .pause_if_idle(Duration::from_secs(5))
            .expect("scratch runtime must reach idle after non-current Session B completes");
        drop(pause_guard);
        drop(handle);

        stop.store(true, Ordering::Release);
        server.join().unwrap();

        assert!(
            receipt_path.is_file(),
            "Session B worker was never spawned while Session A remained current & idle"
        );
        let receipt = std::fs::read_to_string(&receipt_path).unwrap();
        assert!(
            receipt.contains(&format!("ARG1={}", script_b_path.display())),
            "worker must run Session B's synced script: {receipt}"
        );
        assert!(
            receipt.contains("SID=session-b"),
            "worker must receive FULLMAG_ATTACHED_SESSION_ID=session-b: {receipt}"
        );
        assert!(
            receipt.contains(&format!("SCOPE={scope_b_hdr}")),
            "worker must receive Session B's exact scope: {receipt}"
        );
        assert!(
            receipt.contains(&format!("INST={instance_id}")),
            "worker must receive verified API instance ID: {receipt}"
        );

        let reqs = captured.lock().unwrap();
        assert!(
            reqs.iter().any(|r| r.starts_with("GET /v2/sessions ")),
            "scratch_runtime must discover live sessions via GET /v2/sessions"
        );
        assert!(
            !reqs.iter().any(|r| r.contains("preview-1")),
            "scratch_runtime must ignore preview sessions: {:?}",
            *reqs
        );
        assert!(
            reqs.iter().any(|r| {
                r.starts_with("GET /v2/sessions/session-b/simulation/commands ")
                    && r.to_ascii_lowercase()
                        .contains(&format!("x-fullmag-session-scope: {}", scope_b_hdr.to_ascii_lowercase()))
            }),
            "scratch_runtime must poll explicit Session B commands with Session B scope"
        );
        assert!(
            reqs.iter().any(|r| {
                r.starts_with("POST /v2/sessions/session-b/model/syncs ")
                    && r.to_ascii_lowercase()
                        .contains(&format!("x-fullmag-session-scope: {}", scope_b_hdr.to_ascii_lowercase()))
            }),
            "scratch_runtime must sync Session B via explicit /v2/sessions/session-b/model/syncs with Session B scope"
        );
        assert!(
            !reqs.iter().any(|r| r.contains("/failure ")),
            "completed Session B command must not report failure: {:?}",
            *reqs
        );
    }

    #[test]
    fn scratch_runtime_reverify_healthz_on_server_swap_never_leaks_bearer() {
        let _guard = crate::control_room::TEST_AUTH_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _reset = EnvAuthReset(std::env::var_os(crate::control_room::API_AUTH_TOKEN_ENV));

        let instance_1 = "11111111-aaaa-4bbb-8ccc-111111111111";
        let instance_2 = "22222222-aaaa-4bbb-8ccc-222222222222";
        let secret = "scratch-swap-secret-never-leak";

        // Server 1 (legitimate instance_1): serves 1 verified /healthz + GET /v2/sessions, then closes and exits.
        let listener1 = TcpListener::bind("127.0.0.1:0").expect("bind server 1");
        let port = listener1.local_addr().unwrap().port();
        let server1 = thread::spawn(move || {
            let (mut stream, _) = listener1.accept().expect("accept conn 1");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut reader = BufReader::new(&mut stream);
            let req1 = read_mock_request(&mut reader).expect("healthz 1");
            assert!(req1.starts_with("GET /healthz "));
            assert!(!req1.to_ascii_lowercase().contains("authorization:"));
            let health = r#"{"status":"ok","service":"fullmag-api"}"#;
            let resp1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {instance_1}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{health}",
                health.len()
            );
            reader.get_mut().write_all(resp1.as_bytes()).unwrap();

            let req2 = read_mock_request(&mut reader).expect("sessions 1");
            assert!(req2.starts_with("GET /v2/sessions "));
            assert!(req2
                .to_ascii_lowercase()
                .contains(&format!("authorization: bearer {secret}")));
            let body2 = r#"{"schema_version":"2.0.0","sessions":[]}"#;
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {instance_1}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body2}",
                body2.len()
            );
            reader.get_mut().write_all(resp2.as_bytes()).unwrap();
        });

        std::env::set_var(crate::control_room::API_AUTH_TOKEN_ENV, secret);
        crate::control_room::pin_verified_api_auth_target_for_test(
            "http",
            "127.0.0.1",
            port,
            instance_1,
        );

        let client = VerifiedLoopbackHttpClient::new();
        let api_base = format!("http://127.0.0.1:{port}");
        assert!(matches!(
            discover_live_sessions(&client, &api_base, instance_1, None),
            DiscoveredSessions::Live(ref sessions) if sessions.is_empty()
        ));
        server1.join().unwrap();

        // Rogue Server 2 takes over the EXACT SAME port with a different instance UUID (instance_2)!
        let listener2 = TcpListener::bind(("127.0.0.1", port)).expect("rebind rogue server 2");
        let rogue_received = Arc::new(Mutex::new(Vec::<String>::new()));
        let rogue_srv = Arc::clone(&rogue_received);
        let server2 = thread::spawn(move || {
            let (mut stream, _) = listener2.accept().expect("accept rogue conn");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut reader = BufReader::new(&mut stream);
            while let Some(req) = read_mock_request(&mut reader) {
                rogue_srv.lock().unwrap().push(req);
                let health = r#"{"status":"ok","service":"fullmag-api"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {instance_2}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{health}",
                    health.len()
                );
                if reader.get_mut().write_all(resp.as_bytes()).is_err() {
                    break;
                }
            }
        });

        assert!(
            matches!(
                discover_live_sessions(&client, &api_base, instance_1, None),
                DiscoveredSessions::Unavailable
            ),
            "swapped rogue server must fail closed"
        );
        server2.join().unwrap();

        let rogue_reqs = rogue_received.lock().unwrap();
        assert_eq!(rogue_reqs.len(), 1, "rogue must only see unauthenticated /healthz: {:?}", *rogue_reqs);
        assert!(rogue_reqs[0].starts_with("GET /healthz "));
        assert!(
            !rogue_reqs[0].to_ascii_lowercase().contains("authorization:"),
            "rogue server MUST NEVER receive Bearer token: {}",
            rogue_reqs[0]
        );
    }

    #[cfg(unix)]
    #[test]
    fn reimported_same_session_id_and_revision_with_new_scope_terminates_stale_worker_and_starts_new_generation() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::AtomicU8;

        let _guard = crate::control_room::TEST_AUTH_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _reset = EnvAuthReset(std::env::var_os(crate::control_room::API_AUTH_TOKEN_ENV));

        let instance_id = "33333333-4444-4555-8666-777777777777";
        let secret = "scratch-reimport-scope-secret";
        let session_id = "session-reimport";
        let scope_1 = GridSessionScope {
            api_instance_id: instance_id.to_string(),
            session_id: session_id.to_string(),
            session_epoch: format!("{session_id}@1700000000001"),
            request_scope_epoch: format!("{instance_id}:1"),
        };
        let scope_2 = GridSessionScope {
            api_instance_id: instance_id.to_string(),
            session_id: session_id.to_string(),
            session_epoch: format!("{session_id}@1700000000002"),
            request_scope_epoch: format!("{instance_id}:2"),
        };
        let scope_1_hdr = scope_1.header_value();
        let scope_2_hdr = scope_2.header_value();

        let dir = tempfile::tempdir().unwrap();
        let script_path = dir.path().join("reimport_scene.py");
        std::fs::write(&script_path, "# reimported scene\n").unwrap();
        let epoch1_pid_path = dir.path().join("epoch1.pid");
        let epoch2_receipt_path = dir.path().join("epoch2.receipt");
        let epoch2_done_flag = dir.path().join("epoch2.done");

        // Fake worker executable:
        // - For Epoch 1 (scope_1): writes PID & sleeps 60s so it remains actively busy across re-import!
        // - For Epoch 2 (scope_2): writes scope receipt + done flag and exits 0 immediately!
        let fake_exe = dir.path().join("fake-fullmag-reimport.sh");
        std::fs::write(
            &fake_exe,
            format!(
                "#!/bin/sh\nif [ \"$FULLMAG_ATTACHED_SESSION_SCOPE\" = \"{scope_1_hdr}\" ]; then\n  echo \"$$\" > \"{}\"\n  exec sleep 60\nfi\necho \"SID=$FULLMAG_ATTACHED_SESSION_ID\" > \"{}\"\necho \"SCOPE=$FULLMAG_ATTACHED_SESSION_SCOPE\" >> \"{}\"\ntouch \"{}\"\nexit 0\n",
                epoch1_pid_path.display(),
                epoch2_receipt_path.display(),
                epoch2_receipt_path.display(),
                epoch2_done_flag.display(),
            ),
        )
        .unwrap();
        let mut perms = std::fs::metadata(&fake_exe).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_exe, perms).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock API");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        // Generation 1 -> Generation 2 happens directly between polls (same session_id,
        // same backend "fdm", same scene_revision 3, ONLY session_scope changes!).
        let generation = Arc::new(AtomicU8::new(1));
        let generation_srv = Arc::clone(&generation);
        let epoch2_terminal_polled = Arc::new(AtomicBool::new(false));
        let epoch2_terminal_polled_srv = Arc::clone(&epoch2_terminal_polled);
        let captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let captured_srv = Arc::clone(&captured);
        let scope_1_srv = scope_1_hdr.clone();
        let scope_2_srv = scope_2_hdr.clone();
        let script_srv = script_path.display().to_string();
        let done_flag_srv = epoch2_done_flag.clone();

        let server = thread::spawn(move || {
            while !stop_srv.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut reader = BufReader::new(&mut stream);
                        while let Some(req) = read_mock_request(&mut reader) {
                            let first = req.lines().next().unwrap_or_default().to_string();
                            captured_srv.lock().unwrap().push(req.clone());
                            let mut parts = first.split_whitespace();
                            let method = parts.next().unwrap_or_default();
                            let path = parts.next().unwrap_or_default();
                            let gen = generation_srv.load(Ordering::Acquire);
                            let (cur_epoch, cur_rse, cur_scope, cur_cmd) = if gen == 1 {
                                (
                                    format!("{session_id}@1700000000001"),
                                    format!("{instance_id}:1"),
                                    scope_1_srv.as_str(),
                                    "cmd-relax-1",
                                )
                            } else {
                                (
                                    format!("{session_id}@1700000000002"),
                                    format!("{instance_id}:2"),
                                    scope_2_srv.as_str(),
                                    "cmd-relax-2",
                                )
                            };
                            let epoch2_done = gen == 2 && done_flag_srv.is_file();

                            let (status, extra_hdr, body) = if method == "GET" && path == "/healthz"
                            {
                                (
                                    "200 OK",
                                    String::new(),
                                    r#"{"status":"ok","service":"fullmag-api"}"#.to_string(),
                                )
                            } else if method == "GET" && path == "/v2/sessions" {
                                (
                                    "200 OK",
                                    String::new(),
                                    serde_json::json!({
                                        "schema_version": "2.0.0",
                                        "sessions": [{
                                            "session_id": session_id,
                                            "status": "active",
                                            "current": true,
                                            "session_scope": cur_scope,
                                        }]
                                    })
                                    .to_string(),
                                )
                            } else if method == "GET"
                                && path == format!("/v2/sessions/{session_id}/status")
                            {
                                (
                                    "200 OK",
                                    String::new(),
                                    serde_json::json!({
                                        "session": {
                                            "session_id": session_id,
                                            "session_epoch": cur_epoch,
                                            "request_scope_epoch": cur_rse,
                                        }
                                    })
                                    .to_string(),
                                )
                            } else if method == "GET"
                                && path == format!("/v2/sessions/{session_id}/model/scene")
                            {
                                // IDENTICAL backend & scene_revision across both generations!
                                (
                                    "200 OK",
                                    String::new(),
                                    serde_json::json!({
                                        "revision": 3,
                                        "study": { "backend": "fdm" }
                                    })
                                    .to_string(),
                                )
                            } else if method == "GET"
                                && path == format!("/v2/sessions/{session_id}/simulation/commands")
                            {
                                let body = if epoch2_done {
                                    serde_json::json!({ "commands": [] }).to_string()
                                } else {
                                    serde_json::json!({
                                        "commands": [{
                                            "command_id": cur_cmd,
                                            "kind": "relax",
                                            "status": "queued"
                                        }]
                                    })
                                    .to_string()
                                };
                                ("200 OK", String::new(), body)
                            } else if method == "POST"
                                && path == format!("/v2/sessions/{session_id}/model/syncs")
                            {
                                (
                                    "200 OK",
                                    format!(
                                        "{}: {}\r\n",
                                        crate::control_room::live_publisher_scope::HEADER_NAME,
                                        cur_scope
                                    ),
                                    serde_json::json!({ "script_path": script_srv }).to_string(),
                                )
                            } else if method == "GET"
                                && path
                                    == format!(
                                        "/v2/sessions/{session_id}/simulation/commands/cmd-relax-2"
                                    )
                            {
                                if epoch2_done {
                                    epoch2_terminal_polled_srv.store(true, Ordering::Release);
                                    (
                                        "200 OK",
                                        String::new(),
                                        serde_json::json!({
                                            "command_id": "cmd-relax-2",
                                            "kind": "relax",
                                            "status": "completed",
                                            "completion_status": "completed"
                                        })
                                        .to_string(),
                                    )
                                } else {
                                    (
                                        "200 OK",
                                        String::new(),
                                        serde_json::json!({
                                            "command_id": "cmd-relax-2",
                                            "kind": "relax",
                                            "status": "running"
                                        })
                                        .to_string(),
                                    )
                                }
                            } else {
                                ("404 Not Found", String::new(), "{}".to_string())
                            };

                            let resp = format!(
                                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {instance_id}\r\n{extra_hdr}Content-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}",
                                body.len()
                            );
                            if reader.get_mut().write_all(resp.as_bytes()).is_err()
                                || reader.get_mut().flush().is_err()
                            {
                                break;
                            }
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        std::env::set_var(crate::control_room::API_AUTH_TOKEN_ENV, secret);
        crate::control_room::pin_verified_api_auth_target_for_test(
            "http",
            "127.0.0.1",
            port,
            instance_id,
        );

        let handle = spawn_for_endpoint(
            crate::control_room::ApiEndpoint {
                scheme: "http".to_string(),
                host: "127.0.0.1".to_string(),
                port,
            },
            fake_exe,
            None,
            instance_id.to_string(),
        );

        // 1. Wait until Epoch 1's worker is actively running (sleeping 60s).
        let deadline1 = Instant::now() + Duration::from_secs(10);
        let epoch1_pid: i32 = loop {
            if let Ok(text) = std::fs::read_to_string(&epoch1_pid_path) {
                if let Ok(pid) = text.trim().parse::<i32>() {
                    break pid;
                }
            }
            assert!(
                Instant::now() < deadline1,
                "Epoch 1 scratch worker never started"
            );
            thread::sleep(Duration::from_millis(20));
        };

        // 2. Flip directly to Epoch 2 with IDENTICAL session_id, backend ("fdm"), and scene_revision (3)!
        generation.store(2, Ordering::Release);

        // 3. Supervisor MUST immediately terminate Epoch 1's sleeping worker, reset slot state,
        //    and start & complete Epoch 2's Compute worker with scope_2!
        let deadline2 = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline2 {
            if epoch2_receipt_path.is_file() && epoch2_terminal_polled.load(Ordering::Acquire) {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }

        let pause_guard = handle
            .pause_if_idle(Duration::from_secs(5))
            .expect("supervisor must terminate Epoch 1 worker and reach idle after Epoch 2 completes");
        drop(pause_guard);
        drop(handle);

        stop.store(true, Ordering::Release);
        server.join().unwrap();

        // Assert Epoch 1's sleeping worker process was killed (not still alive!).
        let epoch1_alive = unsafe { libc::kill(epoch1_pid, 0) == 0 };
        assert!(
            !epoch1_alive,
            "stale Epoch 1 worker PID {epoch1_pid} must have been terminated immediately on scope change"
        );

        let receipt2 = std::fs::read_to_string(&epoch2_receipt_path)
            .expect("Epoch 2 worker must have started and written its receipt");
        assert!(
            receipt2.contains(&format!("SID={session_id}")),
            "Epoch 2 receipt missing session_id: {receipt2}"
        );
        assert!(
            receipt2.contains(&format!("SCOPE={scope_2_hdr}")),
            "Epoch 2 worker must receive the new generation's session_scope: {receipt2}"
        );

        let reqs = captured.lock().unwrap();
        assert!(
            !reqs.iter().any(|r| r.contains("/failure ")),
            "stale Epoch 1 termination on scope change must not post failure to Epoch 2: {:?}",
            *reqs
        );
    }
}

fn spawn_pause_diagnostic_handle<F>(
    control: Arc<PauseControl>,
    worker: F,
) -> anyhow::Result<ScratchRuntimeHandle>
where
    F: FnOnce(Arc<PauseControl>) + Send + 'static,
{
    let worker = spawn_supervised_thread(
        Arc::clone(&control),
        "fullmag-scratch-pause-diagnostic",
        worker,
    )?;
    Ok(ScratchRuntimeHandle {
        control,
        worker: Some(worker),
    })
}

fn wait_for_diagnostic_count(counter: &AtomicUsize, minimum: usize) -> anyhow::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(2);
    while counter.load(Ordering::Acquire) < minimum {
        anyhow::ensure!(
            Instant::now() < deadline,
            "scratch pause diagnostic worker did not make progress"
        );
        thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

fn wait_for_diagnostic_pause(control: &PauseControl, token: u64) -> anyhow::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let state = control.lock_state();
        if matches!(state.pause, PausePhase::Paused { token: active } if active == token) {
            return Ok(());
        }
        anyhow::ensure!(
            !state.stopping && !state.stopped,
            "diagnostic worker stopped before acknowledging pause"
        );
        drop(state);
        anyhow::ensure!(
            Instant::now() < deadline,
            "diagnostic worker did not acknowledge pause"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

fn wait_for_diagnostic_release(
    control: &PauseControl,
    receiver: std::sync::mpsc::Receiver<()>,
) -> bool {
    loop {
        if control.is_stopping() {
            return false;
        }
        match receiver.recv_timeout(Duration::from_millis(5)) {
            Ok(()) => return true,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return false,
        }
    }
}

pub(crate) fn verify_idle_pause_control() -> anyhow::Result<Value> {
    use std::sync::mpsc::sync_channel;

    // Hold the diagnostic worker before its polling boundary so the busy
    // refusal is deterministic and exercises the same control state as run().
    let busy_control = PauseControl::new();
    let (busy_ready_tx, busy_ready_rx) = sync_channel(1);
    let (busy_release_tx, busy_release_rx) = sync_channel(1);
    let (busy_boundary_tx, busy_boundary_rx) = sync_channel(1);
    let busy_progress = Arc::new(AtomicUsize::new(0));
    let busy_worker_progress = Arc::clone(&busy_progress);
    let busy_handle = spawn_pause_diagnostic_handle(Arc::clone(&busy_control), move |control| {
        let _ = busy_ready_tx.send(());
        if wait_for_diagnostic_release(&control, busy_release_rx) {
            let continued = control.wait_before_iteration(false);
            let _ = busy_boundary_tx.send(continued);
            while continued && control.wait_before_iteration(true) {
                busy_worker_progress.fetch_add(1, Ordering::Release);
                thread::yield_now();
            }
        }
    })?;
    busy_ready_rx.recv_timeout(Duration::from_secs(1))?;
    let busy_request = busy_control.begin_pause(Duration::from_secs(1))?;
    busy_release_tx.send(())?;
    let busy_error = busy_request
        .wait_for_ack()
        .err()
        .ok_or_else(|| anyhow::anyhow!("busy scratch runtime unexpectedly paused"))?;
    anyhow::ensure!(
        busy_error.to_string().contains("active or pending work"),
        "busy scratch runtime was refused for an unexpected reason: {busy_error:#}"
    );
    anyhow::ensure!(
        busy_boundary_rx.recv_timeout(Duration::from_secs(1))?,
        "busy diagnostic worker did not continue after refusing pause"
    );
    wait_for_diagnostic_count(&busy_progress, 1)?;
    drop(busy_handle);

    // Expire a request while the worker is held away from its boundary, then
    // prove that processing that boundary later cannot acknowledge the old ID.
    let timeout_control = PauseControl::new();
    let (timeout_ready_tx, timeout_ready_rx) = sync_channel(1);
    let (timeout_release_tx, timeout_release_rx) = sync_channel(1);
    let (timeout_boundary_tx, timeout_boundary_rx) = sync_channel(1);
    let timeout_handle =
        spawn_pause_diagnostic_handle(Arc::clone(&timeout_control), move |control| {
            let _ = timeout_ready_tx.send(());
            if wait_for_diagnostic_release(&control, timeout_release_rx) {
                let continued = control.wait_before_iteration(true);
                let _ = timeout_boundary_tx.send(continued);
            }
        })?;
    timeout_ready_rx.recv_timeout(Duration::from_secs(1))?;
    let late_request = timeout_control.begin_pause(Duration::from_millis(10))?;
    let timeout_error = late_request
        .wait_for_ack()
        .err()
        .ok_or_else(|| anyhow::anyhow!("held scratch runtime unexpectedly acknowledged pause"))?;
    anyhow::ensure!(
        timeout_error.to_string().contains("timed out"),
        "held scratch runtime failed for an unexpected reason: {timeout_error:#}"
    );
    timeout_release_tx.send(())?;
    anyhow::ensure!(
        timeout_boundary_rx.recv_timeout(Duration::from_secs(1))?,
        "late diagnostic boundary did not continue"
    );
    anyhow::ensure!(
        matches!(timeout_control.lock_state().pause, PausePhase::None),
        "timed-out request remained active after the late boundary"
    );
    drop(timeout_handle);

    // Simulate a terminal notification racing with a waiter after the worker
    // has acknowledged and retained the pause token. The waiter must reject it.
    let terminal_control = PauseControl::new();
    let (terminal_ready_tx, terminal_ready_rx) = sync_channel(1);
    let terminal_handle =
        spawn_pause_diagnostic_handle(Arc::clone(&terminal_control), move |control| {
            let _ = terminal_ready_tx.send(());
            while control.wait_before_iteration(true) {
                thread::yield_now();
            }
        })?;
    terminal_ready_rx.recv_timeout(Duration::from_secs(1))?;
    let terminal_request = terminal_control.begin_pause(Duration::from_secs(1))?;
    wait_for_diagnostic_pause(&terminal_control, terminal_request.token)?;
    terminal_control.publish_stopped();
    anyhow::ensure!(
        matches!(
            terminal_control.lock_state().pause,
            PausePhase::Paused { token } if token == terminal_request.token
        ),
        "terminal diagnostic did not retain the acknowledged pause token"
    );
    let terminal_error = terminal_request
        .wait_for_ack()
        .err()
        .ok_or_else(|| anyhow::anyhow!("stopped scratch worker returned a pause guard"))?;
    anyhow::ensure!(
        terminal_error
            .to_string()
            .contains("stopped before acknowledging pause"),
        "terminal scratch worker failed for an unexpected reason: {terminal_error:#}"
    );
    drop(terminal_handle);

    // A returned guard holds a real worker at its polling boundary. Dropping it
    // releases that worker; consuming it with shutdown joins the same worker.
    let resume_control = PauseControl::new();
    let resume_progress = Arc::new(AtomicUsize::new(0));
    let resume_worker_progress = Arc::clone(&resume_progress);
    let resume_handle =
        spawn_pause_diagnostic_handle(Arc::clone(&resume_control), move |control| {
            while control.wait_before_iteration(true) {
                resume_worker_progress.fetch_add(1, Ordering::Release);
                thread::yield_now();
            }
        })?;
    wait_for_diagnostic_count(&resume_progress, 2)?;
    let resume_guard = resume_handle.pause_if_idle(Duration::from_secs(1))?;
    let paused_count = resume_progress.load(Ordering::Acquire);
    thread::sleep(Duration::from_millis(10));
    anyhow::ensure!(
        resume_progress.load(Ordering::Acquire) == paused_count,
        "guarded diagnostic worker progressed while paused"
    );
    drop(resume_guard);
    wait_for_diagnostic_count(&resume_progress, paused_count.saturating_add(1))?;
    drop(resume_handle);

    let shutdown_control = PauseControl::new();
    let shutdown_progress = Arc::new(AtomicUsize::new(0));
    let shutdown_worker_progress = Arc::clone(&shutdown_progress);
    let mut shutdown_handle =
        spawn_pause_diagnostic_handle(Arc::clone(&shutdown_control), move |control| {
            while control.wait_before_iteration(true) {
                shutdown_worker_progress.fetch_add(1, Ordering::Release);
                thread::yield_now();
            }
        })?;
    wait_for_diagnostic_count(&shutdown_progress, 2)?;
    let shutdown_guard = shutdown_handle.pause_if_idle(Duration::from_secs(1))?;
    let shutdown_count = shutdown_progress.load(Ordering::Acquire);
    shutdown_handle.shutdown_paused(shutdown_guard)?;
    anyhow::ensure!(
        shutdown_control.lock_state().stopped,
        "paused diagnostic worker did not publish its stopped state"
    );
    thread::sleep(Duration::from_millis(10));
    anyhow::ensure!(
        shutdown_progress.load(Ordering::Acquire) == shutdown_count,
        "shutdown diagnostic worker progressed after join"
    );

    Ok(serde_json::json!({
        "schema": "fullmag.scratch_runtime.pause_control_diagnostic.v1",
        "status": "passed",
        "scope": "pause protocol with native threads; no API or solver execution",
        "checks": {
            "busy_refusal_preserves_progress": true,
            "timeout_revokes_late_request": true,
            "stopped_worker_does_not_ack_paused_request": true,
            "guard_drop_resumes_worker": true,
            "paused_shutdown_joins_worker": true
        }
    }))
}
