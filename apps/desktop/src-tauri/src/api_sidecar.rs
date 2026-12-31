use fullmag_runtime_control::verified_loopback_http::{
    api_auth_token_from_env, probe_loopback_health_matches_instance, ApiEndpoint,
};
use fullmag_runtime_control::window_bridge::{
    LocalAuthorizedWindowBridge, WindowBridgeSessionBootstrap,
};
use std::ffi::OsString;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(windows)]
const EXE_SUFFIX: &str = ".exe";
#[cfg(not(windows))]
const EXE_SUFFIX: &str = "";

const CANDIDATE_PORTS: &[u16] = &[8081, 8080, 8082, 8083, 8084, 8085, 8086, 8087, 8088, 8089];
const HEALTH_TIMEOUT: Duration = Duration::from_secs(30);

type SharedProcessTree = Arc<Mutex<crate::script_run_process::ProcessTree>>;

/// Manages a `fullmag-api` child process started alongside the Tauri window.
pub struct ApiSidecar {
    child: Child,
    tree: SharedProcessTree,
    exit_status: Option<ExitStatus>,
    port: u16,
    api_instance_id: String,
    local_compute_operator_capability: String,
    window_bridge: Option<LocalAuthorizedWindowBridge>,
    prepared_attach: Option<fullmag_runtime_control::application_attach::PreparedApplicationAttach>,
    runtime_attach:
        Option<fullmag_runtime_control::application_attach::BackgroundApplicationAttach>,
}

#[derive(Default)]
struct SidecarHostState {
    shutting_down: bool,
    active_tree: Option<SharedProcessTree>,
    live: Option<ApiSidecar>,
}

/// Thread-safe owner of both the in-flight spawning `fullmag-api` child tree
/// and the live `ApiSidecar`, synchronized with application shutdown so
/// quitting/closing the splash mid-boot can never leak an orphaned sidecar.
#[derive(Clone, Default)]
pub(crate) struct SidecarHost {
    state: Arc<Mutex<SidecarHostState>>,
    cancel: Arc<AtomicBool>,
}

impl SidecarHost {
    pub(crate) fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }

    pub(crate) fn is_shutting_down(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
            || self
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .shutting_down
    }

    /// Serialize spawn and registration against shutdown. Once shutdown can
    /// return, every successfully spawned child has an owner.
    fn spawn_pending(&self, command: &mut Command) -> Result<(Child, SharedProcessTree), String> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.shutting_down || self.cancel.load(Ordering::Acquire) {
            return Err("application is shutting down".to_string());
        }
        if guard.active_tree.is_some() || guard.live.is_some() {
            return Err("a sidecar boot is already active".to_string());
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("failed to spawn fullmag-api: {error}"))?;
        let tree = match crate::script_run_process::ProcessTree::adopt(&child) {
            Ok(tree) => Arc::new(Mutex::new(tree)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("failed to track fullmag-api process tree: {error}"));
            }
        };
        guard.active_tree = Some(tree.clone());
        Ok((child, tree))
    }

    pub(crate) fn install_live(&self, sidecar: ApiSidecar) -> Result<(), String> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.shutting_down || self.cancel.load(Ordering::Acquire) {
            let tree = guard.active_tree.take();
            drop(guard);
            if let Some(tree) = tree {
                tree.lock().unwrap_or_else(PoisonError::into_inner).kill();
            }
            drop(sidecar);
            return Err("application is shutting down".to_string());
        }
        let previous = guard.live.replace(sidecar);
        drop(guard);
        drop(previous);
        Ok(())
    }

    /// Clean up any in-flight or partially initialized sidecar after a boot
    /// error without marking the application as shutting down (allowing Retry).
    pub(crate) fn clear_failed_boot(&self) {
        let (live, tree) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            (guard.live.take(), guard.active_tree.take())
        };
        drop(live);
        if let Some(tree) = tree {
            tree.lock().unwrap_or_else(PoisonError::into_inner).kill();
        }
    }

    pub(crate) fn is_running(&self) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        !guard.shutting_down && guard.live.as_mut().is_some_and(ApiSidecar::is_running)
    }

    /// Permanently mark shutdown and terminate any in-flight or live sidecar.
    pub(crate) fn shutdown(&self) {
        self.cancel.store(true, Ordering::Release);
        let (live, tree) = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.shutting_down = true;
            (guard.live.take(), guard.active_tree.take())
        };
        drop(live);
        if let Some(tree) = tree {
            tree.lock().unwrap_or_else(PoisonError::into_inner).kill();
        }
    }
}

/// Boot milestones reported by `ApiSidecar::start_with_host`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SidecarBootEvent {
    StartingApi,
    LogReady(PathBuf),
    HealthCheck,
    WindowBridge,
}

impl ApiSidecar {
    /// Find the `fullmag-api` binary, pick a free port, spawn, and wait for health.
    #[allow(dead_code)]
    pub fn start() -> Result<Self, String> {
        let host = SidecarHost::default();
        Self::start_with_host(&host, |_| {})
    }

    /// Find the `fullmag-api` binary, pick a free port, spawn, and wait for health,
    /// registering the spawned child tree immediately with `host` and aborting
    /// promptly if `host` begins shutting down.
    pub(crate) fn start_with_host<F>(host: &SidecarHost, mut on_event: F) -> Result<Self, String>
    where
        F: FnMut(SidecarBootEvent),
    {
        let cancel = host.cancel_flag();
        if host.is_shutting_down() {
            return Err("application is shutting down".to_string());
        }
        on_event(SidecarBootEvent::StartingApi);
        let api_exe = find_api_binary().ok_or_else(|| {
            "fullmag-api binary not found; build it with `cargo build -p fullmag-api`".to_string()
        })?;

        let port = find_free_port().ok_or("no free API port available")?;
        // Pre-generate an independent canonical nonzero API instance UUID BEFORE
        // spawning `fullmag-api` so health checks and Bearer-authenticated calls
        // can NEVER adopt an arbitrary UUID returned by another process on the port.
        let expected_api_instance_id = uuid::Uuid::new_v4().to_string();
        let local_compute_operator_capability = uuid::Uuid::new_v4().simple().to_string();
        let repo_root = discover_repo_root(&api_exe);
        let web_static_dir = resolve_web_static_dir(&repo_root);

        let state_root = sidecar_state_root(
            &repo_root,
            std::env::var_os("FULLMAG_STATE_ROOT").map(PathBuf::from),
        )?;
        let log_dir = state_root.join("logs");
        std::fs::create_dir_all(&log_dir)
            .map_err(|e| format!("failed to create API log directory: {e}"))?;

        let log_path = log_dir.join("fullmag-api.log");
        let stdout_file = std::fs::File::create(&log_path)
            .map_err(|e| format!("failed to create api log: {e}"))?;
        let stderr_file = stdout_file
            .try_clone()
            .map_err(|e| format!("failed to clone log handle: {e}"))?;
        on_event(SidecarBootEvent::LogReady(log_path));

        if host.is_shutting_down() {
            return Err("application is shutting down".to_string());
        }

        let mut cmd = build_sidecar_api_command(
            &api_exe,
            &repo_root,
            &state_root,
            port,
            &expected_api_instance_id,
            &local_compute_operator_capability,
            web_static_dir.as_deref(),
        )?;
        cmd.stdin(Stdio::null())
            .stdout(stdout_file)
            .stderr(stderr_file);
        crate::script_run_process::configure(&mut cmd);

        let (child, tree) = host
            .spawn_pending(&mut cmd)
            .map_err(|error| format!("{error} ({})", api_exe.display()))?;

        let mut sidecar = Self {
            child,
            tree,
            exit_status: None,
            port,
            api_instance_id: String::new(),
            local_compute_operator_capability,
            window_bridge: None,
            prepared_attach: None,
            runtime_attach: None,
        };

        on_event(SidecarBootEvent::HealthCheck);
        sidecar.wait_healthy(&expected_api_instance_id, &cancel)?;
        if cancel.load(Ordering::Acquire) {
            return Err("application is shutting down".to_string());
        }
        on_event(SidecarBootEvent::WindowBridge);
        let auth_token = api_auth_token_from_env();
        let target =
            fullmag_runtime_control::application_attach::ApiConnectionTarget::loopback_http(port)
                .with_expected_instance_id(Some(expected_api_instance_id.clone()))
                .with_bearer_token(auth_token.clone());
        let binding =
            fullmag_runtime_control::application_attach::prepare_for_authoring_with_target(
                &repo_root,
                &state_root,
                target,
            )
            .map_err(|error| format!("API authoring binding failed: {error:#}"))?;
        if cancel.load(Ordering::Acquire) {
            return Err("application is shutting down".to_string());
        }
        if binding.api_instance_id() != expected_api_instance_id {
            return Err(format!(
                "API authoring binding instance '{}' did not match launcher-generated '{}'",
                binding.api_instance_id(),
                expected_api_instance_id
            ));
        }
        if let Some(token) = auth_token {
            let bridge = LocalAuthorizedWindowBridge::start(
                ApiEndpoint {
                    scheme: "http".to_string(),
                    host: "127.0.0.1".to_string(),
                    port,
                },
                expected_api_instance_id.clone(),
                token,
            )
            .map_err(|error| {
                format!("local authorized window bridge failed to start: {error:#}")
            })?;
            if cancel.load(Ordering::Acquire) {
                return Err("application is shutting down".to_string());
            }
            if !bridge.verify_static_root_ready(Duration::from_secs(20)) {
                return Err(format!(
                    "Control Room static root did not become ready through local authorized window bridge for http://127.0.0.1:{port}"
                ));
            }
            if cancel.load(Ordering::Acquire) {
                return Err("application is shutting down".to_string());
            }
            sidecar.window_bridge = Some(bridge);
        }
        sidecar.api_instance_id = expected_api_instance_id;
        sidecar.prepared_attach = Some(binding);
        Ok(sidecar)
    }

    fn poll_exit(&mut self) -> std::io::Result<Option<ExitStatus>> {
        if let Some(status) = self.exit_status {
            return Ok(Some(status));
        }
        let status = poll_owned_child(&mut self.child, &self.tree)?;
        self.exit_status = status;
        Ok(status)
    }

    pub(crate) fn is_running(&mut self) -> bool {
        matches!(self.poll_exit(), Ok(None))
    }

    /// Called only after the authoring window has been created.
    pub fn start_runtime_attach(&mut self) {
        let Some(prepared) = self.prepared_attach.take() else {
            return;
        };
        match prepared.start() {
            Ok(attach) => self.runtime_attach = attach,
            Err(error) => eprintln!("Native runtime attach unavailable: {error:#}"),
        }
    }

    pub fn base_url(&self) -> String {
        match self.window_bridge.as_ref() {
            Some(bridge) => bridge.web_url(),
            None => format!("http://127.0.0.1:{}/", self.port),
        }
    }

    pub(crate) fn local_compute_operator_capability(&self) -> String {
        self.local_compute_operator_capability.clone()
    }

    pub(crate) fn window_bridge_bootstrap(&self) -> Option<WindowBridgeSessionBootstrap> {
        self.window_bridge
            .as_ref()
            .map(LocalAuthorizedWindowBridge::session_bootstrap)
    }

    pub fn ui_url(&self) -> String {
        format!(
            "{}workspace/?fullmag_api_instance={}",
            self.base_url(),
            self.api_instance_id
        )
    }

    fn wait_healthy(
        &mut self,
        expected_instance_id: &str,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let deadline = Instant::now() + HEALTH_TIMEOUT;
        while Instant::now() < deadline {
            if cancel.load(Ordering::Acquire) {
                return Err("application is shutting down".to_string());
            }
            match self.poll_exit() {
                Ok(Some(status)) => {
                    return Err(format!("fullmag-api exited early with status {status}"))
                }
                Ok(None) => {}
                Err(error) => return Err(format!("cannot observe fullmag-api: {error}")),
            }
            if probe_loopback_health_matches_instance(
                self.port,
                expected_instance_id,
                Duration::from_millis(500),
            ) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        Err(format!(
            "fullmag-api did not become healthy with expected x-fullmag-api-instance '{expected_instance_id}' on :{} within {}s",
            self.port,
            HEALTH_TIMEOUT.as_secs()
        ))
    }
}

impl Drop for ApiSidecar {
    fn drop(&mut self) {
        drop(self.window_bridge.take());
        // The observer must finish before its pinned API is terminated.
        drop(self.runtime_attach.take());
        // Signal the owned group before reaping the leader. A second signal
        // after reaping could hit an unrelated process group with the same ID.
        self.tree
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .kill();
        let _ = self.child.wait();
    }
}

fn poll_owned_child(
    child: &mut Child,
    tree: &SharedProcessTree,
) -> std::io::Result<Option<ExitStatus>> {
    // Shutdown cannot signal the same group while we check or reap its leader.
    tree.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .poll_exit(child)
}

fn build_sidecar_api_command(
    api_exe: &std::path::Path,
    repo_root: &std::path::Path,
    state_root: &std::path::Path,
    port: u16,
    expected_api_instance_id: &str,
    local_compute_operator_capability: &str,
    web_static_dir: Option<&std::path::Path>,
) -> Result<Command, String> {
    // Match WorkspaceHost even when runtime state lives elsewhere (e.g.
    // LocalAppData vs Roaming on Windows). Resolve before changing child cwd.
    let database = fullmag_workspace::default_database_path().map_err(|e| e.to_string())?;
    let database = if database.is_absolute() {
        database
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(database)
    };
    let workspace_dir = database.parent().ok_or("missing workspace directory")?;
    let mut cmd = Command::new(api_exe);
    cmd.current_dir(repo_root)
        .env_remove("FULLMAG_API_INSTANCE_ID")
        .env("FULLMAG_API_PORT", port.to_string())
        .env("FULLMAG_API_BIND_IP", "127.0.0.1")
        .env("FULLMAG_API_INSTANCE_ID", expected_api_instance_id)
        .env(
            "FULLMAG_API_CORS_ALLOWED_ORIGIN",
            format!("http://127.0.0.1:{port}"),
        )
        .env(
            "FULLMAG_LOCAL_COMPUTE_OPERATOR_TOKEN",
            local_compute_operator_capability,
        )
        .env("FULLMAG_REPO_ROOT", repo_root)
        .env("FULLMAG_WORKSPACE_STATE_DIR", workspace_dir)
        .env("FULLMAG_STATE_ROOT", state_root);

    if let Some(dir) = web_static_dir {
        cmd.env("FULLMAG_WEB_STATIC_DIR", dir);
    }

    configure_native_library_env(&mut cmd, repo_root, api_exe);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }

    Ok(cmd)
}

fn find_api_binary() -> Option<PathBuf> {
    find_named_binary("fullmag-api")
}

/// The `fullmag` command line, found the way the API sidecar is.
pub(crate) fn find_cli_binary() -> Option<PathBuf> {
    find_named_binary("fullmag")
}

/// The repository (or install) root and the runtime state root that processes
/// started from `exe` share with the API sidecar.
pub(crate) fn runtime_roots(exe: &std::path::Path) -> Result<(PathBuf, PathBuf), String> {
    let repo_root = discover_repo_root(exe);
    let state_root = sidecar_state_root(
        &repo_root,
        std::env::var_os("FULLMAG_STATE_ROOT").map(PathBuf::from),
    )?;
    Ok((repo_root, state_root))
}

fn find_named_binary(stem: &str) -> Option<PathBuf> {
    let self_exe = std::env::current_exe().ok()?;
    let self_dir = self_exe.parent()?;
    let name = format!("{stem}{EXE_SUFFIX}");

    let mut candidates: Vec<PathBuf> = vec![self_dir.join(&name)];

    if let Some(root) = packaged_install_root(&self_exe) {
        candidates.push(root.join("bin").join(&name));
        candidates.push(root.join(".fullmag").join("local").join("bin").join(&name));
    }

    // Walk up to find repo root and add target directories
    if let Some(root) = find_repo_root_from(&self_exe) {
        for profile in ["release", "debug"] {
            candidates.push(root.join("target").join(profile).join(&name));
            #[cfg(windows)]
            candidates.push(
                root.join("target")
                    .join("x86_64-pc-windows-msvc")
                    .join(profile)
                    .join(&name),
            );
        }
        candidates.push(root.join(".fullmag").join("local").join("bin").join(&name));
    }

    candidates.into_iter().find(|p| p.is_file())
}

fn find_repo_root_from(start: &std::path::Path) -> Option<PathBuf> {
    if let Ok(root) = std::env::var("FULLMAG_REPO_ROOT") {
        return Some(PathBuf::from(root));
    }
    let mut dir = start.parent();
    while let Some(d) = dir {
        if d.join("AGENTS.md").is_file()
            || d.join("Cargo.toml").is_file()
            || packaged_root_marker(d)
        {
            return Some(d.to_path_buf());
        }
        dir = d.parent();
    }
    None
}

pub(crate) fn packaged_install_root(start: &std::path::Path) -> Option<PathBuf> {
    let bin_dir = start.parent()?;
    if !bin_dir
        .file_name()?
        .to_string_lossy()
        .eq_ignore_ascii_case("bin")
    {
        return None;
    }
    let install_root = bin_dir.parent()?.to_path_buf();
    packaged_root_marker(&install_root).then_some(install_root)
}

fn packaged_root_marker(root: &std::path::Path) -> bool {
    root.join(".fullmag").is_dir() || root.join("web").join("index.html").is_file()
}

fn discover_repo_root(api_exe: &std::path::Path) -> PathBuf {
    // The installed executable owns asset discovery, even if a shell still
    // carries a development checkout override.
    if let Some(root) = packaged_install_root(api_exe)
        .filter(|root| root.join("release-manifest.json").is_file())
        .or_else(|| fullmag_runtime_control::python_runtime::packaged_windows_root(api_exe))
    {
        return root;
    }
    if let Ok(root) = std::env::var("FULLMAG_REPO_ROOT") {
        return PathBuf::from(root);
    }
    find_repo_root_from(api_exe).unwrap_or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|e| find_repo_root_from(&e))
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
    })
}

fn sidecar_state_root(
    repo_root: &std::path::Path,
    configured: Option<PathBuf>,
) -> Result<PathBuf, String> {
    if let Some(root) =
        fullmag_runtime_control::python_runtime::validated_state_override(configured)
            .map_err(|error| error.to_string())?
    {
        return Ok(root);
    }
    #[cfg(target_os = "linux")]
    if repo_root.join("release-manifest.json").is_file() {
        return fullmag_workspace::state_dir().map_err(|error| error.to_string());
    }
    fullmag_runtime_control::python_runtime::packaged_windows_state_root(repo_root)
        .map(|root| root.unwrap_or_else(|| repo_root.join(".fullmag")))
        .map_err(|error| format!("Windows package state directory unavailable: {error}"))
}

fn resolve_web_static_dir(repo_root: &std::path::Path) -> Option<PathBuf> {
    let candidates = [
        repo_root.join(".fullmag").join("local").join("web"),
        repo_root.join("web"),
        repo_root.join("share").join("control-room"),
        repo_root.join("apps").join("control-room").join("out"),
        repo_root.join("apps").join("web").join("out"),
    ];
    candidates
        .into_iter()
        .find(|p| p.join("index.html").is_file())
}

#[cfg(test)]
mod tests {
    use super::{packaged_install_root, sidecar_state_root, SidecarHost};

    fn owned_test_command() -> std::process::Command {
        let mut command = if cfg!(windows) {
            let mut command = std::process::Command::new("cmd");
            command.args(["/C", "ping -n 30 127.0.0.1 >nul"]);
            command
        } else {
            let mut command = std::process::Command::new("sleep");
            command.arg("30");
            command
        };
        command.stdin(std::process::Stdio::null());
        crate::script_run_process::configure(&mut command);
        command
    }

    #[test]
    fn sidecar_host_shutdown_cancels_pending_and_rejects_late_spawn() {
        let host = SidecarHost::default();
        let (mut child, _) = host.spawn_pending(&mut owned_test_command()).unwrap();
        assert!(host.spawn_pending(&mut owned_test_command()).is_err());
        host.shutdown();
        assert!(host.is_shutting_down());
        assert!(host
            .cancel_flag()
            .load(std::sync::atomic::Ordering::Acquire));
        assert!(child.wait().is_ok());
        assert!(host.spawn_pending(&mut owned_test_command()).is_err());
        host.shutdown();
    }

    #[test]
    fn failed_spawn_and_failed_boot_allow_a_new_attempt() {
        let host = SidecarHost::default();
        let missing = tempfile::tempdir().unwrap();
        let mut invalid = std::process::Command::new(missing.path().join("missing-api"));
        assert!(host.spawn_pending(&mut invalid).is_err());
        let (mut child, _) = host.spawn_pending(&mut owned_test_command()).unwrap();
        host.clear_failed_boot();
        assert!(child.wait().is_ok());
        assert!(!host.is_shutting_down());
        let (mut retry, _) = host.spawn_pending(&mut owned_test_command()).unwrap();
        host.clear_failed_boot();
        assert!(retry.wait().is_ok());
    }

    #[test]
    fn shutdown_owns_and_reaps_the_installed_sidecar() {
        let host = SidecarHost::default();
        let (child, tree) = host.spawn_pending(&mut owned_test_command()).unwrap();
        let sidecar = super::ApiSidecar {
            child,
            tree,
            exit_status: None,
            port: 0,
            api_instance_id: String::new(),
            local_compute_operator_capability: String::new(),
            window_bridge: None,
            prepared_attach: None,
            runtime_attach: None,
        };
        assert!(host.install_live(sidecar).is_ok());
        assert!(host.is_running());
        host.shutdown();
        assert!(!host.is_running());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn exited_leader_is_observed_before_reaping_and_group_is_disarmed() {
        let host = SidecarHost::default();
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "exit 7"]);
        crate::script_run_process::configure(&mut command);
        let (mut child, tree) = host.spawn_pending(&mut command).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let status = loop {
            let status = super::poll_owned_child(&mut child, &tree).unwrap();
            if status.is_some() {
                break status.unwrap();
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(status.code(), Some(7));
        assert!(!tree.lock().unwrap().is_armed());
        // Repeated cleanup must not signal the now reusable numeric group ID.
        host.clear_failed_boot();
    }

    #[test]
    #[cfg(not(windows))]
    fn disarmed_group_never_signals_on_kill_or_drop() {
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "exit 0"]);
        crate::script_run_process::configure(&mut command);
        let mut child = command.spawn().unwrap();
        let tree = crate::script_run_process::ProcessTree::adopt(&child).unwrap();
        child.wait().unwrap();
        tree.disarm_after_reap();
        assert!(!tree.is_armed());
        tree.kill();
        assert!(!tree.is_armed());
    }

    #[test]
    fn explicit_state_root_is_shared_with_the_api() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("user-state");
        assert_eq!(
            sidecar_state_root(root.path(), Some(state.clone())).unwrap(),
            state
        );
    }

    #[test]
    fn relative_state_override_is_rejected_before_creating_logs() {
        let root = tempfile::tempdir().unwrap();
        assert!(sidecar_state_root(root.path(), Some("relative-state".into())).is_err());
        assert!(!root.path().join(".fullmag/logs").exists());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn portable_linux_install_keeps_mutable_state_outside_the_package() {
        let install = tempfile::tempdir().unwrap();
        std::fs::write(install.path().join("release-manifest.json"), "{}").unwrap();
        assert_eq!(
            sidecar_state_root(install.path(), None).unwrap(),
            fullmag_workspace::state_dir().unwrap()
        );
    }

    #[test]
    fn source_checkout_uses_its_existing_state_directory() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            sidecar_state_root(root.path(), None).unwrap(),
            root.path().join(".fullmag")
        );
    }

    #[test]
    fn packaged_install_root_is_derived_from_bin_executable() {
        let root = std::env::temp_dir().join(format!(
            "fullmag-desktop-packaged-root-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::create_dir_all(root.join(".fullmag")).unwrap();

        assert_eq!(
            packaged_install_root(&root.join("bin").join("fullmag-ui")),
            Some(root.clone())
        );
        assert_eq!(
            packaged_install_root(&root.join("target").join("fullmag-ui")),
            None
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sidecar_command_sets_pre_generated_api_instance_id_and_health_probe_rejects_rogue_uuid() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;
        use std::time::Duration;

        let root = tempfile::tempdir().unwrap();
        let state = root.path().join(".fullmag");
        let api_exe = root.path().join("fullmag-api");
        let expected_uuid = "11111111-1111-4111-8111-111111111111";
        let rogue_uuid = "22222222-2222-4222-8222-222222222222";

        let cmd = super::build_sidecar_api_command(
            &api_exe,
            root.path(),
            &state,
            8089,
            expected_uuid,
            "local-op-cap",
            None,
        )
        .unwrap();
        let database = fullmag_workspace::default_database_path().unwrap();
        assert!(cmd.get_envs().any(|(key, value)| {
            key == "FULLMAG_WORKSPACE_STATE_DIR"
                && value == database.parent().map(std::path::Path::as_os_str)
        }));
        let envs: Vec<(String, Option<String>)> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|val| val.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert!(envs
            .iter()
            .any(|(k, v)| k == "FULLMAG_API_INSTANCE_ID" && v.as_deref() == Some(expected_uuid)));
        assert!(envs
            .iter()
            .any(|(k, v)| k == "FULLMAG_API_PORT" && v.as_deref() == Some("8089")));

        // A rogue listener advertising a different canonical UUID must be rejected!
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for response_uuid in [rogue_uuid, expected_uuid] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let body = r#"{"status":"ok","service":"fullmag-api"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {response_uuid}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        assert!(
            !super::probe_loopback_health_matches_instance(
                port,
                expected_uuid,
                Duration::from_secs(1)
            ),
            "rogue UUID on /healthz must be rejected instead of adopted"
        );
        assert!(
            super::probe_loopback_health_matches_instance(
                port,
                expected_uuid,
                Duration::from_secs(1)
            ),
            "matching launcher-generated UUID on /healthz must succeed"
        );
        server.join().unwrap();
    }
}

fn find_free_port() -> Option<u16> {
    CANDIDATE_PORTS
        .iter()
        .copied()
        .find(|&port| TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).is_ok())
}

/// Set PATH / LD_LIBRARY_PATH so fullmag-api can find native shared libraries.
fn configure_native_library_env(
    cmd: &mut Command,
    repo_root: &std::path::Path,
    api_exe: &std::path::Path,
) {
    let mut lib_dirs: Vec<OsString> = Vec::new();

    // Sibling directory of the API binary
    if let Some(dir) = api_exe.parent() {
        lib_dirs.push(dir.into());
    }

    // native/build/lib if present
    let native_lib = repo_root.join("native").join("build").join("lib");
    if native_lib.is_dir() {
        lib_dirs.push(native_lib.into());
    }

    if lib_dirs.is_empty() {
        return;
    }

    #[cfg(windows)]
    {
        let mut path = std::env::var_os("PATH").unwrap_or_default();
        for dir in &lib_dirs {
            if !path.is_empty() {
                path.push(";");
            }
            path.push(dir);
        }
        cmd.env("PATH", path);
    }

    #[cfg(unix)]
    {
        let mut ld = std::env::var_os("LD_LIBRARY_PATH").unwrap_or_default();
        for dir in &lib_dirs {
            if !ld.is_empty() {
                ld.push(":");
            }
            ld.push(dir);
        }
        cmd.env("LD_LIBRARY_PATH", ld);
    }
}
