//! The local launcher keeps the user's DPAPI profile outside the container.
//! Only private IPC can return a credential. HTTP exposes preferences and opaque handles.
use std::path::Path;

use axum::response::IntoResponse;
use serde_json::{json, Value};

use super::{device, invalid_session_error, ApiError, CreateSessionResponse, HeaderMap,
    Json, MicroLabSessions, Response, StatusCode};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
pub(super) struct Preferences {
    module_enabled: bool,
    remember_on_host: bool,
    auto_sign_in: bool,
    profile_revision: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    module_enabled: bool,
    remember_on_host: bool,
    auto_sign_in: bool,
    profile_revision: String,
}

// Deliberately neither Debug nor Serialize: 'load' may contain the raw token.
#[derive(Deserialize)]
struct Profile {
    enabled: bool,
    remember: bool,
    saved: bool,
    signed_out: bool,
    auto_sign_in: bool,
    revision: String,
    auth_revision: String,
    token: Option<String>,
}

impl Profile {
    fn status(self) -> device::DeviceStatusResponse {
        let can_resume = self.enabled && self.saved;
        device::DeviceStatusResponse {
            available: true,
            host_token_saved: self.saved,
            can_resume,
            preferences: Some(Preferences {
                module_enabled: self.enabled,
                remember_on_host: self.remember,
                auto_sign_in: self.auto_sign_in,
                profile_revision: self.revision,
            }),
        }
    }
}

pub(super) fn unavailable() -> ApiError {
    ApiError::with_status_and_code(StatusCode::SERVICE_UNAVAILABLE, "microlab_profile_unavailable",
        "Cannot access the user's MicroLab profile. Reconnect the local Fullmag launcher.")
}

pub(super) fn saved_login_conflict() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::CONFLICT,
        "microlab_saved_login_conflict",
        "A MicroLab login is saved on this host. To use a temporary session, first select Forget saved host token.",
    )
}

fn changed() -> ApiError {
    ApiError::with_status_and_code(StatusCode::CONFLICT, "microlab_profile_changed",
        "MicroLab settings changed on another Fullmag instance. Refresh and retry.")
}

#[cfg(unix)]
async fn exchange(path: &Path, mut payload: Vec<u8>) -> Result<Vec<u8>, ApiError> {
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::UnixStream};
    let mut stream = UnixStream::connect(path).await.map_err(|_| unavailable())?;
    payload.push(b'\n');
    stream.write_all(&payload).await.map_err(|_| unavailable())?;
    let mut reply = Vec::new();
    stream.take(2049).read_to_end(&mut reply).await.map_err(|_| unavailable())?;
    if reply.len() > 2048 {
        return Err(unavailable());
    }
    Ok(reply)
}

#[cfg(not(unix))]
async fn exchange(_: &Path, _: Vec<u8>) -> Result<Vec<u8>, ApiError> {
    Err(unavailable())
}

async fn request(path: &Path, body: Value) -> Result<Profile, ApiError> {
    let payload = serde_json::to_vec(&body).map_err(|_| unavailable())?;
    let reply = tokio::time::timeout(std::time::Duration::from_secs(10), exchange(path, payload))
        .await.map_err(|_| unavailable())??;
    let value: Value = serde_json::from_slice(&reply).map_err(|_| unavailable())?;
    match value["error"].as_str() {
        Some("changed") => return Err(changed()),
        Some("saved_login") => return Err(saved_login_conflict()),
        _ => {}
    }
    let profile: Profile = serde_json::from_value(value).map_err(|_| unavailable())?;
    let valid_revision = |value: &str| value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit());
    if !valid_revision(&profile.revision) || !valid_revision(&profile.auth_revision) {
        return Err(unavailable());
    }
    Ok(profile)
}

pub(super) async fn status(path: &Path, port: u16) -> Result<device::DeviceStatusResponse, ApiError> {
    Ok(request(path, json!({"op":"status", "port":port})).await?.status())
}

pub(super) async fn configure(path: &Path, port: u16, settings: Settings)
    -> Result<device::DeviceStatusResponse, ApiError> {
    // Older host helpers erase credentials on remember=false. Require the
    // same empty profile revision for the check and the actual write.
    if !settings.remember_on_host {
        let current = request(path, json!({"op":"status", "port":port})).await?;
        if current.revision != settings.profile_revision {
            return Err(changed());
        }
        if current.saved {
            return Err(saved_login_conflict());
        }
    }
    Ok(request(path, json!({"op":"configure", "port":port, "enabled":settings.module_enabled,
        "remember":settings.remember_on_host, "auto_sign_in":settings.auto_sign_in,
        "revision":settings.profile_revision})).await?.status())
}

pub(super) async fn logout(path: &Path, headers: &HeaderMap, forget: bool, revision: Option<&str>)
    -> Result<(), ApiError> {
    let port = device::loopback_origin_port(headers).ok_or_else(device::vault_unavailable_error)?;
    let mut body = json!({"op": if forget { "forget" } else { "signout" }, "port":port});
    if let Some(revision) = revision {
        body["revision"] = json!(revision);
    }
    request(path, body).await?;
    Ok(())
}

pub(super) async fn validate(sessions: &MicroLabSessions, handle: &str, revision: &str)
    -> Result<(), ApiError> {
    let path = sessions.vault.profile_path().ok_or_else(unavailable)?;
    let current = request(path, json!({"op":"status"})).await?;
    if current.auth_revision != revision {
        sessions.sign_out(handle)?;
        return Err(invalid_session_error());
    }
    if !current.enabled {
        return Err(ApiError::with_status_and_code(StatusCode::FORBIDDEN, "microlab_module_disabled",
            "MicroLab is disabled in this local Fullmag profile."));
    }
    Ok(())
}

pub(super) async fn login(sessions: &MicroLabSessions, path: &Path, headers: &HeaderMap,
    token: &str, remember: bool) -> Result<CreateSessionResponse, ApiError> {
    let port = device::loopback_origin_port(headers).ok_or_else(device::vault_unavailable_error)?;
    let current = request(path, json!({"op":"status", "port":port})).await?;
    if !remember && current.saved {
        return Err(saved_login_conflict());
    }
    let (upstream, user) = sessions.authenticate(token).await?;
    let account_id = user.id.to_string();
    let pending = sessions.reserve_session(upstream, user)?;
    // Only persist after both login and account validation succeeded. A concurrent
    // logout or settings change must win over the in-flight upstream request.
    let mut body = json!({"op":"temporary", "port":port, "revision":current.revision});
    if remember {
        body["op"] = json!("save");
        body["token"] = json!(token);
        body["account_id"] = json!(account_id);
    }
    let saved = request(path, body).await?;
    let created = pending.publish(Some(saved.revision), Some(saved.auth_revision), saved.saved)?;
    if remember {
        sessions.vault.write_shm_grant(port, &created.session_handle);
    } else {
        sessions.vault.clear_shm_grant();
    }
    Ok(created)
}

/// Existing work may only renew its own remembered login on the original port.
pub(super) async fn renewal_token(
    sessions: &MicroLabSessions, handle: &str, revision: &str,
) -> Result<Option<String>, ApiError> {
    let Some(grant) = sessions.vault.read_shm_grant().filter(|grant| grant.handle == handle) else {
        return Ok(None);
    };
    let path = sessions.vault.profile_path().ok_or_else(unavailable)?;
    let loaded = request(path, json!({"op":"load", "port":grant.port, "explicit":false})).await?;
    if loaded.auth_revision != revision || !loaded.enabled || loaded.signed_out {
        return Err(invalid_session_error());
    }
    Ok(loaded.token.filter(|_| loaded.saved && loaded.auto_sign_in))
}

pub(super) async fn resume(sessions: &MicroLabSessions, path: &Path, headers: &HeaderMap,
    port: u16, explicit: bool) -> Result<Response, ApiError> {
    let loaded = request(path, json!({"op":"load", "port":port, "explicit":explicit})).await?;
    let Some(token) = loaded.token.filter(|_| loaded.enabled && loaded.saved &&
        (explicit || (loaded.auto_sign_in && !loaded.signed_out))) else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    if let Some(grant) = sessions.vault.read_shm_grant() {
        if grant.port == port && sessions.auth_revision(&grant.handle)?.as_ref() == Some(&loaded.auth_revision) {
            let response = device::restore(sessions, headers, Some(grant)).await?;
            if response.status() == StatusCode::OK {
                return Ok(response);
            }
        }
    }
    let (upstream, user) = match sessions.authenticate(&token).await {
        Ok(identity) => identity,
        Err(error) if !explicit && matches!(error.status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
            logout(path, headers, false, Some(&loaded.revision)).await?;
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        Err(error) => return Err(error),
    };
    let pending = sessions.reserve_session(upstream, user)?;
    let op = if loaded.signed_out { "unlock" } else { "status" };
    let current = request(path, json!({"op":op, "port":port, "revision":loaded.revision})).await?;
    let created = pending.publish(Some(current.revision), Some(current.auth_revision), current.saved)?;
    sessions.vault.write_shm_grant(port, &created.session_handle);
    Ok(Json(created).into_response())
}
