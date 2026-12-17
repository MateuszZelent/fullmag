//! Public local bridge. Only the coordinator controls individual executions.
//! Deserialize replies into projections to keep node paths, bearer credentials
//! and future private fields out of browser responses.
use super::super::{no_store, queue::Partition, session_handle, MicroLabSessions};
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
    project_id: i64,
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
    project_id: i64,
    partition: Partition,
    can_reserve: bool,
    existing_runner_id: Option<String>,
    reasons: Vec<String>,
    lanes: Vec<String>,
}

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct RunnerReserve {
    #[schema(value_type = String, format = "uuid")]
    request_id: Uuid,
    project_id: i64,
    partition: Partition,
    name: String,
    num_cpus: u32,
    memory_gb: u32,
    time_limit: String,
    idle_seconds: u32,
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
    project_id: i64,
    partition: Partition,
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
    params(("x-fullmag-microlab-session" = String, Header), ("project_id" = i64, Query), ("partition" = Partition, Query)),
    responses((status=200, description="Availability and qualified solver lanes", body=RunnerReadiness)))]
async fn readiness(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
    Query(scope): Query<Scope>,
) -> Result<Json<RunnerReadiness>, ApiError> {
    let partition = json!(scope.partition);
    let path = format!(
        "/readiness?project_id={}&partition={}",
        scope.project_id,
        partition.as_str().ok_or_else(invalid_reply)?
    );
    let data: RunnerReadiness = send(&sessions, &headers, &path, None).await?;
    if data.protocol != 2
        || data.project_id != scope.project_id
        || data.partition != scope.partition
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
    let data: RunnerReceipt = send(&sessions, &headers, "", Some(json!(body))).await?;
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
