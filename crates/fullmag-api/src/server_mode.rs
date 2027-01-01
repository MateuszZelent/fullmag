//! Server deployment modes (`local`, `remote`, `remote-controlled`) and fail-closed
//! runtime configuration for `fullmag-api`.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

pub const SERVER_MODE_ENV: &str = "FULLMAG_SERVER_MODE";
pub const LOCK_DATA_ROOT_ENV: &str = "FULLMAG_LOCK_DATA_ROOT";
pub const ALLOW_INSECURE_NO_AUTH_ENV: &str = "FULLMAG_ALLOW_INSECURE_NO_AUTH";
pub const MAX_UPLOAD_BYTES_ENV: &str = "FULLMAG_MAX_UPLOAD_BYTES";
pub const DISABLE_STATIC_CONTROL_ROOM_ENV: &str = "FULLMAG_DISABLE_STATIC_CONTROL_ROOM";
pub const AUTHOR_IDENTITY_ENV: &str = "FULLMAG_AUTHOR_IDENTITY";
pub const CORS_ALLOW_ORIGINS_ENV: &str = "FULLMAG_CORS_ALLOW_ORIGINS";
pub const LEGACY_CORS_ORIGIN_ENV: &str = "FULLMAG_API_CORS_ALLOWED_ORIGIN";
pub const MCP_PROFILE_ENV: &str = "FULLMAG_MCP_PROFILE";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, ToSchema)]
pub enum McpProfile {
    #[default]
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "observer.v1")]
    ObserverV1,
}

impl McpProfile {
    #[allow(dead_code)]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::ObserverV1 => "observer.v1",
        }
    }

    pub fn parse_strict(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" => Ok(Self::Off),
            "observer.v1" => Ok(Self::ObserverV1),
            other => Err(format!(
                "invalid {MCP_PROFILE_ENV}='{other}'; expected one of: off, observer.v1"
            )),
        }
    }

    pub fn from_env() -> Result<Self, String> {
        match std::env::var(MCP_PROFILE_ENV) {
            Ok(raw) if !raw.trim().is_empty() => Self::parse_strict(&raw),
            _ => Ok(Self::Off),
        }
    }
}

pub const DEFAULT_MAX_UPLOAD_BYTES: u64 = 512 * 1024 * 1024;
pub const MIN_MAX_UPLOAD_BYTES: u64 = 1024 * 1024;
pub const MAX_MAX_UPLOAD_BYTES: u64 = 16 * 1024 * 1024 * 1024;
pub const DEFAULT_MAX_TEXT_READ_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ServerDeploymentMode {
    #[default]
    Local,
    Remote,
    RemoteControlled,
}

impl ServerDeploymentMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
            Self::RemoteControlled => "remote-controlled",
        }
    }

    pub fn is_remote(self) -> bool {
        matches!(self, Self::Remote | Self::RemoteControlled)
    }

    pub fn parse_strict(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local" => Ok(Self::Local),
            "remote" => Ok(Self::Remote),
            "remote-controlled" => Ok(Self::RemoteControlled),
            other => Err(format!(
                "invalid {SERVER_MODE_ENV}='{other}'; expected one of: local, remote, remote-controlled"
            )),
        }
    }

    pub fn from_env() -> Result<Self, String> {
        match std::env::var(SERVER_MODE_ENV) {
            Ok(raw) if !raw.trim().is_empty() => Self::parse_strict(&raw),
            _ => Ok(Self::Local),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ServerRuntimeConfig {
    pub server_mode: ServerDeploymentMode,
    pub lock_data_root: bool,
    pub auth_required: bool,
    pub allow_insecure_no_auth: bool,
    pub static_ui_enabled: bool,
    pub max_upload_bytes: u64,
    pub max_text_read_bytes: u64,
    pub hostname: String,
    pub author_identity: serde_json::Value,
    pub cors_allow_origins: Vec<String>,
}

impl ServerRuntimeConfig {
    /// Resolve and validate server runtime security configuration at startup.
    /// Fails closed if a remote mode binds outside loopback without authentication
    /// and without explicit `FULLMAG_ALLOW_INSECURE_NO_AUTH=1`, or if
    /// `FULLMAG_LOCK_DATA_ROOT=0` is requested in a remote mode.
    pub fn from_env_and_bind(bind_ip: IpAddr, has_auth_token: bool) -> Result<Self, String> {
        let server_mode = ServerDeploymentMode::from_env()?;

        let lock_data_root = match parse_optional_bool_env(LOCK_DATA_ROOT_ENV)? {
            Some(false) if server_mode.is_remote() => {
                return Err(format!(
                    "{LOCK_DATA_ROOT_ENV}=0 is forbidden in server_mode='{}'; remote modes enforce a locked data root jail",
                    server_mode.as_str()
                ));
            }
            Some(explicit) => explicit,
            None => server_mode.is_remote(),
        };

        let allow_insecure_no_auth =
            parse_optional_bool_env(ALLOW_INSECURE_NO_AUTH_ENV)?.unwrap_or(false);

        if server_mode.is_remote()
            && !bind_ip.is_loopback()
            && !has_auth_token
            && !allow_insecure_no_auth
        {
            return Err(format!(
                "refusing to start server_mode='{}' on non-loopback address {bind_ip} without FULLMAG_API_AUTH_TOKEN; configure FULLMAG_API_AUTH_TOKEN or pass explicit {ALLOW_INSECURE_NO_AUTH_ENV}=1 (e.g. behind a trusted OAuth proxy)",
                server_mode.as_str()
            ));
        }

        let static_ui_enabled = match server_mode {
            ServerDeploymentMode::RemoteControlled => false,
            ServerDeploymentMode::Local | ServerDeploymentMode::Remote => {
                !parse_optional_bool_env(DISABLE_STATIC_CONTROL_ROOM_ENV)?.unwrap_or(false)
            }
        };

        let max_upload_bytes = parse_max_upload_bytes_env()?;
        let hostname = detect_hostname();
        let author_identity = resolve_server_author_identity(&hostname);
        let cors_allow_origins = parse_cors_allow_origins_env();

        Ok(Self {
            server_mode,
            lock_data_root,
            auth_required: has_auth_token,
            allow_insecure_no_auth,
            static_ui_enabled,
            max_upload_bytes,
            max_text_read_bytes: DEFAULT_MAX_TEXT_READ_BYTES,
            hostname,
            author_identity,
            cors_allow_origins,
        })
    }

    /// Deterministic local default for embedded/test `AppState` construction without
    /// depending on process-wide environment variables.
    pub fn local_default() -> Self {
        let hostname = detect_hostname();
        let author_identity = resolve_server_author_identity(&hostname);
        Self {
            server_mode: ServerDeploymentMode::Local,
            lock_data_root: false,
            auth_required: false,
            allow_insecure_no_auth: false,
            static_ui_enabled: true,
            max_upload_bytes: DEFAULT_MAX_UPLOAD_BYTES,
            max_text_read_bytes: DEFAULT_MAX_TEXT_READ_BYTES,
            hostname,
            author_identity,
            cors_allow_origins: Vec::new(),
        }
    }

    pub fn platform_os() -> &'static str {
        std::env::consts::OS
    }

    pub fn path_separator() -> &'static str {
        if cfg!(windows) {
            "\\"
        } else {
            "/"
        }
    }
}

fn parse_optional_bool_env(name: &str) -> Result<Option<bool>, String> {
    let Ok(raw) = std::env::var(name) else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(Some(true)),
        "0" | "false" | "no" | "off" => Ok(Some(false)),
        other => Err(format!(
            "invalid boolean value {name}='{other}'; expected 0 or 1"
        )),
    }
}

fn parse_max_upload_bytes_env() -> Result<u64, String> {
    let Ok(raw) = std::env::var(MAX_UPLOAD_BYTES_ENV) else {
        return Ok(DEFAULT_MAX_UPLOAD_BYTES);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(DEFAULT_MAX_UPLOAD_BYTES);
    }
    let parsed = trimmed.parse::<u64>().map_err(|error| {
        format!("invalid {MAX_UPLOAD_BYTES_ENV}='{trimmed}': {error}")
    })?;
    if !(MIN_MAX_UPLOAD_BYTES..=MAX_MAX_UPLOAD_BYTES).contains(&parsed) {
        return Err(format!(
            "{MAX_UPLOAD_BYTES_ENV}={parsed} is out of range ({MIN_MAX_UPLOAD_BYTES}..={MAX_MAX_UPLOAD_BYTES})"
        ));
    }
    Ok(parsed)
}

fn parse_cors_allow_origins_env() -> Vec<String> {
    let mut origins = Vec::new();
    if let Ok(raw) = std::env::var(CORS_ALLOW_ORIGINS_ENV) {
        for entry in raw.split(',').map(str::trim).filter(|entry| !entry.is_empty()) {
            if !origins.iter().any(|existing| existing == entry) {
                origins.push(entry.to_string());
            }
        }
    }
    if let Ok(raw) = std::env::var(LEGACY_CORS_ORIGIN_ENV) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !origins.iter().any(|existing| existing == trimmed) {
            origins.push(trimmed.to_string());
        }
    }
    origins
}

pub(crate) fn detect_hostname() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
        if rc == 0 {
            let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
            if let Ok(name) = std::str::from_utf8(&buf[..end]) {
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
    }
    for var in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(value) = std::env::var(var) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    "unknown".to_string()
}

/// Resolve the server-side author identity stamped into `project/provenance.json`.
/// Never trusts client-supplied identity strings.
pub(crate) fn resolve_server_author_identity(hostname: &str) -> serde_json::Value {
    if let Ok(raw) = std::env::var(AUTHOR_IDENTITY_ENV) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            if let Some((name_part, rest)) = trimmed.split_once('<') {
                if let Some(email_part) = rest.strip_suffix('>') {
                    let name = name_part.trim();
                    let email = email_part.trim();
                    if !name.is_empty() {
                        if !email.is_empty() {
                            return serde_json::json!({ "name": name, "email": email });
                        }
                        return serde_json::json!({ "name": name });
                    }
                }
            }
            return serde_json::json!({ "name": trimmed });
        }
    }

    let os_user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "fullmag".to_string());
    serde_json::json!({ "name": format!("{os_user}@{hostname}") })
}
