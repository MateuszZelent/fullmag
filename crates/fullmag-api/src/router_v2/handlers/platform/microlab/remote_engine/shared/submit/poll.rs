//! Read-only monitoring of an already accepted runner step.
use super::{ApiError, Duration, Notify, StatusCode, Value, CANCELLED, UNKNOWN};
use std::future::Future;

pub(super) fn interval(state: &str) -> Duration {
    Duration::from_secs(match state {
        "running" => 12,
        "ready" => 3,
        _ => 2,
    })
}

pub(super) struct ReadError {
    pub(super) message: String,
    delays: &'static [u64],
}

impl ReadError {
    fn retry_after(&self, failures: usize, remaining: Duration) -> Option<Duration> {
        let wait = Duration::from_secs(*self.delays.get(failures)?);
        (wait < remaining).then_some(wait)
    }

    // The receipt can become visible before its entry in the paginated queue.
    pub(super) fn missing() -> Self {
        Self {
            message: UNKNOWN.to_owned(),
            delays: &[2, 4, 6],
        }
    }
}

impl From<String> for ReadError {
    fn from(message: String) -> Self {
        Self {
            message,
            delays: &[],
        }
    }
}

impl From<ApiError> for ReadError {
    fn from(error: ApiError) -> Self {
        let code = error.code.as_deref();
        let http = code == Some("runner_request_failed");
        let transient = code == Some("runner_unavailable")
            || http
                && (error.status.is_server_error()
                    || matches!(
                        error.status,
                        StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
                    ));
        // The transport already sanitizes the message. Do not label local
        // transport or decoding errors with a synthesized gateway status.
        let message = if http || code.is_some_and(|c| c.starts_with("RUNNER_")) {
            format!(
                "Runner status (HTTP {}): {}",
                error.status.as_u16(),
                error.message
            )
        } else {
            error.message
        };
        Self {
            message,
            delays: if transient { &[5, 10, 20, 40, 60] } else { &[] },
        }
    }
}

// Stop can arrive before registration, during the delay or inside a GET.
// Only the coordinator's separate stop path may send a cancellation request.
pub(super) async fn observe<F>(
    stop: &Notify,
    cancelled: impl FnOnce() -> bool,
    delay: Duration,
    mut read: impl FnMut() -> F,
) -> Result<Value, String>
where
    F: Future<Output = Result<Value, ReadError>>,
{
    let wake = stop.notified();
    if cancelled() {
        return Err(CANCELLED.into());
    }
    let cycle = async {
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
        let mut failures = 0;
        loop {
            let error = match tokio::time::timeout_at(deadline, read()).await {
                Ok(Ok(step)) => return Ok(step),
                Ok(Err(error)) => error,
                Err(_) => return Err(UNKNOWN.into()),
            };
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let Some(wait) = error.retry_after(failures, remaining) else {
                return Err(error.message);
            };
            failures += 1;
            tokio::time::sleep(wait).await;
        }
    };
    tokio::select! {
        biased;
        _ = wake => Err(CANCELLED.into()),
        result = cycle => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};

    #[test]
    fn only_transient_status_reads_back_off() {
        let read =
            |status, code| ReadError::from(ApiError::with_status_and_code(status, code, "x"));
        for status in [408, 429, 500, 503] {
            let error = read(
                StatusCode::from_u16(status).unwrap(),
                "runner_request_failed",
            );
            assert_eq!(error.delays, &[5, 10, 20, 40, 60]);
            assert!(error.message.contains(&format!("HTTP {status}")));
        }
        let transport = read(StatusCode::BAD_GATEWAY, "runner_unavailable");
        assert_eq!(transport.retry_after(4, Duration::from_secs(60)), None);
        assert_eq!(transport.retry_after(5, Duration::from_secs(180)), None);
        assert_eq!(
            transport.retry_after(4, Duration::from_secs(61)),
            Some(Duration::from_secs(60))
        );
        assert!(!transport.message.contains("HTTP"));
        for status in [400, 401, 403, 404, 409, 422] {
            let error = read(
                StatusCode::from_u16(status).unwrap(),
                "runner_request_failed",
            );
            assert!(error.delays.is_empty());
        }
        assert!(read(StatusCode::BAD_GATEWAY, "runner_invalid_reply")
            .delays
            .is_empty());
        assert!(read(StatusCode::SERVICE_UNAVAILABLE, "RUNNER_DISABLED")
            .delays
            .is_empty());
        assert!(ReadError::from(super::super::CONFLICT.to_owned())
            .delays
            .is_empty());
        assert_eq!(ReadError::missing().delays, &[2, 4, 6]);
        assert_eq!(interval("running"), Duration::from_secs(12));
        assert_eq!(interval("ready"), Duration::from_secs(3));
        assert_eq!(interval("dispatching"), Duration::from_secs(2));
    }

    #[tokio::test]
    async fn status_retries_are_bounded_and_stop_interrupts_in_flight_reads() {
        let stop = Notify::new();
        let transient = || ReadError {
            message: "no response".into(),
            delays: &[0, 0, 0, 0, 0],
        };
        let mut calls = 0;
        let result = observe(
            &stop,
            || false,
            Duration::ZERO,
            || {
                calls += 1;
                ready(if calls <= 4 {
                    Err(transient())
                } else {
                    Ok(Value::Bool(true))
                })
            },
        )
        .await;
        assert_eq!(result, Ok(Value::Bool(true)));
        assert_eq!(calls, 5);

        calls = 0;
        let result = observe(
            &stop,
            || false,
            Duration::ZERO,
            || {
                calls += 1;
                ready(Err(transient()))
            },
        )
        .await;
        assert_eq!(result.unwrap_err(), "no response");
        assert_eq!(calls, 6);

        let cancelled = observe(
            &stop,
            || true,
            Duration::ZERO,
            || -> std::future::Ready<Result<Value, ReadError>> { panic!("unexpected GET") },
        )
        .await;
        assert_eq!(cancelled.unwrap_err(), CANCELLED);
        let interrupted = observe(
            &stop,
            || false,
            Duration::ZERO,
            || {
                stop.notify_waiters();
                pending()
            },
        );
        let result = tokio::time::timeout(Duration::from_secs(1), interrupted)
            .await
            .unwrap();
        assert_eq!(result.unwrap_err(), CANCELLED);

        let waiting = observe(
            &stop,
            || false,
            interval("running"),
            || -> std::future::Ready<Result<Value, ReadError>> { panic!("unexpected GET") },
        );
        let (result, ()) = tokio::join!(biased; waiting, async { stop.notify_waiters() });
        assert_eq!(result.unwrap_err(), CANCELLED);
    }
}
