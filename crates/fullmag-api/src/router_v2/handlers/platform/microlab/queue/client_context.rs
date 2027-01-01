//! Optional, best-effort client context. All upstream traffic uses the authenticated queue.
use super::*;
use serde_json::json;
use uuid::Uuid;

pub(in super::super) const URL: &str =
    "https://amucontainers.orion.zfns.eu.org/api/v1/tasks/fullmag/client-context";

#[derive(Clone, Debug)]
pub(in super::super) struct Identity {
    pub(in super::super) attempt_id: String,
    pub(in super::super) slurm_job_id: Option<String>,
}

pub(in super::super) fn instance_id() -> Uuid {
    static ID: std::sync::OnceLock<Uuid> = std::sync::OnceLock::new();
    *ID.get_or_init(Uuid::new_v4)
}

fn text_ok(value: &serde_json::Value, max: usize) -> bool {
    value.as_str().is_some_and(|s| {
        !s.is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
    })
}

fn uuid_ok(value: &serde_json::Value) -> bool {
    value
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .is_some_and(|id| !id.is_nil())
}

fn valid(payload: &serde_json::Value) -> bool {
    let Some(obj) = payload.as_object() else {
        return false;
    };
    if obj.keys().any(|k| {
        !matches!(
            k.as_str(),
            "schema"
                | "event_id"
                | "task_id"
                | "expected_attempt_id"
                | "expected_slurm_job_id"
                | "event"
                | "context"
        )
    }) || payload["schema"] != "fullmag.client_context.v1"
        || !uuid_ok(&payload["event_id"])
        || !payload["task_id"].as_u64().is_some_and(|id| id > 0)
        || !text_ok(&payload["expected_attempt_id"], 128)
        || !matches!(
            payload["event"].as_str(),
            Some("attached" | "run_requested" | "detached")
        )
        || obj
            .get("expected_slurm_job_id")
            .is_some_and(|v| !text_ok(v, 128))
    {
        return false;
    }
    let Some(context) = payload["context"].as_object() else {
        return false;
    };
    if !uuid_ok(&payload["context"]["client_instance_id"]) {
        return false;
    }
    context.iter().all(|(key, value)| match key.as_str() {
        "client_instance_id" | "solve_id" => uuid_ok(value),
        "session_name" | "model_name" | "client_version" => text_ok(value, 100),
        "session_id" | "study_id" | "run_id" | "stage_id" => text_ok(value, 128),
        _ => false,
    })
}

// MPI and shared-runner tasks use reserved URIs whose legacy projections may
// omit application or use a mode outside the ordinary workspace allowlist.
// Keep this exception local to telemetry. Solve retains the stricter guard.
fn verify_context_ownership(
    detail: &UpstreamTaskDetail,
    task_id: u64,
    user_id: i64,
) -> Result<(), ApiError> {
    let Ok(expected_id) = i64::try_from(task_id) else {
        return Err(failure(StatusCode::FORBIDDEN));
    };
    if detail.id != Some(expected_id) || detail.owner_id != Some(user_id) {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    if matches!(
        detail.simulation_file.as_deref(),
        Some("fullmag://cpu-mpi" | "fullmag://runner")
    ) {
        if detail.status.trim().is_empty() {
            return Err(failure(StatusCode::BAD_GATEWAY));
        }
        Ok(())
    } else {
        verify_fullmag_task_ownership(detail, task_id, user_id)
    }
}

async fn identity(
    sessions: &MicroLabSessions,
    transport: &dyn QueueTransport,
    headers: &HeaderMap,
    task_id: u64,
) -> Option<Identity> {
    if task_id == 0 {
        return None;
    }
    let (catalog, _) = send(
        sessions,
        transport,
        headers,
        QUEUE_URL,
        &json!({"operation":"catalog"}),
        2 * 1024 * 1024,
    )
    .await
    .ok()?;
    let catalog: serde_json::Value = serde_json::from_slice(&catalog).ok()?;
    if catalog["operation"] != "catalog" || catalog["client_context_protocol"] != 1 {
        return None;
    }
    let handle = session_handle(headers).ok()?;
    let (session, user) = sessions.revalidate_session(&handle).await.ok()?;
    let reply = transport
        .request(
            reqwest::Method::GET,
            format!("{TASKS_API_PREFIX}/{task_id}"),
            &session.access_token,
            None,
            MAX_DETAIL_RESPONSE_BYTES,
        )
        .await
        .ok()?;
    if !reply.status.is_success() {
        return None;
    }
    let detail: UpstreamTaskDetail = serde_json::from_slice(&reply.bytes).ok()?;
    verify_context_ownership(&detail, task_id, user.id).ok()?;
    let raw: serde_json::Value = serde_json::from_slice(&reply.bytes).ok()?;
    let attempt_id = raw["attempt_id"].as_str()?.to_owned();
    let slurm_job_id = raw["slurm_job_id"].as_str().map(str::to_owned);
    if !text_ok(&json!(attempt_id), 128)
        || slurm_job_id
            .as_ref()
            .is_some_and(|s| !text_ok(&json!(s), 128))
    {
        return None;
    }
    let mut registry = sessions.registry.lock().ok()?;
    assert_session_current(&mut registry, &handle, &session).ok()?;
    Some(Identity {
        attempt_id,
        slurm_job_id,
    })
}

pub(super) async fn forward(
    sessions: &MicroLabSessions,
    transport: &dyn QueueTransport,
    headers: &HeaderMap,
    payload: &serde_json::Value,
) {
    if !valid(payload) {
        return;
    }
    let Some(id) = identity(
        sessions,
        transport,
        headers,
        payload["task_id"].as_u64().unwrap_or(0),
    )
    .await
    else {
        return;
    };
    if payload["expected_attempt_id"] != id.attempt_id
        || payload
            .get("expected_slurm_job_id")
            .and_then(|v| v.as_str())
            .is_some_and(|job| Some(job) != id.slurm_job_id.as_deref())
    {
        return;
    }
    if send(sessions, transport, headers, URL, payload, 1024)
        .await
        .is_err()
    {
        // The first response may have been lost. The event identity is unchanged.
        let _ = send(sessions, transport, headers, URL, payload, 1024).await;
    }
}

pub(in super::super) fn payload(
    task_id: u64,
    identity: &Identity,
    event: &str,
    context: serde_json::Value,
    binding: Option<Uuid>,
) -> serde_json::Value {
    use sha2::{Digest, Sha256};
    let mut context = context;
    if let Some(fields) = context.as_object_mut() {
        fields
            .entry("client_version")
            .or_insert_with(|| json!(env!("CARGO_PKG_VERSION")));
        fields.retain(|key, value| match key.as_str() {
            "client_instance_id" | "solve_id" => uuid_ok(value),
            "session_name" | "model_name" | "client_version" => text_ok(value, 100),
            "session_id" | "study_id" | "run_id" | "stage_id" => text_ok(value, 128),
            _ => false,
        });
    }
    let mut value = json!({"schema":"fullmag.client_context.v1", "task_id":task_id,
        "expected_attempt_id":identity.attempt_id, "event":event, "context":context});
    if let Some(job) = &identity.slurm_job_id {
        value["expected_slurm_job_id"] = json!(job);
    }
    // UUIDv8 derived from the complete event makes retries and recovery idempotent.
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&value).unwrap_or_default());
    if let Some(binding) = binding {
        hash.update(b"\0shared-runner-binding:");
        hash.update(binding.as_bytes());
    }
    let digest = hash.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    value["event_id"] = json!(Uuid::from_bytes(bytes));
    value
}

pub(in super::super) async fn emit(
    sessions: &MicroLabSessions,
    handle: &str,
    task_id: u64,
    event: &str,
    context: serde_json::Value,
) {
    emit_for_binding(sessions, handle, task_id, event, context, None).await;
}

pub(in super::super) async fn emit_for_binding(
    sessions: &MicroLabSessions,
    handle: &str,
    task_id: u64,
    event: &str,
    context: serde_json::Value,
    binding: Option<Uuid>,
) {
    // Telemetry must never delay or fail a computation indefinitely.
    let _ = tokio::time::timeout(Duration::from_secs(3), async {
        let mut headers = HeaderMap::new();
        let Ok(value) = axum::http::HeaderValue::from_str(handle) else {
            return;
        };
        headers.insert(SESSION_HEADER, value);
        let transport = ReqwestQueueTransport;
        if let Some(id) = identity(sessions, &transport, &headers, task_id).await {
            let body = payload(task_id, &id, event, context, binding);
            if valid(&body) {
                if send(sessions, &transport, &headers, URL, &body, 1024)
                    .await
                    .is_err()
                {
                    let _ = send(sessions, &transport, &headers, URL, &body, 1024).await;
                }
            }
        }
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reserved_uris_require_exact_task_and_owner() {
        for uri in ["fullmag://cpu-mpi", "fullmag://runner"] {
            let detail: UpstreamTaskDetail = serde_json::from_value(json!({
                "id": 17, "owner_id": 4, "application": null,
                "mode": "shared-runner", "simulation_file": uri, "status": "RUNNING"
            }))
            .unwrap();
            assert!(verify_context_ownership(&detail, 17, 4).is_ok());
            assert!(verify_context_ownership(&detail, 18, 4).is_err());
            assert!(verify_context_ownership(&detail, 17, 5).is_err());
            assert!(verify_fullmag_task_ownership(&detail, 17, 4).is_err());
        }
        let other: UpstreamTaskDetail = serde_json::from_value(json!({
            "id": 17, "owner_id": 4, "simulation_file": "fullmag://runner/other",
            "mode": "shared-runner", "status": "RUNNING"
        }))
        .unwrap();
        assert!(verify_context_ownership(&other, 17, 4).is_err());
    }

    #[test]
    fn validates_and_reuses_event_identity() {
        let id = Identity {
            attempt_id: "attempt".into(),
            slurm_job_id: Some("12".into()),
        };
        let context = json!({"client_instance_id":Uuid::new_v4(),"session_name":"Study"});
        let first = payload(2, &id, "run_requested", context.clone(), None);
        assert!(valid(&first));
        assert_eq!(first, payload(2, &id, "run_requested", context, None));
        let mut bad = first.clone();
        bad["context"]["session_name"] = json!("x".repeat(101));
        assert!(!valid(&bad));
        bad = first;
        bad["context"]["extra"] = json!(true);
        assert!(!valid(&bad));
    }

    #[test]
    fn shared_binding_events_are_stable_per_binding() {
        let id = Identity {
            attempt_id: "attempt".into(),
            slurm_job_id: Some("12".into()),
        };
        let context = json!({"client_instance_id":Uuid::new_v4(),"session_id":"session"});
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let attached = payload(2, &id, "attached", context.clone(), Some(first));
        assert_eq!(
            attached,
            payload(2, &id, "attached", context.clone(), Some(first))
        );
        assert_ne!(
            attached["event_id"],
            payload(2, &id, "attached", context.clone(), Some(second))["event_id"]
        );
        assert_ne!(
            attached["event_id"],
            payload(2, &id, "detached", context, Some(first))["event_id"]
        );
    }
}
