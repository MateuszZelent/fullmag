use super::*;
use crate::server_mode::ServerDeploymentMode;
use axum::response::IntoResponse;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    pub(super) port: u16,
    pub(super) handle: String,
}

fn allowed(headers: &HeaderMap, port: u16) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return false;
    };
    port > 0
        && headers.get_all(header::ORIGIN).iter().count() == 1
        && headers.get_all("sec-fetch-site").iter().count() == 1
        && headers
            .get("sec-fetch-site")
            .is_some_and(|site| site == "same-origin")
        && ["127.0.0.1", "localhost"]
            .iter()
            .any(|host| origin.as_bytes() == format!("http://{host}:{port}").as_bytes())
}

#[cfg(target_os = "linux")]
fn read_grant() -> Option<Grant> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open("/dev/shm/fullmag-microlab-v1.json")
        .ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file() || info.mode() & 0o777 != 0o600 || info.len() > 256 {
        return None;
    }
    serde_json::from_reader(file.take(257)).ok()
}

#[cfg(not(target_os = "linux"))]
fn read_grant() -> Option<Grant> {
    None
}

pub(super) async fn resume(
    sessions: &MicroLabSessions,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    // The launcher stages only an opaque handle in this DEV backend's own tmpfs.
    // No browser API can enroll a device or read the Windows credential.
    if std::env::var("FULLMAG_BACKEND_CARGO_PROFILE").as_deref() != Ok("backend-dev")
        || ServerDeploymentMode::from_env() != Ok(ServerDeploymentMode::Local)
    {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    restore(sessions, headers, read_grant()).await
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
            session_handle: handle,
        })
        .into_response()),
        Err(error) if error.status == StatusCode::UNAUTHORIZED => {
            Ok(StatusCode::NO_CONTENT.into_response())
        }
        Err(error) => Err(error),
    }
}
