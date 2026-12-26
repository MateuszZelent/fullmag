//! Public local bridge. Only the coordinator controls individual executions.
//! Deserialize replies into projections to keep node paths, bearer credentials
//! and future private fields out of browser responses.
use super::super::{
    no_store, pools::meets_pcss_resource_minimum, queue::Partition, session_handle,
    MicroLabSessions,
};
use super::{invalid_reply, Client};
use crate::{error::ApiError, server_mode::ServerDeploymentMode};
use axum::{
    extract::{DefaultBodyLimit, Extension, Path, Query},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use utoipa::{OpenApi, ToSchema};
use uuid::Uuid;

#[derive(OpenApi)]
#[openapi(paths(list, readiness, reserve, detail, log, control))]
pub(crate) struct RunnerApi;

pub(crate) fn routes<S: Clone + Send + Sync + 'static>(
    sessions: Arc<MicroLabSessions>,
) -> Router<S> {
    Router::new()
        .route("/v2/platform/microlab/runners", get(list).post(reserve))
        .route("/v2/platform/microlab/runners/readiness", get(readiness))
        .route("/v2/platform/microlab/runners/:runner_id", get(detail))
        .route("/v2/platform/microlab/runners/:runner_id/log", get(log))
        .route(
            "/v2/platform/microlab/runners/:runner_id/control",
            post(control),
        )
        .layer(DefaultBodyLimit::max(4096))
        .layer(Extension(sessions))
        .layer(axum::middleware::from_fn(no_store))
}

#[derive(Deserialize, Serialize, ToSchema)]
struct RunnerConfiguration {
    partition: Partition,
    num_cpus: u32,
    memory_gb: u32,
    time_limit: String,
    idle_seconds: u32,
}

#[derive(Deserialize, Serialize, ToSchema)]
struct RunnerSummary {
    #[schema(value_type = String, format = "uuid")]
    runner_id: Uuid,
    task_id: i64,
    slurm_job_id: Option<String>,
    #[schema(required = true, nullable = true)]
    #[serde(deserialize_with = "required_nullable_project")]
    project_id: Option<i64>,
    profile: String,
    cluster: String,
    configuration: RunnerConfiguration,
    release: String,
    sif_sha256: String,
    lanes: Vec<String>,
    state: String,
    task_status: String,
    accepting: bool,
    reason: Option<String>,
    submitted_at: Option<String>,
    queued_at: String,
    started_at: Option<String>,
    ended_at: Option<String>,
    server_time: String,
    heartbeat: Option<String>,
    idle_since: Option<String>,
    expires_at: Option<String>,
    name: String,
    remaining_seconds: Option<i64>,
    busy: bool,
    ready_count: u32,
    staging_count: u32,
    pending_deliveries: u32,
    active_execution_id: Option<String>,
}

#[derive(Deserialize, Serialize, ToSchema)]
struct RunnerList {
    protocol: u32,
    items: Vec<RunnerSummary>,
    before: Option<i64>,
}

#[derive(Deserialize, Serialize, ToSchema)]
struct RunnerReadiness {
    protocol: u32,
    #[schema(required = true, nullable = true)]
    #[serde(deserialize_with = "required_nullable_project")]
    project_id: Option<i64>,
    partition: Partition,
    can_reserve: bool,
    release: Option<String>,
    sif_sha256: Option<String>,
    existing_runner_id: Option<String>,
    reasons: Vec<String>,
    lanes: Vec<String>,
}

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct RunnerReserve {
    #[schema(value_type = String, format = "uuid")]
    request_id: Uuid,
    #[schema(required = true, nullable = true)]
    #[serde(deserialize_with = "required_nullable_project")]
    project_id: Option<i64>,
    partition: Partition,
    name: String,
    num_cpus: u32,
    memory_gb: u32,
    time_limit: String,
    idle_seconds: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_release: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_sif_sha256: Option<String>,
}

fn required_nullable_project<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let id = Option::<i64>::deserialize(deserializer)?;
    if id.is_some_and(|id| id <= 0) {
        return Err(serde::de::Error::custom(
            "project_id must be positive or null",
        ));
    }
    Ok(id)
}

fn valid_image(release: &str, digest: &str) -> bool {
    let lowercase_hex = |s: &str| {
        s.bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
    };
    release.split_once('-').is_some_and(|(commit, build)| {
        commit.len() == 12 && build.len() == 20 && lowercase_hex(commit) && lowercase_hex(build)
    }) && digest.len() == 64
        && lowercase_hex(digest)
}

impl RunnerReadiness {
    fn has_valid_image(&self) -> bool {
        match (self.release.as_deref(), self.sif_sha256.as_deref()) {
            (Some(release), Some(digest)) => valid_image(release, digest),
            (None, None) => !self.can_reserve,
            _ => false,
        }
    }
}

impl RunnerReserve {
    fn request(&self) -> Result<Value, ApiError> {
        if self.project_id.is_some_and(|id| id <= 0) {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "runner_invalid_project",
                "project_id must be positive or null.",
            ));
        }
        let mut payload = json!(self);
        match (
            self.expected_release.as_deref(),
            self.expected_sif_sha256.as_deref(),
        ) {
            (Some(release), Some(digest)) if valid_image(release, digest) => {
                if !meets_pcss_resource_minimum(self.num_cpus, self.memory_gb) {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "runner_invalid_resources",
                        "New shared runner reservations require at least 10 CPUs and 24 GB of memory.",
                    ));
                }
            }
            // Recover an uncertain submission saved by an older client. An
            // unpinned request must never create a new allocation.
            (None, None) => payload["replay_only"] = json!(true),
            _ => {
                return Err(ApiError::with_status_and_code(
                    StatusCode::BAD_REQUEST,
                    "runner_invalid_image",
                    "Check the image release and SHA-256 before reserving a runner.",
                ))
            }
        }
        Ok(payload)
    }
}

#[derive(Deserialize, Serialize, ToSchema)]
struct RunnerReceipt {
    #[schema(value_type = String, format = "uuid")]
    runner_id: Uuid,
    task_id: i64,
}

#[derive(Deserialize, Serialize, ToSchema)]
struct RunnerBinding {
    binding_id: String,
    client_instance_id: String,
    session_id: String,
    document_id: String,
}

#[derive(Deserialize, Serialize, ToSchema)]
struct RunnerStep {
    execution_id: String,
    run_id: String,
    step_id: String,
    revision: u64,
    binding_id: String,
    ready_seq: Option<u64>,
    state: String,
    version: u64,
    input_sha256: Option<String>,
    delivery_id: Option<String>,
    manifest_sha256: Option<String>,
    reason: Option<String>,
    created_at: String,
    session_id: String,
    document_id: String,
    position: Option<u64>,
    started_at: Option<String>,
    finished_at: Option<String>,
    delivery: Option<String>,
    client_instance_id: String,
    cleanup_error: Option<String>,
    overdue: bool,
}

#[derive(Deserialize, Serialize, ToSchema)]
struct RunnerDetail {
    #[serde(flatten)]
    summary: RunnerSummary,
    bindings: Vec<RunnerBinding>,
    steps: Vec<RunnerStep>,
    next_offset: Option<u64>,
}

#[derive(Deserialize, Serialize, ToSchema)]
struct RunnerLog {
    #[schema(value_type = String, format = "uuid")]
    runner_id: Uuid,
    task_id: i64,
    slurm_job_id: String,
    stdout: String,
    stderr: String,
    truncated: bool,
    reason: Option<String>,
    diagnostic: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum RunnerAction {
    Resume,
    Release,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct RunnerControl {
    #[schema(value_type = String, format = "uuid")]
    request_id: Uuid,
    action: RunnerAction,
}

#[derive(Deserialize, Serialize, ToSchema)]
struct RunnerControlReceipt {
    #[schema(value_type = String, format = "uuid")]
    runner_id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_id: Option<i64>,
    state: String,
}

async fn send<T: DeserializeOwned>(
    sessions: &MicroLabSessions,
    headers: &HeaderMap,
    path: &str,
    body: Option<Value>,
) -> Result<T, ApiError> {
    if ServerDeploymentMode::from_env() != Ok(ServerDeploymentMode::Local) {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "remote_engine_local_only",
            "Manage PCSS runners from a local Fullmag client.",
        ));
    }
    let handle = session_handle(headers)?;
    let (_, user) = sessions.revalidate_session(&handle).await?;
    let client = Client {
        sessions,
        handle: &handle,
        owner: user.id,
    };
    let value = client.json(path, body).await?;
    serde_json::from_value(value).map_err(|_| invalid_reply())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    before: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    project_id: Option<i64>,
    partition: Partition,
}

fn readiness_path(scope: &Scope) -> Result<String, ApiError> {
    if scope.project_id.is_some_and(|id| id <= 0) {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "runner_invalid_project",
            "project_id must be positive or omitted.",
        ));
    }
    let partition = json!(scope.partition);
    let partition = partition.as_str().ok_or_else(invalid_reply)?;
    Ok(match scope.project_id {
        Some(id) => format!("/readiness?project_id={id}&partition={partition}"),
        None => format!("/readiness?partition={partition}"),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    #[serde(default)]
    offset: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LogQuery {
    slurm_job_id: u64,
}

#[utoipa::path(get, path="/v2/platform/microlab/runners", tag="platform",
    operation_id="platform_list_microlab_runners",
    params(("x-fullmag-microlab-session" = String, Header), ("before" = Option<u64>, Query)),
    responses((status=200, description="Account runners in descending task order", body=RunnerList)))]
async fn list(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
    Query(page): Query<Page>,
) -> Result<Json<RunnerList>, ApiError> {
    let path = page
        .before
        .map(|id| format!("?before={id}"))
        .unwrap_or_default();
    let data: RunnerList = send(&sessions, &headers, &path, None).await?;
    if data.protocol != 2 || data.items.iter().any(|r| r.cluster != "pcss") {
        return Err(invalid_reply());
    }
    Ok(Json(data))
}

#[utoipa::path(get, path="/v2/platform/microlab/runners/readiness", tag="platform",
    operation_id="platform_get_microlab_runner_readiness",
    params(("x-fullmag-microlab-session" = String, Header), ("project_id" = Option<i64>, Query), ("partition" = Partition, Query)),
    responses((status=200, description="Availability, qualified solver lanes and the selected image release and SHA-256", body=RunnerReadiness)))]
async fn readiness(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
    Query(scope): Query<Scope>,
) -> Result<Json<RunnerReadiness>, ApiError> {
    let path = readiness_path(&scope)?;
    let data: RunnerReadiness = send(&sessions, &headers, &path, None).await?;
    if data.protocol != 2
        || data.project_id != scope.project_id
        || data.partition != scope.partition
        || !data.has_valid_image()
    {
        return Err(invalid_reply());
    }
    Ok(Json(data))
}

#[utoipa::path(post, path="/v2/platform/microlab/runners", tag="platform",
    operation_id="platform_reserve_microlab_runner",
    params(("x-fullmag-microlab-session" = String, Header)), request_body=RunnerReserve,
    responses((status=200, description="Allocation identity for this idempotent request", body=RunnerReceipt)))]
async fn reserve(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
    Json(body): Json<RunnerReserve>,
) -> Result<Json<RunnerReceipt>, ApiError> {
    let data: RunnerReceipt = send(&sessions, &headers, "", Some(body.request()?)).await?;
    if data.runner_id.is_nil() || data.task_id <= 0 {
        return Err(invalid_reply());
    }
    Ok(Json(data))
}

#[utoipa::path(get, path="/v2/platform/microlab/runners/{runner_id}", tag="platform",
    operation_id="platform_get_microlab_runner",
    params(("x-fullmag-microlab-session" = String, Header), ("runner_id" = String, Path), ("offset" = Option<u32>, Query)),
    responses((status=200, description="Bound sessions, FIFO queue and step history", body=RunnerDetail)))]
async fn detail(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(page): Query<History>,
) -> Result<Json<RunnerDetail>, ApiError> {
    let data: RunnerDetail = send(
        &sessions,
        &headers,
        &format!("/{id}?offset={}", page.offset),
        None,
    )
    .await?;
    if data.summary.runner_id != id || data.summary.cluster != "pcss" {
        return Err(invalid_reply());
    }
    Ok(Json(data))
}

#[utoipa::path(get, path="/v2/platform/microlab/runners/{runner_id}/log", tag="platform",
    operation_id="platform_get_microlab_runner_log",
    params(("x-fullmag-microlab-session" = String, Header), ("runner_id" = String, Path), ("slurm_job_id" = String, Query)),
    responses((status=200, description="Redacted Slurm output for a pinned allocation", body=RunnerLog)))]
async fn log(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(query): Query<LogQuery>,
) -> Result<Json<RunnerLog>, ApiError> {
    let data: RunnerLog = send(
        &sessions,
        &headers,
        &format!("/{id}/log?slurm_job_id={}", query.slurm_job_id),
        None,
    )
    .await?;
    if data.runner_id != id || data.slurm_job_id != query.slurm_job_id.to_string() {
        return Err(invalid_reply());
    }
    Ok(Json(data))
}

#[utoipa::path(post, path="/v2/platform/microlab/runners/{runner_id}/control", tag="platform",
    operation_id="platform_control_microlab_runner",
    params(("x-fullmag-microlab-session" = String, Header), ("runner_id" = String, Path)), request_body=RunnerControl,
    responses((status=200, description="Resume a held allocation or drain after accepted work", body=RunnerControlReceipt)))]
async fn control(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(cmd): Json<RunnerControl>,
) -> Result<Json<RunnerControlReceipt>, ApiError> {
    let (action, body) = match cmd.action {
        RunnerAction::Release => (
            "release",
            json!({"request_id":cmd.request_id,"mode":"drain"}),
        ),
        RunnerAction::Resume => ("resume", json!({"request_id":cmd.request_id})),
    };
    let data: RunnerControlReceipt =
        send(&sessions, &headers, &format!("/{id}/{action}"), Some(body)).await?;
    if data.runner_id != id {
        return Err(invalid_reply());
    }
    Ok(Json(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: &str = "0123456789ab-0123456789abcdef0123";

    #[test]
    fn personal_runner_uses_null_in_bodies_and_omits_project_from_readiness_query() {
        let scope: Scope = serde_json::from_value(json!({"partition":"standard"})).unwrap();
        assert_eq!(
            readiness_path(&scope).unwrap(),
            "/readiness?partition=standard"
        );
        let scope: Scope =
            serde_json::from_value(json!({"project_id":11,"partition":"standard"})).unwrap();
        assert_eq!(
            readiness_path(&scope).unwrap(),
            "/readiness?project_id=11&partition=standard"
        );
        let invalid: Scope =
            serde_json::from_value(json!({"project_id":0,"partition":"standard"})).unwrap();
        assert!(readiness_path(&invalid).is_err());
        let reply = json!({"protocol":2,"project_id":null,"partition":"standard",
            "can_reserve":false,"reasons":[],"lanes":[]});
        let parsed: RunnerReadiness = serde_json::from_value(reply.clone()).unwrap();
        assert!(json!(parsed).get("project_id").unwrap().is_null());
        let mut missing = reply.clone();
        missing.as_object_mut().unwrap().remove("project_id");
        assert!(serde_json::from_value::<RunnerReadiness>(missing).is_err());
        let mut invalid = reply;
        invalid["project_id"] = json!(-1);
        assert!(serde_json::from_value::<RunnerReadiness>(invalid).is_err());
        let body = json!({"request_id":Uuid::new_v4(),"project_id":null,"partition":"standard",
            "name":"Test","num_cpus":10,"memory_gb":24,"time_limit":"00:30:00","idle_seconds":300});
        let reserve: RunnerReserve = serde_json::from_value(body).unwrap();
        assert!(reserve
            .request()
            .unwrap()
            .get("project_id")
            .unwrap()
            .is_null());
    }

    #[test]
    fn readiness_cannot_offer_an_unidentified_image() {
        let mut reply: RunnerReadiness = serde_json::from_value(json!({
            "protocol":2,"project_id":26,"partition":"standard",
            "can_reserve":true,"reasons":[],"lanes":["fdm:double"]
        }))
        .unwrap();
        assert!(!reply.has_valid_image());
        reply.can_reserve = false;
        assert!(reply.has_valid_image());
        reply.release = Some(RELEASE.into());
        assert!(!reply.has_valid_image());
        reply.sif_sha256 = Some("b".repeat(64));
        reply.can_reserve = true;
        assert!(reply.has_valid_image());
        assert_eq!(json!(reply)["release"], RELEASE);
        for bad in [
            "",
            "BAD",
            "abcdef012345-0123456789abcdef0123/other",
            "0123456789ab-0123456789abcdef012G",
        ] {
            assert!(!valid_image(bad, &"1".repeat(64)));
        }
        for bad in [
            "0".repeat(63),
            "0".repeat(65),
            "A".repeat(64),
            "z".repeat(64),
        ] {
            assert!(!valid_image(RELEASE, &bad));
        }
    }

    #[test]
    fn reservation_is_bound_to_the_image_checked_by_the_user() {
        let mut request = json!({
            "request_id":Uuid::new_v4().to_string(),"project_id":26,"partition":"standard",
            "name":"Test","num_cpus":4,"memory_gb":8,"time_limit":"00:30:00","idle_seconds":300
        });
        let legacy: RunnerReserve = serde_json::from_value(request.clone()).unwrap();
        let recovered = legacy.request().unwrap();
        assert_eq!(recovered["replay_only"], true);
        assert!(recovered.get("expected_release").is_none());
        request["expected_release"] = json!(RELEASE);
        assert!(serde_json::from_value::<RunnerReserve>(request.clone())
            .unwrap()
            .request()
            .is_err());
        request["expected_sif_sha256"] = json!("f".repeat(64));
        let parsed: RunnerReserve = serde_json::from_value(request.clone()).unwrap();
        assert!(
            parsed.request().is_err(),
            "pinned new reservations must meet the resource floor"
        );
        request["num_cpus"] = json!(9);
        request["memory_gb"] = json!(24);
        assert!(serde_json::from_value::<RunnerReserve>(request.clone())
            .unwrap()
            .request()
            .is_err());
        request["num_cpus"] = json!(10);
        request["memory_gb"] = json!(23);
        assert!(serde_json::from_value::<RunnerReserve>(request.clone())
            .unwrap()
            .request()
            .is_err());
        request["num_cpus"] = json!(10);
        request["memory_gb"] = json!(24);
        let parsed: RunnerReserve = serde_json::from_value(request.clone()).unwrap();
        assert_eq!(parsed.request().unwrap(), request);
        request["expected_sif_sha256"] = json!("invalid");
        assert!(serde_json::from_value::<RunnerReserve>(request.clone())
            .unwrap()
            .request()
            .is_err());
        request["sif_path"] = json!("untrusted");
        assert!(serde_json::from_value::<RunnerReserve>(request).is_err());
    }
}
