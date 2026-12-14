// FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

//! `fullmag serve` launcher and process supervisor for local, remote, and
//! remote-controlled (PCSS / HPC) deployments.

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use fullmag_runtime_control::local_resources::{application_service_config, LocalCpuCapacity};
use fullmag_session::runtime_service::{RuntimeServiceConfig, RuntimeServiceOwnerDescriptor};
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command as ProcessCommand, Stdio};
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

mod slurm;

use crate::args::{ServeCli, ServeModeArg};
use crate::control_room;

const DEFAULT_API_PORT: u16 = 8081;
const DEFAULT_MAX_UPLOAD_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB
const MIN_MAX_UPLOAD_BYTES: u64 = 1024 * 1024; // 1 MiB
const MAX_MAX_UPLOAD_BYTES: u64 = 16 * 1024 * 1024 * 1024; // 16 GiB
const GENERATED_TOKEN_BYTES: usize = 32; // 256 bits
const RUNTIME_SERVICE_DRAIN_TIMEOUT_SECS: u64 = 15;
#[cfg(unix)]
const CHILD_GRACEFUL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(windows)]
const EXE_SUFFIX: &str = ".exe";
#[cfg(not(windows))]
const EXE_SUFFIX: &str = "";

#[cfg(unix)]
static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn handle_shutdown_signal(_sig: libc::c_int) {
    SHUTDOWN_REQUESTED.store(true, Ordering::Release);
}

#[cfg(unix)]
fn install_signal_handlers() {
    SHUTDOWN_REQUESTED.store(false, Ordering::Release);
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handle_shutdown_signal as *const () as libc::sighandler_t;
        libc::sigemptyset(&mut action.sa_mask);
        action.sa_flags = 0;
        let _ = libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut());
        let _ = libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut());
    }
}

#[cfg(not(unix))]
fn install_signal_handlers() {}

#[cfg(unix)]
fn shutdown_requested() -> bool {
    SHUTDOWN_REQUESTED.load(Ordering::Acquire)
}

#[cfg(not(unix))]
fn shutdown_requested() -> bool {
    false
}

enum AuthResolution {
    Bearer {
        token: String,
        source_label: String,
        generated: bool,
    },
    InsecureNoAuth,
    LoopbackNoAuth,
}

impl AuthResolution {
    fn summary_label(&self) -> String {
        match self {
            Self::Bearer { source_label, .. } => format!("bearer ({source_label})"),
            Self::InsecureNoAuth => "insecure-no-auth".to_string(),
            Self::LoopbackNoAuth => "none (loopback)".to_string(),
        }
    }

    fn token(&self) -> Option<&str> {
        match self {
            Self::Bearer { token, .. } => Some(token.as_str()),
            Self::InsecureNoAuth | Self::LoopbackNoAuth => None,
        }
    }
}

struct SupervisedRuntimeService {
    config_path: PathBuf,
    config: RuntimeServiceConfig,
    owner: RuntimeServiceOwnerDescriptor,
    owned_by_supervisor: bool,
}

impl SupervisedRuntimeService {
    fn drain_if_owned(&self) {
        if !self.owned_by_supervisor {
            return;
        }
        eprintln!("[fullmag serve] draining supervised fullmag-runtime-service ...");
        match crate::runtime_service_client::drain_confirmed(
            &self.owner,
            &self.config,
            RUNTIME_SERVICE_DRAIN_TIMEOUT_SECS,
        ) {
            Ok(_) => eprintln!("[fullmag serve] fullmag-runtime-service drained cleanly"),
            Err(error) => eprintln!(
                "[fullmag serve] warning: fullmag-runtime-service drain returned: {error:#}"
            ),
        }
    }
}

struct ServeLaunchPlan {
    api_bin: PathBuf,
    runtime_root: PathBuf,
    mode: ServeModeArg,
    bind_ip: IpAddr,
    port: u16,
    data_root: PathBuf,
    extra_data_roots: Vec<PathBuf>,
    state_root: Option<PathBuf>,
    workspace_state_dir: Option<PathBuf>,
    static_web_dir: Option<PathBuf>,
    auth: AuthResolution,
    allow_insecure_no_auth: bool,
    cors_allow_origins: Option<String>,
    max_upload_bytes: u64,
}

pub(crate) fn run(cli: ServeCli) -> Result<()> {
    // 1. Validate conflicting or invalid flags before touching disk or spawning children.
    if cli.mode == ServeModeArg::RemoteControlled && cli.static_web_dir.is_some() {
        bail!(
            "--static-web-dir cannot be used with --mode remote-controlled \
             (static WebUI is always disabled in remote-controlled mode)"
        );
    }
    if cli.generate_auth_token && cli.allow_insecure_no_auth {
        bail!("--generate-auth-token cannot be combined with --allow-insecure-no-auth");
    }
    validate_env_var_name(&cli.auth_token_env)?;

    let bind_ip = resolve_bind_ip(cli.mode, cli.bind.as_deref())?;
    let port = resolve_port(cli.port)?;
    let max_upload_bytes = resolve_max_upload_bytes(cli.max_upload_bytes)?;
    let allow_insecure_no_auth =
        cli.allow_insecure_no_auth || env_flag_enabled("FULLMAG_ALLOW_INSECURE_NO_AUTH");
    let auth = resolve_auth(
        cli.mode,
        bind_ip,
        &cli.auth_token_env,
        cli.generate_auth_token,
        allow_insecure_no_auth,
    )?;

    let data_root = resolve_data_root(cli.mode, cli.data_root.as_deref())?;
    let extra_data_roots = resolve_extra_data_roots(&cli.extra_data_roots)?;
    let static_web_dir = resolve_static_web_dir(cli.mode, cli.static_web_dir.as_deref())?;
    let cors_allow_origins = cli
        .cors_allow_origins
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| non_empty_env("FULLMAG_CORS_ALLOW_ORIGINS"));

    let explicit_state_root = cli
        .state_root
        .as_deref()
        .map(normalize_absolute_path)
        .transpose()?;
    let explicit_workspace_state_dir = cli
        .workspace_state_dir
        .as_deref()
        .map(normalize_absolute_path)
        .transpose()?;

    // 2. Locate fullmag-api binary before emitting generated tokens or starting helpers.
    let self_exe = std::env::current_exe().context("failed to resolve current fullmag executable")?;
    let repo_root = control_room::repo_root();
    let runtime_root = packaged_install_root(&self_exe).unwrap_or_else(|| repo_root.clone());
    let api_bin = find_sibling_or_repo_binary(&self_exe, &runtime_root, &repo_root, "fullmag-api")?;

    // 3. Supervise fullmag-runtime-service by default (opt-out via --no-runtime-service).
    let mut effective_state_root = explicit_state_root.clone();
    if fullmag_session::slurm_allocation::requested_device()?.is_some()
        && (cli.mode == ServeModeArg::Local
            || cli.no_runtime_service
            || explicit_state_root.is_none()
            || non_empty_env("FULLMAG_RUNTIME_SERVICE_CONFIG").is_some())
    {
        bail!("Slurm serving requires supervised remote mode, explicit --state-root and no external runtime configuration");
    }
    let supervised_runtime = if cli.no_runtime_service {
        None
    } else {
        let (service, chosen_state_root) = ensure_supervised_runtime_service(
            cli.mode,
            &runtime_root,
            explicit_state_root.as_deref(),
        )?;
        if effective_state_root.is_none() {
            effective_state_root = chosen_state_root;
        }
        Some(service)
    };

    let effective_workspace_state_dir = explicit_workspace_state_dir.or_else(|| {
        if std::env::var_os("FULLMAG_WORKSPACE_STATE_DIR").is_some() {
            None
        } else {
            effective_state_root.clone()
        }
    });

    let plan = ServeLaunchPlan {
        api_bin,
        runtime_root,
        mode: cli.mode,
        bind_ip,
        port,
        data_root,
        extra_data_roots,
        state_root: effective_state_root,
        workspace_state_dir: effective_workspace_state_dir,
        static_web_dir,
        auth,
        allow_insecure_no_auth,
        cors_allow_origins,
        max_upload_bytes,
    };

    // 4. Emit generated bearer token exactly once (stderr or 0600 file), never repeating it.
    if let AuthResolution::Bearer {
        token,
        generated: true,
        ..
    } = &plan.auth
    {
        if let Some(token_file) = cli.auth_token_file.as_deref() {
            let resolved_file = normalize_absolute_path(token_file)?;
            write_token_file_0600(&resolved_file, token)?;
            eprintln!(
                "[fullmag serve] generated 256-bit bearer auth token written to {} (mode 0600)",
                resolved_file.display()
            );
        } else {
            eprintln!("[fullmag serve] generated 256-bit bearer auth token (printed once): {token}");
        }
    }

    // 5. Print startup diagnostic block (without echoing the auth secret).
    print_startup_summary(&plan, supervised_runtime.as_ref());

    // 6. Install SIGINT/SIGTERM handlers and launch fullmag-api.
    install_signal_handlers();

    let mut api_child = match spawn_serve_api(
        &plan,
        supervised_runtime
            .as_ref()
            .map(|service| service.config_path.as_path()),
    ) {
        Ok(child) => child,
        Err(error) => {
            if let Some(service) = &supervised_runtime {
                service.drain_if_owned();
            }
            return Err(error);
        }
    };

    // 7. Supervise until fullmag-api exits or a shutdown signal arrives.
    let exit_result = loop {
        if shutdown_requested() {
            eprintln!("[fullmag serve] shutdown signal received; stopping services ...");
            terminate_child_gracefully(&mut api_child);
            break Ok(());
        }
        match api_child
            .try_wait()
            .context("failed to poll fullmag-api child process")?
        {
            Some(status) if status.success() => break Ok(()),
            Some(status) => break Err(anyhow!("fullmag-api exited with status {status}")),
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };

    if let Some(service) = &supervised_runtime {
        service.drain_if_owned();
    }

    exit_result
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn validate_env_var_name(name: &str) -> Result<()> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.contains('=') || trimmed.contains('\0') {
        bail!("--auth-token-env must be a valid non-empty environment variable name");
    }
    Ok(())
}

fn env_flag_enabled(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .map(|raw| matches!(raw.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false)
}

fn resolve_bind_ip(mode: ServeModeArg, cli_bind: Option<&str>) -> Result<IpAddr> {
    if let Some(raw) = cli_bind {
        return raw
            .trim()
            .parse::<IpAddr>()
            .with_context(|| format!("--bind must be a valid IPv4 or IPv6 address, got '{raw}'"));
    }
    if let Some(trimmed) = non_empty_env("FULLMAG_API_BIND_IP") {
        return trimmed.parse::<IpAddr>().with_context(|| {
            format!("FULLMAG_API_BIND_IP must be a valid IPv4 or IPv6 address, got '{trimmed}'")
        });
    }
    let default_ip = match mode {
        ServeModeArg::Local => "127.0.0.1",
        ServeModeArg::Remote | ServeModeArg::RemoteControlled => "0.0.0.0",
    };
    Ok(default_ip.parse::<IpAddr>().expect("valid static default IP"))
}

fn resolve_port(cli_port: Option<u16>) -> Result<u16> {
    let port = if let Some(port) = cli_port {
        port
    } else if let Some(trimmed) = non_empty_env("FULLMAG_API_PORT") {
        trimmed
            .parse::<u16>()
            .with_context(|| format!("FULLMAG_API_PORT must be a valid TCP port, got '{trimmed}'"))?
    } else {
        DEFAULT_API_PORT
    };
    if port == 0 {
        bail!("--port must be between 1 and 65535");
    }
    Ok(port)
}

fn resolve_max_upload_bytes(cli_value: Option<u64>) -> Result<u64> {
    let value = if let Some(bytes) = cli_value {
        bytes
    } else if let Some(trimmed) = non_empty_env("FULLMAG_MAX_UPLOAD_BYTES") {
        trimmed.parse::<u64>().with_context(|| {
            format!("FULLMAG_MAX_UPLOAD_BYTES must be an integer byte count, got '{trimmed}'")
        })?
    } else {
        DEFAULT_MAX_UPLOAD_BYTES
    };
    if !(MIN_MAX_UPLOAD_BYTES..=MAX_MAX_UPLOAD_BYTES).contains(&value) {
        bail!(
            "--max-upload-bytes must be between {MIN_MAX_UPLOAD_BYTES} (1 MiB) \
             and {MAX_MAX_UPLOAD_BYTES} (16 GiB), got {value}"
        );
    }
    Ok(value)
}

fn resolve_auth(
    mode: ServeModeArg,
    bind_ip: IpAddr,
    auth_token_env: &str,
    generate_auth_token: bool,
    allow_insecure_no_auth: bool,
) -> Result<AuthResolution> {
    if generate_auth_token {
        return Ok(AuthResolution::Bearer {
            token: generate_256bit_token()?,
            source_label: "generated".to_string(),
            generated: true,
        });
    }
    if let Some(token) = non_empty_env(auth_token_env.trim()) {
        return Ok(AuthResolution::Bearer {
            token,
            source_label: format!("env:{auth_token_env}"),
            generated: false,
        });
    }
    if mode != ServeModeArg::Local && !bind_ip.is_loopback() && !allow_insecure_no_auth {
        bail!(
            "refusing to start `fullmag serve --mode {}` on non-loopback address {bind_ip} without authentication. \
             Set {auth_token_env}, pass --generate-auth-token, bind to 127.0.0.1, or pass --allow-insecure-no-auth \
             (only behind a trusted authenticating reverse proxy).",
            mode.as_str()
        );
    }
    Ok(if allow_insecure_no_auth {
        AuthResolution::InsecureNoAuth
    } else {
        AuthResolution::LoopbackNoAuth
    })
}

fn generate_256bit_token() -> Result<String> {
    let mut bytes = [0u8; GENERATED_TOKEN_BYTES];
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut urandom =
            fs::File::open("/dev/urandom").context("failed to open /dev/urandom for auth token")?;
        urandom
            .read_exact(&mut bytes)
            .context("failed to read 32 random bytes from /dev/urandom")?;
    }
    #[cfg(not(unix))]
    {
        use sha2::{Digest, Sha256};
        // Three UUIDv4 values provide 366 bits of OS CSPRNG entropy via getrandom;
        // SHA-256 condenses them into a uniform 256-bit secret.
        let mut hasher = Sha256::new();
        for _ in 0..3 {
            hasher.update(uuid::Uuid::new_v4().as_bytes());
        }
        bytes.copy_from_slice(&hasher.finalize());
    }
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn write_token_file_0600(path: &Path, token: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| {
            format!("failed to create parent directory for {}", path.display())
        })?;
    }
    if fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        bail!("refusing to write auth token to symlink path {}", path.display());
    }

    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }

    let mut file = options
        .open(path)
        .with_context(|| format!("failed to open auth token file {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .with_context(|| format!("failed to set 0600 permissions on {}", path.display()))?;
    }
    file.write_all(token.as_bytes())
        .and_then(|_| file.write_all(b"\n"))
        .and_then(|_| file.sync_all())
        .with_context(|| format!("failed to write auth token file {}", path.display()))?;
    Ok(())
}

fn normalize_absolute_path(raw: &Path) -> Result<PathBuf> {
    if raw.as_os_str().is_empty() {
        bail!("path argument must not be empty");
    }
    if raw.components().any(|c| matches!(c, Component::ParentDir)) {
        bail!("path must not contain parent traversal ('..'): {}", raw.display());
    }
    let resolved = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        std::env::current_dir()
            .context("failed to determine current working directory")?
            .join(raw)
    };
    if resolved.components().any(|c| matches!(c, Component::ParentDir)) {
        bail!("resolved path must not contain parent traversal ('..'): {}", resolved.display());
    }
    Ok(resolved)
}

fn resolve_data_root(mode: ServeModeArg, cli_data_root: Option<&Path>) -> Result<PathBuf> {
    let candidate = if let Some(path) = cli_data_root {
        normalize_absolute_path(path)?
    } else if let Some(trimmed) = non_empty_env("FULLMAG_DATA_ROOT") {
        let env_path = PathBuf::from(&trimmed);
        if !env_path.is_absolute() {
            bail!("FULLMAG_DATA_ROOT must be an absolute path, got '{trimmed}'");
        }
        normalize_absolute_path(&env_path)?
    } else {
        default_data_root(mode)?
    };

    fs::create_dir_all(&candidate)
        .with_context(|| format!("failed to prepare data root {}", candidate.display()))?;
    let canonical = fs::canonicalize(&candidate)
        .with_context(|| format!("failed to canonicalize data root {}", candidate.display()))?;
    if !canonical.is_dir() {
        bail!("data root is not a directory: {}", canonical.display());
    }
    Ok(canonical)
}

fn default_data_root(mode: ServeModeArg) -> Result<PathBuf> {
    let cwd = std::env::current_dir().ok();
    let home = home_directory();
    match mode {
        ServeModeArg::Remote | ServeModeArg::RemoteControlled => {
            if let Some(pwd) = cwd.as_deref() {
                if is_usable_default_remote_pwd(pwd) {
                    return Ok(pwd.to_path_buf());
                }
            }
            home.or(cwd)
                .context("failed to determine default data root from $PWD or $HOME")
        }
        ServeModeArg::Local => home
            .or(cwd)
            .context("failed to determine default data root from $HOME or $PWD"),
    }
}

fn home_directory() -> Option<PathBuf> {
    #[cfg(windows)]
    let keys = ["USERPROFILE", "HOME"];
    #[cfg(not(windows))]
    let keys = ["HOME"];
    keys.into_iter().find_map(|key| {
        let path = PathBuf::from(std::env::var_os(key)?);
        (path.is_absolute() && path.is_dir()).then_some(path)
    })
}

fn is_usable_default_remote_pwd(pwd: &Path) -> bool {
    if !pwd.is_absolute() || !pwd.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        if pwd == Path::new("/") {
            return false;
        }
        const SYSTEM_PREFIXES: &[&str] = &[
            "/opt", "/usr", "/etc", "/var", "/bin", "/sbin", "/lib", "/lib64", "/proc", "/sys",
            "/dev", "/run",
        ];
        if SYSTEM_PREFIXES.iter().any(|prefix| pwd.starts_with(prefix)) {
            return false;
        }
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let Ok(c_path) = CString::new(pwd.as_os_str().as_bytes()) else {
            return false;
        };
        unsafe { libc::access(c_path.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
    }
    #[cfg(not(unix))]
    {
        fs::metadata(pwd)
            .map(|meta| meta.is_dir() && !meta.permissions().readonly())
            .unwrap_or(false)
    }
}

fn resolve_extra_data_roots(cli_roots: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let raw_roots: Vec<PathBuf> = if !cli_roots.is_empty() {
        cli_roots.to_vec()
    } else if let Some(env_raw) = non_empty_env("FULLMAG_EXTRA_DATA_ROOTS") {
        let sep = if cfg!(windows) { ';' } else { ':' };
        env_raw
            .split(sep)
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(PathBuf::from)
            .collect()
    } else {
        Vec::new()
    };

    let mut resolved = Vec::with_capacity(raw_roots.len());
    for raw in raw_roots {
        let abs = normalize_absolute_path(&raw)?;
        let canonical = fs::canonicalize(&abs).with_context(|| {
            format!("extra data root does not exist: {}", abs.display())
        })?;
        if !canonical.is_dir() {
            bail!("extra data root is not a directory: {}", canonical.display());
        }
        if !resolved.contains(&canonical) {
            resolved.push(canonical);
        }
    }
    Ok(resolved)
}

fn resolve_static_web_dir(mode: ServeModeArg, cli_dir: Option<&Path>) -> Result<Option<PathBuf>> {
    if mode == ServeModeArg::RemoteControlled {
        return Ok(None);
    }
    if let Some(dir) = cli_dir {
        let abs = normalize_absolute_path(dir)?;
        let canonical = fs::canonicalize(&abs).with_context(|| {
            format!("--static-web-dir does not exist: {}", abs.display())
        })?;
        if !canonical.is_dir() {
            bail!("--static-web-dir is not a directory: {}", canonical.display());
        }
        return Ok(Some(canonical));
    }
    Ok(non_empty_env("FULLMAG_WEB_STATIC_DIR").map(PathBuf::from))
}

fn packaged_install_root(self_exe: &Path) -> Option<PathBuf> {
    let bin_dir = self_exe.parent()?;
    if !bin_dir.file_name()?.to_string_lossy().eq_ignore_ascii_case("bin") {
        return None;
    }
    let install_root = bin_dir.parent()?.to_path_buf();
    (install_root.join(".fullmag").is_dir()
        || install_root.join("web").is_dir()
        || fullmag_runtime_control::python_runtime::packaged_windows_python(&install_root)
            .is_some())
    .then_some(install_root)
}

fn find_sibling_or_repo_binary(
    self_exe: &Path,
    runtime_root: &Path,
    repo_root: &Path,
    binary_stem: &str,
) -> Result<PathBuf> {
    let binary_name = format!("{binary_stem}{EXE_SUFFIX}");
    let candidates = [
        self_exe.with_file_name(&binary_name),
        runtime_root.join("bin").join(&binary_name),
        runtime_root.join(".fullmag").join("local").join("bin").join(&binary_name),
        repo_root.join(".fullmag").join("local").join("bin").join(&binary_name),
    ];
    if let Some(found) = candidates.into_iter().find(|candidate| candidate.is_file()) {
        return Ok(found);
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(&binary_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    bail!(
        "{binary_name} binary was not found beside {} or in PATH; \
         build {binary_stem} before running `fullmag serve`",
        self_exe.display()
    )
}

fn default_local_state_candidates(mode: ServeModeArg, runtime_root: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(env_state) = non_empty_env("FULLMAG_STATE_ROOT") {
        candidates.push(PathBuf::from(env_state));
    }
    if mode == ServeModeArg::Local && candidates.is_empty() {
        candidates.push(control_room::runtime_state_root(runtime_root));
    }
    if let Some(slurm_tmp) = non_empty_env("SLURM_TMPDIR") {
        candidates.push(PathBuf::from(slurm_tmp).join("fullmag-state"));
    }
    #[cfg(unix)]
    {
        let uid = unsafe { libc::geteuid() };
        candidates.push(std::env::temp_dir().join(format!("fullmag-state-{uid}")));
    }
    #[cfg(not(unix))]
    {
        candidates.push(std::env::temp_dir().join("fullmag-state"));
    }
    candidates
}

fn ensure_supervised_runtime_service(
    mode: ServeModeArg,
    runtime_root: &Path,
    explicit_state_root: Option<&Path>,
) -> Result<(SupervisedRuntimeService, Option<PathBuf>)> {
    if let Some(existing_cfg) = non_empty_env("FULLMAG_RUNTIME_SERVICE_CONFIG") {
        let config_path = normalize_absolute_path(Path::new(&existing_cfg))?;
        let config = RuntimeServiceConfig::read(&config_path).with_context(|| {
            format!("failed to read FULLMAG_RUNTIME_SERVICE_CONFIG {}", config_path.display())
        })?;
        let already_running =
            crate::runtime_service_client::probe(&config.store_root, &config.target_id, 2).is_ok();
        let owner = crate::runtime_service_client::ensure(&config_path).with_context(|| {
            "failed to start/attach fullmag-runtime-service \
             (pass --no-runtime-service to run fullmag-api standalone)"
        })?;
        return Ok((
            SupervisedRuntimeService {
                config_path,
                config,
                owner,
                owned_by_supervisor: !already_running,
            },
            None,
        ));
    }

    let candidates: Vec<PathBuf> = match explicit_state_root {
        Some(explicit) => vec![explicit.to_path_buf()],
        None => default_local_state_candidates(mode, runtime_root),
    };

    let mut last_error: Option<anyhow::Error> = None;
    let mut chosen: Option<(PathBuf, PathBuf)> = None;
    for candidate_state in candidates {
        let store_root = candidate_state.join("serve-runtime").join("session-store");
        if let Err(error) = fs::create_dir_all(&store_root) {
            last_error = Some(error.into());
            continue;
        }
        match fullmag_session::SessionStore::open(store_root.clone()) {
            Ok(_store) => {
                let canonical_state = fs::canonicalize(&candidate_state).unwrap_or(candidate_state);
                let canonical_store = fs::canonicalize(&store_root).unwrap_or(store_root);
                chosen = Some((canonical_state, canonical_store));
                break;
            }
            Err(error) => {
                if explicit_state_root.is_some() {
                    return Err(error).with_context(|| {
                        format!(
                            "failed to initialize local runtime service store under --state-root {}; \
                             use a node-local POSIX filesystem (e.g. $SLURM_TMPDIR or /tmp) \
                             or pass --no-runtime-service",
                            candidate_state.display()
                        )
                    });
                }
                eprintln!(
                    "[fullmag serve] note: skipping non-local or unusable state root {} \
                     for runtime service ({error})",
                    candidate_state.display()
                );
                last_error = Some(error);
            }
        }
    }

    let (state_root, store_root) = chosen.ok_or_else(|| {
        let reason = last_error
            .map(|err| format!("{err:#}"))
            .unwrap_or_else(|| "no writable local POSIX filesystem candidate found".to_string());
        anyhow!(
            "could not initialize local SessionStore for fullmag-runtime-service ({reason}); \
             pass --state-root on a local POSIX filesystem or --no-runtime-service"
        )
    })?;

    let capacity = LocalCpuCapacity::observe(&store_root)
        .context("failed to observe local CPU/memory/storage capacity for runtime service")?;
    let config = if let Some(device) = fullmag_session::slurm_allocation::requested_device()? {
        anyhow::ensure!(
            mode != ServeModeArg::Local,
            "Slurm service requires a remote mode"
        );
        slurm::configured_service(&store_root, capacity, device)?
    } else {
        application_service_config(&store_root, capacity)
            .context("failed to build RuntimeServiceConfig for fullmag serve")?
    };
    let config_path = state_root
        .join("serve-runtime")
        .join("runtime-service-config.json");
    write_json_atomic(&config_path, &config)?;

    let already_running =
        crate::runtime_service_client::probe(&config.store_root, &config.target_id, 2).is_ok();
    let owner = crate::runtime_service_client::ensure(&config_path).with_context(|| {
        "failed to start fullmag-runtime-service \
         (ensure fullmag-runtime-service is built beside fullmag, or pass --no-runtime-service)"
    })?;

    Ok((
        SupervisedRuntimeService {
            config_path,
            config,
            owner,
            owned_by_supervisor: !already_running,
        },
        Some(state_root),
    ))
}

fn write_json_atomic(path: &Path, value: &impl serde::Serialize) -> Result<()> {
    let parent = path
        .parent()
        .context("atomic JSON target path has no parent directory")?;
    fs::create_dir_all(parent)?;
    if fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        bail!("refusing to overwrite symlink {}", path.display());
    }
    let tmp_path = parent.join(format!(".tmp-{}.json", uuid::Uuid::new_v4()));
    let payload = serde_json::to_vec_pretty(value)?;
    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .with_context(|| format!("failed to create temp file {}", tmp_path.display()))?;
        file.write_all(&payload)?;
        file.sync_all()?;
    }
    fs::rename(&tmp_path, path)
        .with_context(|| format!("failed to publish {}", path.display()))?;
    Ok(())
}

fn spawn_serve_api(
    plan: &ServeLaunchPlan,
    runtime_service_config: Option<&Path>,
) -> Result<Child> {
    let mut command = ProcessCommand::new(&plan.api_bin);
    command
        .current_dir(&plan.data_root)
        .env("FULLMAG_SERVER_MODE", plan.mode.as_str())
        .env("FULLMAG_API_BIND_IP", plan.bind_ip.to_string())
        .env("FULLMAG_API_PORT", plan.port.to_string())
        .env("FULLMAG_DATA_ROOT", &plan.data_root)
        .env("FULLMAG_MAX_UPLOAD_BYTES", plan.max_upload_bytes.to_string())
        .env("FULLMAG_REPO_ROOT", &plan.runtime_root)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());

    if !plan.extra_data_roots.is_empty() {
        let separator = if cfg!(windows) { ";" } else { ":" };
        let joined = plan
            .extra_data_roots
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(separator);
        command.env("FULLMAG_EXTRA_DATA_ROOTS", joined);
    }
    if matches!(plan.mode, ServeModeArg::Remote | ServeModeArg::RemoteControlled) {
        command.env("FULLMAG_LOCK_DATA_ROOT", "1");
    }
    if plan.mode == ServeModeArg::RemoteControlled {
        command
            .env("FULLMAG_DISABLE_STATIC_CONTROL_ROOM", "1")
            .env_remove("FULLMAG_WEB_STATIC_DIR");
    } else if let Some(web_dir) = plan.static_web_dir.as_deref() {
        command
            .env("FULLMAG_DISABLE_STATIC_CONTROL_ROOM", "0")
            .env("FULLMAG_WEB_STATIC_DIR", web_dir);
    }
    if let Some(state) = plan.state_root.as_deref() {
        command.env("FULLMAG_STATE_ROOT", state);
    }
    if let Some(ws_dir) = plan.workspace_state_dir.as_deref() {
        command.env("FULLMAG_WORKSPACE_STATE_DIR", ws_dir);
    }
    if let Some(token) = plan.auth.token() {
        command.env("FULLMAG_API_AUTH_TOKEN", token);
    } else {
        command.env_remove("FULLMAG_API_AUTH_TOKEN");
    }
    if plan.allow_insecure_no_auth {
        command.env("FULLMAG_ALLOW_INSECURE_NO_AUTH", "1");
    }
    if let Some(origins) = plan.cors_allow_origins.as_deref() {
        command.env("FULLMAG_CORS_ALLOW_ORIGINS", origins);
    }
    if let Some(cfg_path) = runtime_service_config {
        command.env("FULLMAG_RUNTIME_SERVICE_CONFIG", cfg_path);
    }

    configure_sibling_library_env(&mut command, &plan.runtime_root, &plan.api_bin);
    configure_child_process(&mut command);

    command
        .spawn()
        .with_context(|| format!("failed to spawn fullmag-api binary {}", plan.api_bin.display()))
}

fn configure_sibling_library_env(
    command: &mut ProcessCommand,
    root: &Path,
    executable_path: &Path,
) {
    let mut library_dirs = Vec::new();
    if let Some(parent) = executable_path.parent() {
        library_dirs.push(parent.join("../lib"));
    }
    library_dirs.push(root.join(".fullmag").join("local").join("lib"));

    let Some(lib_dir) = library_dirs.into_iter().find(|path| path.is_dir()) else {
        return;
    };

    #[cfg(windows)]
    let (var_name, sep) = ("PATH", ";");
    #[cfg(not(windows))]
    let (var_name, sep) = ("LD_LIBRARY_PATH", ":");

    let mut merged = OsString::from(lib_dir.as_os_str());
    if let Some(current) = std::env::var_os(var_name) {
        if !current.is_empty() {
            merged.push(sep);
            merged.push(current);
        }
    }
    command.env(var_name, merged);
}

#[cfg(unix)]
fn configure_child_process(command: &mut ProcessCommand) {
    use std::os::unix::process::CommandExt;

    #[cfg(target_os = "linux")]
    let launcher_is_init = std::process::id() == 1;

    unsafe {
        command.pre_exec(move || {
            if libc::setpgid(0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if !launcher_is_init && libc::getppid() == 1 {
                    return Err(std::io::Error::from_raw_os_error(libc::ECHILD));
                }
            }
            Ok(())
        });
    }
}

#[cfg(not(unix))]
fn configure_child_process(_command: &mut ProcessCommand) {}

fn terminate_child_gracefully(child: &mut Child) {
    if child.try_wait().ok().flatten().is_some() {
        return;
    }
    #[cfg(unix)]
    {
        let pgid = child.id() as libc::pid_t;
        unsafe {
            let _ = libc::kill(-pgid, libc::SIGTERM);
        }
        let deadline = Instant::now() + CHILD_GRACEFUL_SHUTDOWN_TIMEOUT;
        while Instant::now() < deadline {
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        unsafe {
            let _ = libc::kill(-pgid, libc::SIGKILL);
        }
        let _ = child.wait();
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn print_startup_summary(
    plan: &ServeLaunchPlan,
    supervised_runtime: Option<&SupervisedRuntimeService>,
) {
    let extra_label = if plan.extra_data_roots.is_empty() {
        "(none)".to_string()
    } else {
        plan.extra_data_roots
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let state_label = plan
        .state_root
        .as_deref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "(auto)".to_string());
    let workspace_state_label = plan
        .workspace_state_dir
        .as_deref()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "(auto)".to_string());
    let static_ui_label = if plan.mode == ServeModeArg::RemoteControlled {
        "disabled".to_string()
    } else if let Some(dir) = plan.static_web_dir.as_deref() {
        format!("enabled ({})", dir.display())
    } else {
        "auto".to_string()
    };
    let cors_label = plan
        .cors_allow_origins
        .clone()
        .unwrap_or_else(|| match plan.mode {
            ServeModeArg::Local => "(default local)".to_string(),
            ServeModeArg::Remote | ServeModeArg::RemoteControlled => {
                "(same-origin only)".to_string()
            }
        });
    let runtime_service_label = match supervised_runtime {
        Some(service) if service.owned_by_supervisor => {
            format!("supervised ({})", service.config.store_root.display())
        }
        Some(service) => format!("attached ({})", service.config.store_root.display()),
        None => "external (--no-runtime-service)".to_string(),
    };

    eprintln!("[fullmag serve] starting FullMag server");
    eprintln!("  mode:               {}", plan.mode.as_str());
    eprintln!("  bind:               {}:{}", plan.bind_ip, plan.port);
    eprintln!("  data_root:          {}", plan.data_root.display());
    eprintln!("  extra_data_roots:   {extra_label}");
    eprintln!("  state_root:         {state_label}");
    eprintln!("  workspace_state:    {workspace_state_label}");
    eprintln!("  static_ui:          {static_ui_label}");
    eprintln!("  auth:               {}", plan.auth.summary_label());
    eprintln!("  cors_origins:       {cors_label}");
    eprintln!("  max_upload_bytes:   {}", plan.max_upload_bytes);
    eprintln!("  runtime_service:    {runtime_service_label}");
}
