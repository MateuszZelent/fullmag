//! Private transport to the MicroLab v2 allocation API. Only the local
//! coordinator can submit steps, transfer artifacts or acknowledge a delivery.
use super::{
    invalid_session_error, registry_unavailable, MicroLabSessions, ReqwestMicroLabAuthenticator,
};
use crate::error::ApiError;
use axum::http::{header, StatusCode};
use reqwest::Method;
use serde_json::Value;
use std::{sync::OnceLock, time::Duration};

mod routes;
pub(crate) use routes::{routes, RunnerApi};

const ROOT: &str = "https://amucontainers.orion.zfns.eu.org/api/v1/tasks/fullmag/runners";
const BLOCK: usize = 4 << 20;
const MAX_JSON: usize = 8 << 20;
static HTTP: OnceLock<ReqwestMicroLabAuthenticator> = OnceLock::new();

pub(super) struct Client<'a> {
    pub(super) sessions: &'a MicroLabSessions,
    pub(super) handle: &'a str,
    pub(super) owner: i64,
}

enum Body {
    Empty,
    Json(Value),
    Part(Vec<u8>),
}

fn unavailable() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::BAD_GATEWAY,
        "runner_unavailable",
        "No verified response from MicroLab. Refresh the runner before retrying.",
    )
}

pub(super) fn invalid_reply() -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::BAD_GATEWAY,
        "runner_invalid_reply",
        "MicroLab returned an incompatible runner response.",
    )
}

// A validation response can include the entire submitted scene. Discard its
// body while retaining the HTTP rejection so submit() can settle the request.
fn oversized_reply(status: StatusCode) -> ApiError {
    if status.is_client_error() || status.is_server_error() {
        rejected(status, &[])
    } else {
        invalid_reply()
    }
}

// Do not return an upstream error body (validation errors can contain input).
fn rejected(status: StatusCode, body: &[u8]) -> ApiError {
    if !status.is_client_error() && !status.is_server_error() {
        return invalid_reply();
    }
    let value = serde_json::from_slice::<Value>(body).ok();
    let code = value
        .as_ref()
        .and_then(|v| v["detail"].as_str())
        .filter(|s| {
            s.starts_with("RUNNER_")
                && s.len() <= 80
                && s.bytes()
                    .all(|b| b.is_ascii_uppercase() || b == b'_' || b.is_ascii_digit())
        });
    let reason = match (status, code) {
        (_, Some("RUNNER_DISABLED")) | (StatusCode::NOT_FOUND, None) =>
            "Shared runners are unavailable on this MicroLab server. No new allocation was requested.",
        (StatusCode::UNAUTHORIZED, _) => "Sign in to MicroLab again to reconnect to this runner.",
        (StatusCode::FORBIDDEN, _) => "This account cannot access this project or runner.",
        (StatusCode::NOT_FOUND, _) => "This runner or step is no longer available.",
        (_, Some("RUNNER_RELEASE_CHANGED")) => "The active image changed. Check availability again before reserving.",
        (_, Some("RUNNER_REPLAY_NOT_FOUND")) => "MicroLab has no receipt for the previous request. Refresh the runner list before starting a new reservation.",
        (_, Some("RUNNER_PROFILE_IN_USE")) => "There is already a runner for this project and profile. Refresh the list.",
        (_, Some("RUNNER_INCOMPATIBLE_LANE")) => "This runner does not support the requested method, precision or device.",
        (_, Some("RUNNER_NOT_ACCEPTING")) => "This runner is no longer accepting new work.",
        (_, Some("RUNNER_STORAGE_UNAVAILABLE")) => "Project storage is unavailable. Check MicroLab before retrying.",
        (StatusCode::PAYLOAD_TOO_LARGE, _) => "MicroLab rejected the request as too large. Check the study and mesh sizes.",
        (StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY, _) => "MicroLab rejected the request. Check resource limits and the study input.",
        (StatusCode::CONFLICT, _) => "The runner changed. Refresh its queue and check the current status.",
        _ => "MicroLab could not confirm the operation. Check the existing runner before retrying.",
    };
    let message = code.map_or_else(|| reason.to_string(), |c| format!("{reason} ({c})"));
    ApiError::with_status_and_code(status, code.unwrap_or("runner_request_failed"), message)
}

impl Client<'_> {
    fn check_owner(&self) -> Result<(), ApiError> {
        let session = self
            .sessions
            .registry
            .lock()
            .map_err(|_| registry_unavailable())?
            .session(self.handle)?;
        if session.user_id != self.owner || self.owner <= 0 {
            return Err(invalid_session_error());
        }
        Ok(())
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Body,
        binary: bool,
    ) -> Result<(Vec<u8>, Option<String>), ApiError> {
        self.check_owner()?;
        let token = self
            .sessions
            .ensure_fresh_access_token(self.handle, "")
            .await?;
        let client = HTTP
            .get_or_init(ReqwestMicroLabAuthenticator::new)
            .client()
            .map_err(|_| unavailable())?;
        let mut builder = client
            .request(method, format!("{ROOT}{path}"))
            .bearer_auth(token)
            .timeout(Duration::from_secs(60))
            .header(
                header::ACCEPT,
                if binary {
                    "application/octet-stream"
                } else {
                    "application/json"
                },
            );
        builder = match body {
            Body::Empty => builder,
            Body::Json(value) => builder.json(&value),
            Body::Part(bytes) => {
                if bytes.is_empty() || bytes.len() > BLOCK {
                    return Err(invalid_reply());
                }
                builder
                    .header(header::CONTENT_TYPE, "application/octet-stream")
                    .header("X-Content-Sha256", super::pools::sha256_hex(&bytes))
                    .body(bytes)
            }
        };
        let mut response = builder.send().await.map_err(|_| unavailable())?;
        let status = response.status();
        let digest = response
            .headers()
            .get("x-content-sha256")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let mut bytes = Vec::new();
        let limit = if status != StatusCode::OK {
            64 * 1024
        } else if binary {
            BLOCK
        } else {
            MAX_JSON
        };
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
            if bytes.len().saturating_add(chunk.len()) > limit {
                self.check_owner()?;
                return Err(oversized_reply(status));
            }
            bytes.extend_from_slice(&chunk);
        }
        self.check_owner()?;
        if status != StatusCode::OK {
            return Err(rejected(status, &bytes));
        }
        Ok((bytes, digest))
    }

    pub(super) async fn json(&self, path: &str, body: Option<Value>) -> Result<Value, ApiError> {
        let (method, body) = match body {
            Some(data) => (Method::POST, Body::Json(data)),
            None => (Method::GET, Body::Empty),
        };
        let (bytes, _) = self.request(method, path, body, false).await?;
        serde_json::from_slice(&bytes).map_err(|_| invalid_reply())
    }

    pub(super) async fn get(&self, path: &str) -> Result<Value, String> {
        self.json(path, None).await.map_err(|e| e.message)
    }

    pub(super) async fn post(&self, path: &str, body: Value) -> Result<Value, String> {
        self.json(path, Some(body)).await.map_err(|e| e.message)
    }

    pub(super) async fn upload(&self, path: &str, bytes: Vec<u8>) -> Result<Value, String> {
        let (bytes, _) = self
            .request(Method::PUT, path, Body::Part(bytes), false)
            .await
            .map_err(|e| e.message)?;
        serde_json::from_slice(&bytes).map_err(|_| invalid_reply().message)
    }

    pub(super) async fn part(&self, path: &str) -> Result<(Vec<u8>, String), String> {
        let (bytes, digest) = self
            .request(Method::GET, path, Body::Empty, true)
            .await
            .map_err(|e| e.message)?;
        Ok((bytes, digest.ok_or_else(|| invalid_reply().message)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_validation_errors_still_report_a_definite_rejection() {
        let err = oversized_reply(StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(err.message.contains("study input"));
        assert_eq!(
            oversized_reply(StatusCode::OK).status,
            StatusCode::BAD_GATEWAY
        );
        assert_eq!(
            oversized_reply(StatusCode::ACCEPTED).status,
            StatusCode::BAD_GATEWAY
        );
    }

    #[test]
    fn rejects_html_accepted_and_never_echoes_upstream_input() {
        let err = rejected(StatusCode::ACCEPTED, b"<html>not an allocation</html>");
        assert_eq!(err.status, StatusCode::BAD_GATEWAY);
        assert_eq!(err.code.as_deref(), Some("runner_invalid_reply"));
        let err = rejected(
            StatusCode::UNPROCESSABLE_ENTITY,
            br#"{"detail":[{"input":"private-model"}]}"#,
        );
        assert!(err
            .message
            .contains("Check resource limits and the study input."));
        assert!(!err.message.contains("Run or Relax"));
        assert!(!err.message.contains("private-model"));
        assert!(!rejected(
            StatusCode::CONFLICT,
            br#"{"detail":"RUNNER_SECRET\nprivate-model"}"#
        )
        .message
        .contains("private-model"));
    }
}
