use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    extract::Extension,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, MethodRouter},
    Json,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    is_valid_cli_token, no_store, parse_session_handle, CreateSessionResponse, MicroLabSessions,
};
use crate::{error::ApiError, server_mode::ServerDeploymentMode};

const VAULT_MAGIC: &[u8; 8] = b"FMMLV1\0\x01";
const HOST_KEY_FILE: &str = "host.key";
const TOKEN_VAULT_FILE: &str = "cli-token-v1.enc";
const DEFAULT_SHM_GRANT_PATH: &str = "/dev/shm/fullmag-microlab-v1.json";
const DEFAULT_PROFILE_SOCKET_PATH: &str = "/dev/shm/fullmag-profile.sock";
const HOST_KEY_LEN: usize = 32;
const NONCE_LEN: usize = 16;
const PADDED_PLAINTEXT_LEN: usize = 2 + super::MAX_CLI_TOKEN_BYTES; // 514 bytes
const MAC_TAG_LEN: usize = 32;
const ENCRYPTED_VAULT_LEN: usize = VAULT_MAGIC.len() + NONCE_LEN + PADDED_PLAINTEXT_LEN + MAC_TAG_LEN; // 570 bytes

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    pub(super) port: u16,
    pub(super) handle: String,
}

#[derive(Debug, Serialize)]
pub(super) struct DeviceStatusResponse {
    pub(super) available: bool,
    pub(super) host_token_saved: bool,
    pub(super) can_resume: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) preferences: Option<super::profile::Preferences>,
}

#[derive(Clone)]
pub(super) struct HostVault {
    vault_dir: Option<PathBuf>,
    shm_grant_path: Option<PathBuf>,
    profile_socket_path: Option<PathBuf>,
    local_mode_override: Option<bool>,
}

impl HostVault {
    pub(super) fn from_env() -> Self {
        Self {
            vault_dir: resolve_default_vault_dir(),
            #[cfg(target_os = "linux")]
            shm_grant_path: Some(PathBuf::from(DEFAULT_SHM_GRANT_PATH)),
            #[cfg(not(target_os = "linux"))]
            shm_grant_path: None,
            #[cfg(target_os = "linux")]
            profile_socket_path: Some(PathBuf::from(DEFAULT_PROFILE_SOCKET_PATH)),
            #[cfg(not(target_os = "linux"))]
            profile_socket_path: None,
            local_mode_override: None,
        }
    }

    #[cfg(test)]
    pub(super) fn for_tests(
        vault_dir: Option<PathBuf>,
        shm_grant_path: Option<PathBuf>,
        local_mode: bool,
    ) -> Self {
        Self {
            vault_dir,
            shm_grant_path,
            profile_socket_path: None,
            local_mode_override: Some(local_mode),
        }
    }

    #[cfg(test)]
    pub(super) fn for_profile_tests(profile_socket_path: PathBuf, local_mode: bool) -> Self {
        Self {
            vault_dir: None,
            shm_grant_path: Some(profile_socket_path.with_file_name("test-grant.json")),
            profile_socket_path: Some(profile_socket_path),
            local_mode_override: Some(local_mode),
        }
    }

    pub(super) fn profile_path(&self) -> Option<&Path> {
        if !self.is_local_mode() {
            return None;
        }
        let path = self.profile_socket_path.as_deref()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt;
            let metadata = fs::symlink_metadata(path).ok()?;
            (!metadata.file_type().is_symlink() && metadata.file_type().is_socket()).then_some(path)
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            None
        }
    }

    pub(super) fn is_local_mode(&self) -> bool {
        if let Some(local) = self.local_mode_override {
            return local;
        }
        ServerDeploymentMode::from_env() == Ok(ServerDeploymentMode::Local)
    }

    pub(super) fn has_saved_token(&self) -> bool {
        self.is_local_mode() && self.load_token().is_some()
    }

    pub(super) fn save_token(&self, cli_token: &str) -> Result<(), ApiError> {
        if !self.is_local_mode() || !is_valid_cli_token(cli_token) {
            return Err(vault_unavailable_error());
        }
        let Some(vault_dir) = self.vault_dir.as_deref() else {
            return Err(vault_unavailable_error());
        };
        ensure_private_vault_dir(vault_dir).map_err(|_| vault_io_error())?;
        let master_key = load_or_create_host_key(vault_dir).map_err(|_| vault_io_error())?;
        let sealed = seal_token(&master_key, cli_token).map_err(|_| vault_io_error())?;
        write_private_atomic(vault_dir, TOKEN_VAULT_FILE, &sealed).map_err(|_| vault_io_error())
    }

    pub(super) fn load_token(&self) -> Option<String> {
        if !self.is_local_mode() {
            return None;
        }
        let vault_dir = self.vault_dir.as_deref()?;
        if is_symlink(vault_dir) {
            return None;
        }
        let key_bytes = read_private_exact(&vault_dir.join(HOST_KEY_FILE), HOST_KEY_LEN)?;
        let mut master_key = [0u8; HOST_KEY_LEN];
        master_key.copy_from_slice(&key_bytes);
        let sealed = read_private_exact(&vault_dir.join(TOKEN_VAULT_FILE), ENCRYPTED_VAULT_LEN)?;
        let token = unseal_token(&master_key, &sealed)?;
        master_key.fill(0);
        is_valid_cli_token(&token).then_some(token)
    }

    pub(super) fn forget_token(&self) {
        if let Some(vault_dir) = self.vault_dir.as_deref() {
            if !is_symlink(vault_dir) {
                let target = vault_dir.join(TOKEN_VAULT_FILE);
                if !is_symlink(&target) {
                    let _ = fs::remove_file(target);
                }
            }
        }
        self.clear_shm_grant();
    }

    pub(super) fn read_shm_grant(&self) -> Option<Grant> {
        let path = self.shm_grant_path.as_deref()?;
        read_grant_at(path)
    }

    pub(super) fn write_shm_grant(&self, port: u16, handle: &str) {
        if port == 0 {
            return;
        }
        let Some(path) = self.shm_grant_path.as_deref() else {
            return;
        };
        let Some(parent) = path.parent() else {
            return;
        };
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            return;
        };
        if let Ok(payload) = serde_json::to_vec(&Grant {
            port,
            handle: handle.to_owned(),
        }) {
            let _ = write_private_atomic(parent, file_name, &payload);
        }
    }

    pub(super) fn clear_shm_grant_if_handle(&self, handle: &str) {
        let Some(path) = self.shm_grant_path.as_deref() else {
            return;
        };
        if read_grant_at(path).is_some_and(|grant| grant.handle == handle) {
            let _ = fs::remove_file(path);
        }
    }

    pub(super) fn clear_shm_grant(&self) {
        if let Some(path) = self.shm_grant_path.as_deref() {
            if !is_symlink(path) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn resolve_default_vault_dir() -> Option<PathBuf> {
    if let Some(ws_dir) = std::env::var_os("FULLMAG_WORKSPACE_STATE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        if ws_dir.is_absolute() && !is_symlink(&ws_dir) {
            return Some(ws_dir.join("microlab"));
        }
    }
    let container_user_data = Path::new("/user-data");
    if is_real_dir(container_user_data) {
        return Some(container_user_data.join("microlab"));
    }
    let state_user_data = Path::new("/state/user-data");
    if is_real_dir(state_user_data) && !is_symlink(Path::new("/state")) {
        return Some(state_user_data.join("microlab"));
    }
    if let Some(storage_root) = std::env::var_os("FULLMAG_PROJECT_STORAGE_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        if storage_root.is_absolute() && is_real_dir(&storage_root) {
            return Some(storage_root.join("user-data").join("microlab"));
        }
    }
    fullmag_workspace::state_dir()
        .ok()
        .filter(|dir| dir.is_absolute() && !is_symlink(dir))
        .map(|dir| dir.join("microlab"))
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_dir())
        .unwrap_or(false)
}

fn ensure_private_vault_dir(vault_dir: &Path) -> std::io::Result<()> {
    if !vault_dir.is_absolute() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "vault path must be absolute",
        ));
    }
    for ancestor in vault_dir.ancestors() {
        if ancestor.as_os_str().is_empty() {
            break;
        }
        if fs::symlink_metadata(ancestor).is_ok() && is_symlink(ancestor) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "vault ancestor is a symlink",
            ));
        }
    }
    if let Some(parent) = vault_dir.parent() {
        if !parent.exists() {
            create_dir_mode(parent, 0o700)?;
        } else if !is_real_dir(parent) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "vault parent is not a directory",
            ));
        }
    }
    if !vault_dir.exists() {
        create_dir_mode(vault_dir, 0o700)?;
    } else if !is_real_dir(vault_dir) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "vault path is not a directory",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(vault_dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn create_dir_mode(path: &Path, _mode: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(_mode);
        builder.create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(path)
    }
}

fn open_private_read(path: &Path) -> Option<File> {
    if is_symlink(path) {
        return None;
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(path).ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if info.mode() & 0o777 != 0o600 {
            return None;
        }
    }
    Some(file)
}

fn read_private_exact(path: &Path, expected_len: usize) -> Option<Vec<u8>> {
    let file = open_private_read(path)?;
    let info = file.metadata().ok()?;
    if info.len() != expected_len as u64 {
        return None;
    }
    let mut buf = Vec::with_capacity(expected_len + 1);
    file.take((expected_len + 1) as u64)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() == expected_len).then_some(buf)
}

fn write_private_atomic(dir: &Path, file_name: &str, contents: &[u8]) -> std::io::Result<()> {
    if !is_real_dir(dir) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "target directory is invalid",
        ));
    }
    let target = dir.join(file_name);
    if fs::symlink_metadata(&target).is_ok() && is_symlink(&target) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "target file is a symlink",
        ));
    }
    let tmp_name = format!(".{file_name}.tmp-{}", Uuid::new_v4());
    let tmp_path = dir.join(tmp_name);
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(&tmp_path)?;
    let write_res = (|| -> std::io::Result<()> {
        file.write_all(contents)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, &target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

fn load_or_create_host_key(vault_dir: &Path) -> std::io::Result<[u8; HOST_KEY_LEN]> {
    let key_path = vault_dir.join(HOST_KEY_FILE);
    if let Some(existing) = read_private_exact(&key_path, HOST_KEY_LEN) {
        let mut key = [0u8; HOST_KEY_LEN];
        key.copy_from_slice(&existing);
        return Ok(key);
    }
    if fs::symlink_metadata(&key_path).is_ok() && is_symlink(&key_path) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "host key is a symlink",
        ));
    }
    let mut key = [0u8; HOST_KEY_LEN];
    fill_csprng(&mut key)?;
    write_private_atomic(vault_dir, HOST_KEY_FILE, &key)?;
    Ok(key)
}

fn fill_csprng(dest: &mut [u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut opts = OpenOptions::new();
        opts.read(true);
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
        let mut urandom = opts.open("/dev/urandom")?;
        urandom.read_exact(dest)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        for chunk in dest.chunks_mut(32) {
            let mut hasher = Sha256::new();
            hasher.update(Uuid::new_v4().as_bytes());
            hasher.update(Uuid::new_v4().as_bytes());
            hasher.update(Uuid::new_v4().as_bytes());
            let digest = hasher.finalize();
            chunk.copy_from_slice(&digest[..chunk.len()]);
        }
        Ok(())
    }
}

fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = Sha256::digest(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }
    key_block.fill(0);

    let mut inner = Sha256::new();
    inner.update(ipad);
    for part in parts {
        inner.update(part);
    }
    let inner_digest = inner.finalize();
    ipad.fill(0);

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let result = outer.finalize();
    opad.fill(0);

    let mut out = [0u8; 32];
    out.copy_from_slice(&result);
    out
}

#[inline]
fn quarter_round(state: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(16);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(12);
    state[a] = state[a].wrapping_add(state[b]);
    state[d] = (state[d] ^ state[a]).rotate_left(8);
    state[c] = state[c].wrapping_add(state[d]);
    state[b] = (state[b] ^ state[c]).rotate_left(7);
}

fn chacha20_block(key: &[u8; 32], nonce: &[u8; 12], counter: u32) -> [u8; 64] {
    let mut state = [0u32; 16];
    state[0] = 0x6170_7865;
    state[1] = 0x3320_646e;
    state[2] = 0x7962_2d32;
    state[3] = 0x6b20_6574;
    for i in 0..8 {
        let start = i * 4;
        state[4 + i] = u32::from_le_bytes([
            key[start],
            key[start + 1],
            key[start + 2],
            key[start + 3],
        ]);
    }
    state[12] = counter;
    for i in 0..3 {
        let start = i * 4;
        state[13 + i] = u32::from_le_bytes([
            nonce[start],
            nonce[start + 1],
            nonce[start + 2],
            nonce[start + 3],
        ]);
    }
    let initial = state;
    for _ in 0..10 {
        quarter_round(&mut state, 0, 4, 8, 12);
        quarter_round(&mut state, 1, 5, 9, 13);
        quarter_round(&mut state, 2, 6, 10, 14);
        quarter_round(&mut state, 3, 7, 11, 15);
        quarter_round(&mut state, 0, 5, 10, 15);
        quarter_round(&mut state, 1, 6, 11, 12);
        quarter_round(&mut state, 2, 7, 8, 13);
        quarter_round(&mut state, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        let word = state[i].wrapping_add(initial[i]).to_le_bytes();
        out[i * 4..(i + 1) * 4].copy_from_slice(&word);
    }
    state.fill(0);
    out
}

fn chacha20_xor(key: &[u8; 32], nonce: &[u8; 12], initial_counter: u32, buf: &mut [u8]) {
    for (block_idx, chunk) in buf.chunks_mut(64).enumerate() {
        let mut keystream = chacha20_block(key, nonce, initial_counter.wrapping_add(block_idx as u32));
        for (b, k) in chunk.iter_mut().zip(keystream.iter()) {
            *b ^= *k;
        }
        keystream.fill(0);
    }
}

fn seal_token(master_key: &[u8; HOST_KEY_LEN], cli_token: &str) -> std::io::Result<Vec<u8>> {
    let token_bytes = cli_token.as_bytes();
    let mut nonce = [0u8; NONCE_LEN];
    fill_csprng(&mut nonce)?;

    let mut buffer = [0u8; PADDED_PLAINTEXT_LEN];
    fill_csprng(&mut buffer)?;
    let len_bytes = (token_bytes.len() as u16).to_be_bytes();
    buffer[0] = len_bytes[0];
    buffer[1] = len_bytes[1];
    buffer[2..2 + token_bytes.len()].copy_from_slice(token_bytes);

    let mut enc_key = hmac_sha256(master_key, &[b"Fullmag.MicroLab.Vault.v1.enc", &nonce]);
    let mut mac_key = hmac_sha256(master_key, &[b"Fullmag.MicroLab.Vault.v1.mac", &nonce]);

    let mut chacha_nonce = [0u8; 12];
    chacha_nonce.copy_from_slice(&nonce[..12]);
    chacha20_xor(&enc_key, &chacha_nonce, 1, &mut buffer);
    enc_key.fill(0);

    let tag = hmac_sha256(&mac_key, &[VAULT_MAGIC, &nonce, &buffer]);
    mac_key.fill(0);

    let mut out = Vec::with_capacity(ENCRYPTED_VAULT_LEN);
    out.extend_from_slice(VAULT_MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&buffer);
    out.extend_from_slice(&tag);
    buffer.fill(0);
    Ok(out)
}

fn unseal_token(master_key: &[u8; HOST_KEY_LEN], sealed: &[u8]) -> Option<String> {
    if sealed.len() != ENCRYPTED_VAULT_LEN || &sealed[..VAULT_MAGIC.len()] != VAULT_MAGIC {
        return None;
    }
    let nonce_start = VAULT_MAGIC.len();
    let cipher_start = nonce_start + NONCE_LEN;
    let tag_start = cipher_start + PADDED_PLAINTEXT_LEN;

    let nonce = &sealed[nonce_start..cipher_start];
    let ciphertext = &sealed[cipher_start..tag_start];
    let provided_tag = &sealed[tag_start..];

    let mut mac_key = hmac_sha256(master_key, &[b"Fullmag.MicroLab.Vault.v1.mac", nonce]);
    let expected_tag = hmac_sha256(&mac_key, &[VAULT_MAGIC, nonce, ciphertext]);
    mac_key.fill(0);

    let mut diff = 0u8;
    for (a, b) in provided_tag.iter().zip(expected_tag.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return None;
    }

    let mut enc_key = hmac_sha256(master_key, &[b"Fullmag.MicroLab.Vault.v1.enc", nonce]);
    let mut buffer = [0u8; PADDED_PLAINTEXT_LEN];
    buffer.copy_from_slice(ciphertext);
    let mut chacha_nonce = [0u8; 12];
    chacha_nonce.copy_from_slice(&nonce[..12]);
    chacha20_xor(&enc_key, &chacha_nonce, 1, &mut buffer);
    enc_key.fill(0);

    let token_len = u16::from_be_bytes([buffer[0], buffer[1]]) as usize;
    if !(super::MIN_CLI_TOKEN_BYTES..=super::MAX_CLI_TOKEN_BYTES).contains(&token_len) {
        buffer.fill(0);
        return None;
    }
    let extracted = std::str::from_utf8(&buffer[2..2 + token_len])
        .ok()
        .map(str::to_owned);
    buffer.fill(0);
    extracted
}

fn read_grant_at(path: &Path) -> Option<Grant> {
    let file = open_private_read(path)?;
    let info = file.metadata().ok()?;
    if info.len() > 256 {
        return None;
    }
    serde_json::from_reader(file.take(257)).ok()
}

fn parse_loopback_origin_value(origin: &str) -> Option<u16> {
    if origin == "http://tauri.localhost" || origin == "https://tauri.localhost" {
        return Some(0);
    }
    for prefix in [
        "http://127.0.0.1:",
        "http://localhost:",
        "http://[::1]:",
    ] {
        if let Some(port_str) = origin.strip_prefix(prefix) {
            if port_str.is_empty() || port_str.len() > 5 || !port_str.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let port: u16 = port_str.parse().ok()?;
            if port > 0 {
                return Some(port);
            }
        }
    }
    None
}

pub(super) fn loopback_origin_port(headers: &HeaderMap) -> Option<u16> {
    if headers.get_all(header::ORIGIN).iter().count() != 1
        || headers.get_all("sec-fetch-site").iter().count() != 1
        || !headers
            .get("sec-fetch-site")
            .is_some_and(|site| site == "same-origin")
    {
        return None;
    }
    let origin = headers.get(header::ORIGIN)?.to_str().ok()?;
    parse_loopback_origin_value(origin)
}

pub(super) fn allowed(headers: &HeaderMap, port: u16) -> bool {
    port > 0 && loopback_origin_port(headers) == Some(port)
}

/// Validates read-only status checks (`GET /v2/platform/microlab/device`).
/// Browsers omit `Origin` on same-origin `GET` requests, sending `Sec-Fetch-Site: same-origin`
/// alongside `Host` / `X-Forwarded-Host` / `Referer`.
pub(super) fn allowed_status_read(headers: &HeaderMap) -> Option<u16> {
    if headers.get_all("sec-fetch-site").iter().count() != 1 {
        return None;
    }
    let site = headers.get("sec-fetch-site")?.to_str().ok()?;
    if site != "same-origin" {
        return None;
    }
    let origin_count = headers.get_all(header::ORIGIN).iter().count();
    if origin_count > 1 {
        return None;
    }
    if origin_count == 1 {
        let origin = headers.get(header::ORIGIN)?.to_str().ok()?;
        return parse_loopback_origin_value(origin);
    }
    if let Some(referer) = headers.get(header::REFERER).and_then(|v| v.to_str().ok()) {
        let origin_end = referer
            .find("://")
            .and_then(|idx| referer[idx + 3..].find('/').map(|rel| idx + 3 + rel))
            .unwrap_or(referer.len());
        return parse_loopback_origin_value(&referer[..origin_end]);
    }
    let parse_loopback_host = |raw: &str| -> Option<u16> {
        let trimmed = raw.split(',').next().unwrap_or("").trim();
        if trimmed == "tauri.localhost" || matches!(trimmed, "localhost" | "127.0.0.1" | "[::1]") {
            return Some(0);
        }
        parse_loopback_origin_value(&format!("http://{trimmed}"))
    };
    if let Some(forwarded) = headers.get("x-forwarded-host") {
        return forwarded.to_str().ok().and_then(parse_loopback_host);
    }
    if let Some(host_val) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
        return parse_loopback_host(host_val);
    }
    None
}

pub(super) fn vault_unavailable_error() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::FORBIDDEN,
        "microlab_device_unavailable",
        "Host token persistence is available only for local loopback Fullmag sessions.",
    )
}

fn vault_io_error() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::INTERNAL_SERVER_ERROR,
        "microlab_device_storage_failed",
        "Fullmag could not save the encrypted MicroLab token on this host.",
    )
}

pub(super) fn routes_with_sessions<S>(sessions: Arc<MicroLabSessions>) -> MethodRouter<S>
where
    S: Clone + Send + Sync + 'static,
{
    get(get_device_status)
        .put(put_device_settings)
        .delete(delete_device_token)
        .route_layer(Extension(sessions))
        .route_layer(axum::middleware::from_fn(no_store))
}

async fn get_device_status(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
) -> Result<Json<DeviceStatusResponse>, ApiError> {
    if let (Some(port), Some(path)) = (
        allowed_status_read(&headers),
        sessions.vault.profile_path(),
    ) {
        return Ok(Json(super::profile::status(path, port).await?));
    }
    Ok(Json(sessions.device_status(&headers)))
}

async fn put_device_settings(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
    payload: Result<Json<super::profile::Settings>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<DeviceStatusResponse>, ApiError> {
    if !sessions.can_manage_host_vault(&headers) {
        return Err(vault_unavailable_error());
    }
    let path = sessions.vault.profile_path().ok_or_else(super::profile::unavailable)?;
    let port = loopback_origin_port(&headers).ok_or_else(vault_unavailable_error)?;
    let settings = payload.map_err(|_| {
        ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "microlab_profile_request_invalid",
            "The MicroLab settings update is invalid.",
        )
    })?.0;
    Ok(Json(super::profile::configure(path, port, settings).await?))
}

async fn delete_device_token(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    if !sessions.can_manage_host_vault(&headers) {
        return Err(vault_unavailable_error());
    }
    if let Some(path) = sessions.vault.profile_path() {
        super::profile::logout(path, &headers, true, None).await?;
    }
    sessions.forget_host_device();
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn resume(
    sessions: &MicroLabSessions,
    headers: &HeaderMap,
    explicit: bool,
) -> Result<Response, ApiError> {
    if !sessions.vault.is_local_mode() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    if let Some(path) = sessions.vault.profile_path() {
        let Some(origin_port) = loopback_origin_port(headers) else {
            return Ok(StatusCode::NO_CONTENT.into_response());
        };
        return super::profile::resume(sessions, path, headers, origin_port, explicit).await;
    }
    let Some(origin_port) = loopback_origin_port(headers) else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    if sessions.is_device_signed_out() && !explicit {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }

    // 1. Try active container-local `/dev/shm` session grant first.
    if let Some(grant) = sessions.vault.read_shm_grant() {
        if origin_port > 0 && grant.port == origin_port {
            let response = restore(sessions, headers, Some(grant)).await?;
            if response.status() == StatusCode::OK {
                if explicit {
                    sessions.set_device_signed_out(false);
                }
                return Ok(response);
            }
        }
    }

    // 2. Fall back to the encrypted host vault (`cli-token-v1.enc`).
    let Some(saved_cli_token) = sessions.vault.load_token() else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };

    match sessions.authenticate(&saved_cli_token).await {
        Ok((upstream, user)) => {
            if sessions.vault.load_token().as_deref() != Some(saved_cli_token.as_str()) {
                return Ok(StatusCode::NO_CONTENT.into_response());
            }
            let created = sessions.register(upstream, user, None, None, true)?;
            sessions.set_device_signed_out(false);
            sessions
                .vault
                .write_shm_grant(origin_port, &created.session_handle);
            Ok(Json(created).into_response())
        }
        Err(error)
            if !explicit
                && matches!(
                    error.status,
                    StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                ) =>
        {
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        Err(error) => Err(error),
    }
}

pub(super) async fn restore(
    sessions: &MicroLabSessions,
    headers: &HeaderMap,
    grant: Option<Grant>,
) -> Result<Response, ApiError> {
    let Some(handle) = grant
        .filter(|grant| allowed(headers, grant.port))
        .and_then(|grant| HeaderValue::from_str(&grant.handle).ok())
        .and_then(|value| parse_session_handle(&value))
    else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    match sessions.status(&handle).await {
        Ok(identity) => Ok(Json(CreateSessionResponse {
            user_id: identity.user_id,
            username: identity.username,
            expires_at_ms: identity.expires_at_ms,
            session_handle: handle.clone(),
            host_token_saved: identity.host_token_saved,
            profile_revision: sessions.profile_revision(&handle)?,
        })
        .into_response()),
        Err(error) if error.status == StatusCode::UNAUTHORIZED => {
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        Err(error) => Err(error),
    }
}
