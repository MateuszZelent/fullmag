//! Shared container-private mutual-exclusion guard between HTTP Compute
//! submission and compiled verification checks (`R21`).
//!
//! Protocol (Unix-only; strict no-op on non-Unix hosts):
//! - Compiled verification gates (`scripts/docker_mcp_checks.py`,
//!   `execution_kind == "compiled"`) acquire `flock(LOCK_EX | LOCK_NB)` on
//!   `/tmp/fullmag-dev-locks/compiled-verification.lock` (or
//!   `FULLMAG_COMPILED_VERIFICATION_LOCK_PATH` in tests), run the full
//!   quiescence check while holding `LOCK_EX`, and hold `LOCK_EX` until `cargo`
//!   finishes.
//! - HTTP Compute / Solve / preparation / retry admission acquires
//!   `flock(LOCK_SH | LOCK_NB)` on the same lock file BEFORE writing durable
//!   `RunIntent` / queue / lease / preparation state and holds the RAII guard
//!   until durable publication completes:
//!   - Concurrent Solves share `LOCK_SH` without blocking each other.
//!   - While a compiled check holds `LOCK_EX`, Compute admission fails closed
//!     with HTTP `409 Conflict` (`code: "compiled_verification_in_progress"`).
//!   - The lock file is never unlinked (zero inode-split race) and crash
//!     recovery is automatic via kernel `flock` release on process exit.

use crate::error::ApiError;

#[cfg(unix)]
pub(crate) const DEFAULT_COMPILED_VERIFICATION_LOCK_PATH: &str =
    "/tmp/fullmag-dev-locks/compiled-verification.lock";

#[cfg(unix)]
pub(crate) const COMPILED_VERIFICATION_LOCK_ENV: &str =
    "FULLMAG_COMPILED_VERIFICATION_LOCK_PATH";

pub(crate) const COMPILED_VERIFICATION_IN_PROGRESS_CODE: &str =
    "compiled_verification_in_progress";

/// RAII shared-lock guard held across durable Compute / Solve / retry
/// admission so compiled verification checks cannot race against new runs.
#[derive(Debug)]
pub(crate) struct CompiledVerificationAdmissionGuard {
    #[cfg(unix)]
    _file: Option<std::fs::File>,
}

/// Acquire `flock(LOCK_SH | LOCK_NB)` on the compiled-verification mutex when
/// active (Docker DEV `backend` container or explicit test env override).
pub(crate) fn acquire_compute_admission_guard() -> Result<CompiledVerificationAdmissionGuard, ApiError>
{
    #[cfg(unix)]
    {
        let Some(path) = resolved_lock_path() else {
            return Ok(CompiledVerificationAdmissionGuard { _file: None });
        };
        acquire_compute_admission_guard_at(&path)
    }
    #[cfg(not(unix))]
    {
        Ok(CompiledVerificationAdmissionGuard {})
    }
}

#[cfg(unix)]
fn resolved_lock_path() -> Option<std::path::PathBuf> {
    if let Some(raw) = std::env::var_os(COMPILED_VERIFICATION_LOCK_ENV) {
        if !raw.is_empty() {
            return Some(std::path::PathBuf::from(raw));
        }
    }
    let is_docker_backend = std::env::var("FULLMAG_DOCKER_ROLE")
        .ok()
        .is_some_and(|role| role.trim() == "backend");
    if is_docker_backend && crate::live_accepted_execution::docker_api_only_runtime() {
        return Some(std::path::PathBuf::from(
            DEFAULT_COMPILED_VERIFICATION_LOCK_PATH,
        ));
    }
    None
}

#[cfg(unix)]
pub(crate) fn acquire_compute_admission_guard_at(
    path: &std::path::Path,
) -> Result<CompiledVerificationAdmissionGuard, ApiError> {
    use std::fs::{DirBuilder, OpenOptions};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    use std::os::unix::io::AsRawFd;

    let euid = unsafe { libc::geteuid() };
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).ok_or_else(|| {
        ApiError::internal("compiled verification lock path must have a parent directory")
    })?;

    if !parent.exists() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|error| {
                ApiError::internal(format!(
                    "failed to create compiled verification lock directory: {error}"
                ))
            })?;
    }
    let parent_meta = std::fs::symlink_metadata(parent).map_err(|error| {
        ApiError::internal(format!(
            "failed to inspect compiled verification lock directory: {error}"
        ))
    })?;
    if parent_meta.file_type().is_symlink() || !parent_meta.is_dir() || parent_meta.uid() != euid {
        return Err(ApiError::conflict_with_code(
            "compiled_verification_lock_unsafe",
            "compiled verification lock directory failed ownership/symlink safety verification",
        ));
    }

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(path)
        .map_err(|error| {
            if error.raw_os_error() == Some(libc::ELOOP) {
                ApiError::conflict_with_code(
                    "compiled_verification_lock_unsafe",
                    "compiled verification lock file must not be a symlink",
                )
            } else {
                ApiError::internal(format!(
                    "failed to open compiled verification lock file: {error}"
                ))
            }
        })?;

    let file_meta = file.metadata().map_err(|error| {
        ApiError::internal(format!(
            "failed to fstat compiled verification lock file: {error}"
        ))
    })?;
    if !file_meta.is_file() || file_meta.nlink() != 1 || file_meta.uid() != euid {
        return Err(ApiError::conflict_with_code(
            "compiled_verification_lock_unsafe",
            "compiled verification lock file failed regular-file/nlink/ownership verification",
        ));
    }

    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
    if rc != 0 {
        let error = std::io::Error::last_os_error();
        #[allow(unreachable_patterns)]
        let would_block = matches!(
            error.raw_os_error(),
            Some(libc::EWOULDBLOCK) | Some(libc::EAGAIN)
        );
        if would_block {
            return Err(ApiError::conflict_with_code(
                COMPILED_VERIFICATION_IN_PROGRESS_CODE,
                "A compiled verification check is currently running in this container; retry Compute submission after verification finishes.",
            ));
        }
        return Err(ApiError::internal(format!(
            "failed to acquire compiled verification shared lock: {error}"
        )));
    }

    Ok(CompiledVerificationAdmissionGuard { _file: Some(file) })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use std::fs::OpenOptions;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;

    #[test]
    fn exclusive_compiled_lock_blocks_compute_admission_and_release_restores_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let lock_path = dir.path().join("locks").join("compiled-verification.lock");

        // Shared admission succeeds initially and allows concurrent shared readers.
        let shared_a = acquire_compute_admission_guard_at(&lock_path)
            .expect("first shared guard must succeed");
        let shared_b = acquire_compute_admission_guard_at(&lock_path)
            .expect("concurrent shared guard must not block");
        drop(shared_a);
        drop(shared_b);

        // Acquire LOCK_EX (simulating `scripts/docker_mcp_checks.py` compiled gate).
        let ex_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(0o600)
            .open(&lock_path)
            .expect("open lock file for LOCK_EX");
        let rc = unsafe { libc::flock(ex_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(rc, 0, "LOCK_EX must succeed when no shared guard is held");

        // Compute admission MUST fail closed with HTTP 409 compiled_verification_in_progress.
        let err = acquire_compute_admission_guard_at(&lock_path)
            .expect_err("LOCK_EX must block Compute admission");
        assert_eq!(err.status, StatusCode::CONFLICT);
        assert_eq!(
            err.code.as_deref(),
            Some(COMPILED_VERIFICATION_IN_PROGRESS_CODE)
        );

        // Dropping the exclusive lock re-enables Compute admission immediately.
        drop(ex_file);
        let restored = acquire_compute_admission_guard_at(&lock_path)
            .expect("Compute admission must succeed after LOCK_EX release");
        drop(restored);
        assert!(lock_path.is_file(), "lock file must never be unlinked");
    }

    #[test]
    fn symlink_lock_file_fails_closed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real = dir.path().join("real.lock");
        std::fs::write(&real, b"").expect("write real file");
        let link = dir.path().join("symlink.lock");
        std::os::unix::fs::symlink(&real, &link).expect("create symlink");

        let err = acquire_compute_admission_guard_at(&link)
            .expect_err("symlink lock path must fail closed");
        assert_eq!(err.status, StatusCode::CONFLICT);
        assert_eq!(
            err.code.as_deref(),
            Some("compiled_verification_lock_unsafe")
        );
    }

    struct EnvLockGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        previous: Option<std::ffi::OsString>,
    }

    impl Drop for EnvLockGuard {
        fn drop(&mut self) {
            match self.previous.take() {
                Some(val) => std::env::set_var(COMPILED_VERIFICATION_LOCK_ENV, val),
                None => std::env::remove_var(COMPILED_VERIFICATION_LOCK_ENV),
            }
        }
    }

    #[tokio::test]
    async fn http_compute_submission_returns_409_while_exclusive_lock_is_held() {
        use axum::body::{to_bytes, Body};
        use axum::http::{header, Method, Request};
        use std::sync::{Mutex, OnceLock};
        use tower::ServiceExt;

        static ENV_MUTEX: OnceLock<Mutex<()>> = OnceLock::new();
        let lock_guard = ENV_MUTEX
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let dir = tempfile::tempdir().expect("tempdir");
        let lock_path = dir.path().join("locks").join("compiled-verification.lock");
        let previous = std::env::var_os(COMPILED_VERIFICATION_LOCK_ENV);
        std::env::set_var(COMPILED_VERIFICATION_LOCK_ENV, &lock_path);
        let _env_guard = EnvLockGuard {
            _lock: lock_guard,
            previous,
        };

        // Initialize lock file cleanly and acquire LOCK_EX (compiled verification gate).
        drop(acquire_compute_admission_guard_at(&lock_path).expect("init lock file"));
        let ex_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(0o600)
            .open(&lock_path)
            .expect("open lock file for LOCK_EX");
        let rc = unsafe { libc::flock(ex_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        assert_eq!(rc, 0);

        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let router = crate::router_v2::middleware::session_target::wrap_with_session_target(
            crate::router_v2::build_v2_router(),
            state,
        );

        let post_json = |uri: &str, payload: serde_json::Value| {
            Request::builder()
                .method(Method::POST)
                .uri(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&payload).unwrap()))
                .expect("build json request")
        };

        // 1. Compute command (`relax`) MUST fail closed with 409 compiled_verification_in_progress.
        let resp = router
            .clone()
            .oneshot(post_json(
                "/v2/sessions/current/simulation/commands",
                serde_json::json!({ "kind": "relax" }),
            ))
            .await
            .expect("infallible");
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body = to_bytes(resp.into_body(), 65_536).await.expect("body");
        let json: serde_json::Value = serde_json::from_slice(&body).expect("json error");
        assert_eq!(
            json.get("code").and_then(serde_json::Value::as_str),
            Some(COMPILED_VERIFICATION_IN_PROGRESS_CODE)
        );

        // 2. Non-compute control command (`stop`) is NOT blocked by compiled_verification_in_progress.
        let stop_resp = router
            .clone()
            .oneshot(post_json(
                "/v2/sessions/current/simulation/commands",
                serde_json::json!({ "kind": "stop" }),
            ))
            .await
            .expect("infallible");
        let stop_body = to_bytes(stop_resp.into_body(), 65_536).await.expect("body");
        let stop_json: serde_json::Value =
            serde_json::from_slice(&stop_body).unwrap_or(serde_json::Value::Null);
        assert_ne!(
            stop_json.get("code").and_then(serde_json::Value::as_str),
            Some(COMPILED_VERIFICATION_IN_PROGRESS_CODE)
        );

        // 3. Project-level durable Compute routes (`materialize_run`, `retry_run_task`,
        //    `command_batch` with `resume_admission`) MUST fail closed with 409 while
        //    `LOCK_EX` is held, while `pause_admission` / `cancel_admission` stay unblocked.
        let mat_resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v2/persistence/projects/proj-r21/runs/run-r21/materialization")
                    .body(Body::empty())
                    .expect("build materialize_run request"),
            )
            .await
            .expect("infallible");
        assert_eq!(mat_resp.status(), StatusCode::CONFLICT);
        let mat_body = to_bytes(mat_resp.into_body(), 65_536).await.expect("body");
        let mat_json: serde_json::Value = serde_json::from_slice(&mat_body).expect("json error");
        assert_eq!(
            mat_json.get("code").and_then(serde_json::Value::as_str),
            Some(COMPILED_VERIFICATION_IN_PROGRESS_CODE)
        );

        let retry_resp = router
            .clone()
            .oneshot(post_json(
                "/v2/persistence/projects/proj-r21/runs/run-r21/tasks/task-r21/retry",
                serde_json::json!({
                    "retry_id": "retry-r21-1",
                    "expected_catalog_revision": 1
                }),
            ))
            .await
            .expect("infallible");
        assert_eq!(retry_resp.status(), StatusCode::CONFLICT);
        let retry_body = to_bytes(retry_resp.into_body(), 65_536).await.expect("body");
        let retry_json: serde_json::Value = serde_json::from_slice(&retry_body).expect("json error");
        assert_eq!(
            retry_json.get("code").and_then(serde_json::Value::as_str),
            Some(COMPILED_VERIFICATION_IN_PROGRESS_CODE)
        );

        let resume_batch_resp = router
            .clone()
            .oneshot(post_json(
                "/v2/persistence/projects/proj-r21/batches/batch-r21/commands",
                serde_json::json!({
                    "command_id": "cmd-r21-resume",
                    "expected_revision": 1,
                    "action": "resume_admission",
                    "reason": "test"
                }),
            ))
            .await
            .expect("infallible");
        assert_eq!(resume_batch_resp.status(), StatusCode::CONFLICT);
        let resume_body = to_bytes(resume_batch_resp.into_body(), 65_536)
            .await
            .expect("body");
        let resume_json: serde_json::Value =
            serde_json::from_slice(&resume_body).expect("json error");
        assert_eq!(
            resume_json.get("code").and_then(serde_json::Value::as_str),
            Some(COMPILED_VERIFICATION_IN_PROGRESS_CODE)
        );

        for allowed_action in ["pause_admission", "cancel_admission"] {
            let ctrl_resp = router
                .clone()
                .oneshot(post_json(
                    "/v2/persistence/projects/proj-r21/batches/batch-r21/commands",
                    serde_json::json!({
                        "command_id": format!("cmd-r21-{allowed_action}"),
                        "expected_revision": 1,
                        "action": allowed_action,
                        "reason": "test"
                    }),
                ))
                .await
                .expect("infallible");
            let ctrl_body = to_bytes(ctrl_resp.into_body(), 65_536).await.expect("body");
            let ctrl_json: serde_json::Value =
                serde_json::from_slice(&ctrl_body).unwrap_or(serde_json::Value::Null);
            assert_ne!(
                ctrl_json.get("code").and_then(serde_json::Value::as_str),
                Some(COMPILED_VERIFICATION_IN_PROGRESS_CODE),
                "batch action {allowed_action} must stay allowed during compiled verification"
            );
        }

        // 4. Releasing LOCK_EX immediately re-allows Compute admission past the lock guard.
        drop(ex_file);
        let after_resp = router
            .clone()
            .oneshot(post_json(
                "/v2/sessions/current/simulation/commands",
                serde_json::json!({ "kind": "relax" }),
            ))
            .await
            .expect("infallible");
        let after_body = to_bytes(after_resp.into_body(), 65_536).await.expect("body");
        let after_json: serde_json::Value =
            serde_json::from_slice(&after_body).unwrap_or(serde_json::Value::Null);
        assert_ne!(
            after_json.get("code").and_then(serde_json::Value::as_str),
            Some(COMPILED_VERIFICATION_IN_PROGRESS_CODE),
            "after LOCK_EX release, Compute submission must not be rejected by compiled_verification_in_progress"
        );

        let after_retry = router
            .oneshot(post_json(
                "/v2/persistence/projects/proj-r21/runs/run-r21/tasks/task-r21/retry",
                serde_json::json!({
                    "retry_id": "retry-r21-2",
                    "expected_catalog_revision": 1
                }),
            ))
            .await
            .expect("infallible");
        let after_retry_body = to_bytes(after_retry.into_body(), 65_536).await.expect("body");
        let after_retry_json: serde_json::Value =
            serde_json::from_slice(&after_retry_body).unwrap_or(serde_json::Value::Null);
        assert_ne!(
            after_retry_json
                .get("code")
                .and_then(serde_json::Value::as_str),
            Some(COMPILED_VERIFICATION_IN_PROGRESS_CODE),
            "after LOCK_EX release, retry_run_task must pass the lock guard"
        );
    }
}
