//! Fail-closed runtime configuration and private secret-file reader for
//! Fullmag MCP Observer v1 (P03).

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use fullmag_mcp::WireProfile;

use crate::agent_control::issuer::validate_socket_path;
use crate::server_mode::{McpProfile, ServerDeploymentMode, ServerRuntimeConfig};

pub const MCP_CONTROL_SOCKET_ENV: &str = "FULLMAG_MCP_CONTROL_SOCKET";
pub const DEFAULT_MCP_CONTROL_SOCKET: &str = "/tmp/fullmag-mcp/ctl.sock";

pub const MCP_CONTROL_TOKEN_SHA256_FILE_ENV: &str = "FULLMAG_MCP_CONTROL_TOKEN_SHA256_FILE";
pub const DEFAULT_MCP_CONTROL_TOKEN_SHA256_FILE: &str =
    "/opt/fullmag/control/backend/mcp/control-token.sha256";

pub const MCP_GATEWAY_TOKEN_SHA256_FILE_ENV: &str = "FULLMAG_MCP_GATEWAY_TOKEN_SHA256_FILE";
pub const DEFAULT_MCP_GATEWAY_TOKEN_SHA256_FILE: &str =
    "/opt/fullmag/control/backend/mcp/gateway-token.sha256";

pub const MCP_PUBLIC_PORT_ENV: &str = "FULLMAG_MCP_PUBLIC_PORT";
pub const DEFAULT_MCP_PUBLIC_PORT: u16 = 3197;

pub const MCP_WIRE_PROFILE_ENV: &str = "FULLMAG_MCP_WIRE_PROFILE";
pub const MCP_WIRE_PROFILE_MODERN_2026: &str = "modern-2026";
pub const MCP_WIRE_PROFILE_DUAL_LEGACY_2025: &str = "dual-legacy-2025";

const MAX_SHA256_FILE_BYTES: usize = 128;

pub(crate) fn parse_wire_profile_strict(raw: Option<&str>) -> Result<WireProfile, String> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        None | Some(MCP_WIRE_PROFILE_MODERN_2026) => Ok(WireProfile::Modern2026),
        Some(MCP_WIRE_PROFILE_DUAL_LEGACY_2025) => Ok(WireProfile::Dual2026AndLegacy2025),
        Some(other) => Err(format!(
            "unsupported {MCP_WIRE_PROFILE_ENV}='{other}'; expected '{MCP_WIRE_PROFILE_MODERN_2026}' or '{MCP_WIRE_PROFILE_DUAL_LEGACY_2025}'"
        )),
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ObserverRuntimeSettings {
    pub control_socket_path: PathBuf,
    pub control_token_sha256: [u8; 32],
    pub gateway_token_sha256: [u8; 32],
    pub public_port: u16,
    pub wire_profile: WireProfile,
}

impl fmt::Debug for ObserverRuntimeSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObserverRuntimeSettings")
            .field("control_socket_path", &self.control_socket_path)
            .field("control_token_sha256", &"[REDACTED_SHA256]")
            .field("gateway_token_sha256", &"[REDACTED_SHA256]")
            .field("public_port", &self.public_port)
            .field("wire_profile", &self.wire_profile)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum McpRuntimeConfig {
    Off,
    ObserverV1(ObserverRuntimeSettings),
}

impl McpRuntimeConfig {
    #[allow(dead_code)]
    pub(crate) fn is_enabled(&self) -> bool {
        matches!(self, Self::ObserverV1(_))
    }

    #[allow(dead_code)]
    pub(crate) fn from_inputs(
        profile: McpProfile,
        server_config: &ServerRuntimeConfig,
        control_socket_path: PathBuf,
        control_token_sha256_file: &Path,
        gateway_token_sha256_file: &Path,
        public_port: u16,
    ) -> Result<Self, String> {
        Self::from_inputs_with_wire_profile(
            profile,
            server_config,
            control_socket_path,
            control_token_sha256_file,
            gateway_token_sha256_file,
            public_port,
            None,
        )
    }

    pub(crate) fn from_inputs_with_wire_profile(
        profile: McpProfile,
        server_config: &ServerRuntimeConfig,
        control_socket_path: PathBuf,
        control_token_sha256_file: &Path,
        gateway_token_sha256_file: &Path,
        public_port: u16,
        raw_wire_profile: Option<&str>,
    ) -> Result<Self, String> {
        match profile {
            McpProfile::Off => Ok(Self::Off),
            McpProfile::ObserverV1 => {
                if server_config.server_mode != ServerDeploymentMode::Local {
                    return Err(format!(
                        "FULLMAG_MCP_PROFILE=observer.v1 is forbidden in server_mode='{}'; only local mode is permitted in pilot v1",
                        server_config.server_mode.as_str()
                    ));
                }
                if !server_config.auth_required {
                    return Err(
                        "FULLMAG_MCP_PROFILE=observer.v1 requires active REST Bearer authentication (FULLMAG_API_AUTH_TOKEN or FULLMAG_API_AUTH_TOKEN_FILE)"
                            .to_string(),
                    );
                }
                if server_config.allow_insecure_no_auth {
                    return Err(
                        "FULLMAG_MCP_PROFILE=observer.v1 is incompatible with FULLMAG_ALLOW_INSECURE_NO_AUTH=1"
                            .to_string(),
                    );
                }
                if public_port == 0 {
                    return Err(
                        "FULLMAG_MCP_PUBLIC_PORT must be a non-zero TCP port".to_string(),
                    );
                }
                let wire_profile = parse_wire_profile_strict(raw_wire_profile)?;
                validate_socket_path(&control_socket_path)?;

                let control_hex =
                    read_private_file_bounded(control_token_sha256_file, MAX_SHA256_FILE_BYTES)
                        .map_err(|e| format!("MCP control token digest file invalid: {e}"))?;
                let control_token_sha256 = decode_sha256_hex(&control_hex)
                    .map_err(|e| format!("MCP control token digest invalid: {e}"))?;

                let gateway_hex =
                    read_private_file_bounded(gateway_token_sha256_file, MAX_SHA256_FILE_BYTES)
                        .map_err(|e| format!("MCP gateway token digest file invalid: {e}"))?;
                let gateway_token_sha256 = decode_sha256_hex(&gateway_hex)
                    .map_err(|e| format!("MCP gateway token digest invalid: {e}"))?;

                Ok(Self::ObserverV1(ObserverRuntimeSettings {
                    control_socket_path,
                    control_token_sha256,
                    gateway_token_sha256,
                    public_port,
                    wire_profile,
                }))
            }
        }
    }

    pub(crate) fn from_env_and_server(server_config: &ServerRuntimeConfig) -> Result<Self, String> {
        let profile = McpProfile::from_env()?;
        if profile == McpProfile::Off {
            return Ok(Self::Off);
        }
        let socket = std::env::var(MCP_CONTROL_SOCKET_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_MCP_CONTROL_SOCKET));
        let control_hash = std::env::var(MCP_CONTROL_TOKEN_SHA256_FILE_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_MCP_CONTROL_TOKEN_SHA256_FILE));
        let gateway_hash = std::env::var(MCP_GATEWAY_TOKEN_SHA256_FILE_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_MCP_GATEWAY_TOKEN_SHA256_FILE));
        let port = match std::env::var(MCP_PUBLIC_PORT_ENV) {
            Ok(raw) if !raw.trim().is_empty() => raw
                .trim()
                .parse::<u16>()
                .map_err(|_| format!("invalid {MCP_PUBLIC_PORT_ENV}"))?,
            _ => match std::env::var("FULLMAG_HTTP_PORT") {
                Ok(raw) if !raw.trim().is_empty() => raw
                    .trim()
                    .parse::<u16>()
                    .map_err(|_| "invalid FULLMAG_HTTP_PORT".to_string())?,
                _ => DEFAULT_MCP_PUBLIC_PORT,
            },
        };
        let raw_wire_profile = std::env::var(MCP_WIRE_PROFILE_ENV).ok();
        Self::from_inputs_with_wire_profile(
            profile,
            server_config,
            socket,
            &control_hash,
            &gateway_hash,
            port,
            raw_wire_profile.as_deref(),
        )
    }
}

/// Assert no component along `path` is a symlink or parent traversal (`..`).
pub(crate) fn assert_no_symlinks_or_traversal(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("path must be absolute".to_string());
    }
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir | Component::CurDir => {
                return Err("path must not contain relative traversal components".to_string());
            }
            other => current.push(other),
        }
        if let Ok(meta) = fs::symlink_metadata(&current) {
            if meta.file_type().is_symlink() {
                return Err("path must not traverse a symbolic link".to_string());
            }
        }
    }
    Ok(())
}

/// Read a bounded private regular file (`O_NOFOLLOW`, `nlink == 1`, owned by
/// current effective UID, mode `0600` on Unix). Never echoes file contents in errors.
pub(crate) fn read_private_file_bounded(path: &Path, max_bytes: usize) -> Result<String, String> {
    assert_no_symlinks_or_traversal(path)?;

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }

    let file = options
        .open(path)
        .map_err(|_| "cannot open private credential file".to_string())?;
    let metadata = file
        .metadata()
        .map_err(|_| "cannot inspect private credential file metadata".to_string())?;
    if !metadata.is_file() {
        return Err("private credential path must be a regular file".to_string());
    }
    if metadata.len() > max_bytes as u64 {
        return Err("private credential file exceeds size bound".to_string());
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let expected_uid = unsafe { libc::geteuid() };
        if metadata.nlink() != 1 {
            return Err("private credential file must have exactly one hard link".to_string());
        }
        if metadata.uid() != expected_uid {
            return Err("private credential file is not owned by the API process UID".to_string());
        }
        let mode = metadata.mode() & 0o777;
        if mode != 0o600 {
            return Err(format!(
                "private credential file must have mode 0600 (found 0{mode:o})"
            ));
        }
    }

    let mut raw = Vec::with_capacity((metadata.len() as usize).min(max_bytes));
    file.take((max_bytes as u64) + 1)
        .read_to_end(&mut raw)
        .map_err(|_| "failed reading private credential file".to_string())?;
    if raw.len() > max_bytes {
        return Err("private credential file exceeded size bound during read".to_string());
    }

    let text = String::from_utf8(raw)
        .map_err(|_| "private credential file is not valid UTF-8".to_string())?;
    Ok(text)
}

/// Parse a lowercase 64-character SHA-256 hex digest (optionally prefixed with `sha256:`).
pub(crate) fn decode_sha256_hex(raw: &str) -> Result<[u8; 32], String> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix("sha256:").unwrap_or(trimmed);
    if hex.len() != 64 {
        return Err("SHA-256 digest must be exactly 64 lowercase hex characters".to_string());
    }
    let mut out = [0u8; 32];
    let bytes = hex.as_bytes();
    for (idx, slot) in out.iter_mut().enumerate() {
        let hi = decode_lower_hex_nibble(bytes[idx * 2])?;
        let lo = decode_lower_hex_nibble(bytes[idx * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Ok(out)
}

fn decode_lower_hex_nibble(byte: u8) -> Result<u8, String> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err("SHA-256 digest must contain only lowercase hexadecimal digits".to_string()),
    }
}
