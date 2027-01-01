//! Bridge for trusted MicroLab queue commands. No caller-supplied upstream URLs.
use super::*;
use axum::response::IntoResponse;
use std::sync::OnceLock;

mod cpu_mpi;
pub(super) mod client_context;

const QUEUE_URL: &str = "https://amucontainers.orion.zfns.eu.org/api/v1/tasks/fullmag";
const CHUNK_URL: &str = "https://amucontainers.orion.zfns.eu.org/api/v1/tasks/fullmag/chunk";
const TASKS_API_PREFIX: &str = "https://amucontainers.orion.zfns.eu.org/api/v1/tasks";
const JOBS_API_PREFIX: &str = "https://amucontainers.orion.zfns.eu.org/api/v1/jobs";
const WORKLOAD: &str = "https://workloads.amucontainers.orion.zfns.eu.org";
const FULLMAG_TEMPLATE: &str = "fullmag.template";
const MAX_CHUNK: usize = 4 * 1024 * 1024;
const MAX_MPI_ERROR_BYTES: usize = 4096;
const MAX_DETAIL_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_REASON_CHARS: usize = 256;
const MAX_SUMMARY_CHARS: usize = 512;
const MAX_TAIL_CHARS: usize = 8192;
static CLIENT: OnceLock<ReqwestMicroLabAuthenticator> = OnceLock::new();

struct UpstreamHttpReply {
    status: StatusCode,
    bytes: Vec<u8>,
    sha256_header: Option<String>,
}

trait QueueTransport: Send + Sync {
    fn request<'a>(
        &'a self,
        method: reqwest::Method,
        url: String,
        access_token: &'a str,
        json_body: Option<serde_json::Value>,
        limit: usize,
    ) -> BoxFuture<'a, Result<UpstreamHttpReply, StatusCode>>;
}

fn is_cpu_mpi_status_request(url: &str, body: Option<&serde_json::Value>) -> bool {
    url == QUEUE_URL
        && body
            .and_then(|value| value.get("operation"))
            .and_then(serde_json::Value::as_str)
            == Some("status_cpu_mpi")
}

struct ReqwestQueueTransport;

impl QueueTransport for ReqwestQueueTransport {
    fn request<'a>(
        &'a self,
        method: reqwest::Method,
        url: String,
        access_token: &'a str,
        json_body: Option<serde_json::Value>,
        limit: usize,
    ) -> BoxFuture<'a, Result<UpstreamHttpReply, StatusCode>> {
        Box::pin(async move {
            let client = CLIENT
                .get_or_init(ReqwestMicroLabAuthenticator::new)
                .client()
                .map_err(|_| StatusCode::BAD_GATEWAY)?;
            let inspect_mpi_error = is_cpu_mpi_status_request(&url, json_body.as_ref());
            let mut builder = client
                .request(method, url)
                .bearer_auth(access_token)
                .header(header::ACCEPT, "application/json")
                .timeout(Duration::from_secs(60));
            if let Some(body) = json_body {
                builder = builder.json(&body);
            }
            let mut response = builder.send().await.map_err(|_| StatusCode::BAD_GATEWAY)?;
            let status = response.status();
            let sha256_header = response
                .headers()
                .get("x-content-sha256")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let mut bytes = Vec::new();
            if status.is_success() {
                while let Some(data) = response
                    .chunk()
                    .await
                    .map_err(|_| StatusCode::BAD_GATEWAY)?
                {
                    if bytes.len().saturating_add(data.len()) > limit {
                        return Err(StatusCode::BAD_GATEWAY);
                    }
                    bytes.extend_from_slice(&data);
                }
            } else if status == StatusCode::NOT_FOUND && inspect_mpi_error {
                // An unreadable or oversized error remains a generic 404.
                loop {
                    match response.chunk().await {
                        Ok(Some(data))
                            if bytes.len().saturating_add(data.len()) <= MAX_MPI_ERROR_BYTES =>
                        {
                            bytes.extend_from_slice(&data);
                        }
                        Ok(None) => break,
                        _ => {
                            bytes.clear();
                            break;
                        }
                    }
                }
            }
            Ok(UpstreamHttpReply {
                status,
                bytes,
                sha256_header,
            })
        })
    }
}

pub(super) fn routes<S: Clone + Send + Sync + 'static>(
    sessions: Arc<MicroLabSessions>,
    binary: bool,
) -> axum::routing::MethodRouter<S> {
    routes_with_transport(sessions, Arc::new(ReqwestQueueTransport), binary)
}

fn routes_with_transport<S: Clone + Send + Sync + 'static>(
    sessions: Arc<MicroLabSessions>,
    transport: Arc<dyn QueueTransport>,
    binary: bool,
) -> axum::routing::MethodRouter<S> {
    let route = if binary {
        axum::routing::post(chunk)
    } else {
        axum::routing::post(queue)
    };
    route
        .route_layer(axum::extract::DefaultBodyLimit::max(64 * 1024))
        .route_layer(Extension(transport))
        .route_layer(Extension(sessions))
        .route_layer(axum::middleware::from_fn(no_store))
}

fn failure(status: StatusCode) -> ApiError {
    let message = match status {
        StatusCode::CONFLICT => {
            "Check project scratch, the selected files or the current worker attempt."
        }
        StatusCode::FORBIDDEN => "MicroLab denied this operation for the current account.",
        StatusCode::NOT_FOUND => "The requested MicroLab resource is unavailable.",
        StatusCode::UNPROCESSABLE_ENTITY => "Check the queue request and resource limits.",
        _ => "MicroLab is unavailable. Check the queue before submitting again.",
    };
    ApiError::with_status_and_code(status, "microlab_queue_error", message)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, utoipa::ToSchema)]
#[schema(as = MicroLabRunnerPartition)]
#[serde(rename_all = "kebab-case")]
pub enum Partition {
    Proxima,
    ProximaCpu,
    Standard,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Catalog {},
    ClientContext { payload: serde_json::Value },
    PlanCpuMpi(cpu_mpi::Request),
    ReserveCpuMpi(cpu_mpi::reservations::Reserve),
    StatusCpuMpi {
        request_id: String,
    },
    ReleaseCpuMpi(cpu_mpi::reservations::Release),
    StageCpuMpiModel(cpu_mpi::solve::StageModel),
    SolveCpuMpi(cpu_mpi::solve::Solve),
    StatusCpuMpiSolve(cpu_mpi::solve::Identity),
    Enqueue {
        project_id: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace: Option<TemporaryWorkspace>,
        name: String,
        mode: String,
        scripts: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        partition: Option<Partition>,
        num_cpus: u32,
        memory_gb: u32,
        time_limit: String,
        request_id: String,
    },
    Connect {
        task_id: u64,
    },
    ConnectSession {
        job_id: u64,
        slurm_job_id: String,
    },
    Log {
        target: Target,
        id: u64,
        slurm_job_id: Option<String>,
    },
    Results {
        task_id: u64,
        cursor: u64,
    },
    Cancel {
        task_id: u64,
    },
    CancelJob {
        job_id: u64,
    },
    Details {
        task_id: u64,
    },
}

#[derive(Deserialize, Serialize)]
struct Project {
    id: u64,
    name: String,
}
#[derive(Deserialize, Serialize)]
struct Worker {
    id: u64,
    name: String,
    status: String,
    project_id: Option<u64>,
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum TemporaryWorkspace {
    Temporary,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Target {
    Session,
    Task,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    Remote,
    RemoteControlled,
    Headless,
}

#[derive(Deserialize, Serialize)]
struct Activity {
    id: u64,
    mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    temporary_engine: Option<bool>,
    name: String,
    status: String,
    project_id: Option<u64>,
    partition: String,
    slurm_job_id: Option<String>,
    created_at: Option<String>,
    submitted_at: Option<String>,
    started_at: Option<String>,
    finished_at: Option<String>,
    expires_at: Option<String>,
    time_limit: String,
    retry_count: u32,
    next_retry_at: Option<String>,
    error_code: Option<String>,
    exit_code: Option<i32>,
}

#[derive(Deserialize, Serialize)]
struct File {
    path: String,
    size: u64,
    version: String,
}
#[derive(Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum Reply {
    PlanCpuMpi(cpu_mpi::Response),
    ReserveCpuMpi(cpu_mpi::reservations::Receipt),
    StatusCpuMpi(cpu_mpi::reservations::Receipt),
    ReleaseCpuMpi(cpu_mpi::reservations::Receipt),
    StageCpuMpiModel(cpu_mpi::solve::StageReceipt),
    SolveCpuMpi(cpu_mpi::solve::Receipt),
    StatusCpuMpiSolve(cpu_mpi::solve::Receipt),
    ClientContext {},
    Catalog {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_context_protocol: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cpu_mpi_max_nodes: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cpu_mpi_box_solve_enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cpu_mpi_model_v2_enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cpu_mpi_study_enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cpu_mpi_open_requests: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        temporary_engine_protocol: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        temporary_engine_partitions: Option<Vec<Partition>>,
        projects: Vec<Project>,
        workers: Vec<Worker>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activity: Option<Vec<Activity>>,
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        partitions: Option<Vec<Partition>>,
    },
    Enqueue {
        ids: Vec<u64>,
    },
    Connect {
        ready: bool,
        base_url: String,
        token: String,
    },
    ConnectSession {
        slurm_job_id: String,
        base_url: String,
        token: String,
    },
    Log {
        target: Target,
        id: u64,
        slurm_job_id: Option<String>,
        diagnostic: String,
        stdout: String,
        stderr: String,
        truncated: bool,
    },
    Results {
        files: Vec<File>,
        next_cursor: Option<u64>,
    },
    Cancel {
        cancelled: bool,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    CancelJob {
        cancelled: bool,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    Details {
        task_id: u64,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state_reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_details: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stdout_tail: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stderr_tail: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        started_at_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ended_at_ms: Option<u64>,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ChunkRequest {
    task_id: u64,
    path: String,
    version: String,
    offset: u64,
}

#[derive(Default, Deserialize)]
struct UpstreamTaskDetail {
    #[serde(default)]
    id: Option<i64>,
    #[serde(default)]
    owner_id: Option<i64>,
    #[serde(default)]
    application: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    simulation_file: Option<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    state_reason: workspace::FlexibleText,
    #[serde(default)]
    slurm_state_reason: workspace::FlexibleText,
    #[serde(default)]
    reason: workspace::FlexibleText,
    #[serde(default)]
    exit_code: workspace::FlexibleI32,
    #[serde(default)]
    return_code: workspace::FlexibleI32,
    #[serde(default)]
    error_summary: workspace::FlexibleText,
    #[serde(default)]
    error_message: workspace::FlexibleText,
    #[serde(default)]
    error: workspace::FlexibleText,
    #[serde(default)]
    error_details: workspace::FlexibleText,
    #[serde(default)]
    traceback: workspace::FlexibleText,
    #[serde(default)]
    exception: workspace::FlexibleText,
    #[serde(default)]
    stack_trace: workspace::FlexibleText,
    #[serde(default)]
    stdout_tail: workspace::FlexibleText,
    #[serde(default)]
    stdout: workspace::FlexibleText,
    #[serde(default)]
    log_stdout: workspace::FlexibleText,
    #[serde(default)]
    stderr_tail: workspace::FlexibleText,
    #[serde(default)]
    stderr: workspace::FlexibleText,
    #[serde(default)]
    log_stderr: workspace::FlexibleText,
    #[serde(default)]
    started_at_ms: workspace::FlexibleTimestamp,
    #[serde(default)]
    started_at: workspace::FlexibleTimestamp,
    #[serde(default)]
    start_time: workspace::FlexibleTimestamp,
    #[serde(default)]
    ended_at_ms: workspace::FlexibleTimestamp,
    #[serde(default)]
    ended_at: workspace::FlexibleTimestamp,
    #[serde(default)]
    completed_at: workspace::FlexibleTimestamp,
    #[serde(default)]
    finished_at: workspace::FlexibleTimestamp,
    #[serde(default)]
    end_time: workspace::FlexibleTimestamp,
}

#[derive(Default, Deserialize)]
struct UpstreamJobDetail {
    #[serde(default)]
    id: Option<i64>,
    #[serde(default)]
    owner_id: Option<i64>,
    #[serde(default)]
    template_name: String,
    #[serde(default)]
    status: String,
}

#[derive(Default, Deserialize)]
struct UpstreamCancelPayload {
    #[serde(default)]
    cancelled: Option<bool>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    message: workspace::FlexibleText,
    #[serde(default)]
    detail: workspace::FlexibleText,
}

fn valid_grant(token: &str) -> bool {
    (32..=1024).contains(&token.len())
        && token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

fn compatible(command: &Command, reply: &Reply, username: &str) -> bool {
    match (command, reply) {
        (Command::StageCpuMpiModel(request), Reply::StageCpuMpiModel(reply)) => request.accepts(reply),
        (Command::SolveCpuMpi(request), Reply::SolveCpuMpi(reply)) => request.accepts(reply),
        (Command::StatusCpuMpiSolve(request), Reply::StatusCpuMpiSolve(reply)) => {
            request.accepts(reply)
        }
        (Command::PlanCpuMpi(request), Reply::PlanCpuMpi(plan)) => request.accepts(plan),
        (Command::ReserveCpuMpi(request), Reply::ReserveCpuMpi(reply)) => request.accepts(reply),
        (Command::ReleaseCpuMpi(request), Reply::ReleaseCpuMpi(reply)) => request.accepts(reply),
        (Command::StatusCpuMpi { request_id }, Reply::StatusCpuMpi(reply)) => {
            reply.matches(request_id)
        }
        (
            Command::Connect { task_id },
            Reply::Connect {
                ready,
                base_url,
                token,
            },
        ) => {
            base_url == &format!("{WORKLOAD}/@{username}/fullmag-worker-{task_id}")
                && if *ready {
                    valid_grant(token)
                } else {
                    token.is_empty()
                }
        }
        (
            Command::ConnectSession {
                job_id,
                slurm_job_id,
            },
            Reply::ConnectSession {
                slurm_job_id: allocation,
                base_url,
                token,
            },
        ) => {
            *job_id > 0
                && allocation == slurm_job_id
                && !allocation.is_empty()
                && allocation.bytes().all(|c| c.is_ascii_digit())
                && base_url == &format!("{WORKLOAD}/@{username}/fullmag-session-{job_id}")
                && valid_grant(token)
        }
        (
            Command::Log {
                target,
                id,
                slurm_job_id,
            },
            Reply::Log {
                target: kind,
                id: record,
                slurm_job_id: allocation,
                diagnostic,
                stdout,
                stderr,
                ..
            },
        ) => {
            target == kind
                && id == record
                && slurm_job_id == allocation
                && diagnostic.len() <= 4096
                && stdout.len() <= 65536
                && stderr.len() <= 65536
        }
        (
            Command::Catalog {},
            Reply::Catalog {
                cpu_mpi_open_requests,
                ..
            },
        ) => cpu_mpi_open_requests.as_ref().is_none_or(|ids| {
            ids.len() <= 100
                && ids.iter().all(|id| cpu_mpi::reservations::valid_id(id))
                && ids.iter().collect::<std::collections::BTreeSet<_>>().len() == ids.len()
        }),
        (Command::Results { .. }, Reply::Results { .. })
        | (Command::Enqueue { .. }, Reply::Enqueue { .. })
        | (Command::Cancel { .. }, Reply::Cancel { .. })
        | (Command::CancelJob { .. }, Reply::CancelJob { .. })
        | (Command::Details { .. }, Reply::Details { .. }) => true,
        _ => false,
    }
}

fn ensure_local_deployment(sessions: &MicroLabSessions) -> Result<(), ApiError> {
    if !sessions.vault.is_local_mode()
        || !matches!(
            crate::server_mode::ServerDeploymentMode::from_env(),
            Ok(crate::server_mode::ServerDeploymentMode::Local)
        )
    {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    Ok(())
}

fn map_non_ok_status(status: StatusCode) -> ApiError {
    failure(if status.is_client_error() {
        status
    } else {
        StatusCode::BAD_GATEWAY
    })
}

fn redact_and_tail(raw: Option<String>, max_chars: usize) -> Option<String> {
    let text = raw?;
    let trimmed = text.trim_end();
    if trimmed.trim().is_empty() {
        return None;
    }
    let redacted = workspace::redact_bearer_tokens(trimmed);
    let total_chars = redacted.chars().count();
    if total_chars <= max_chars {
        return Some(redacted);
    }
    let skip = total_chars - max_chars;
    let start_byte = redacted
        .char_indices()
        .nth(skip)
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    Some(format!("…{}", &redacted[start_byte..]))
}

fn is_mx3_simulation_file(path: Option<&str>) -> bool {
    path.is_some_and(|raw| {
        raw.rsplit(|c| c == '/' || c == '\\')
            .next()
            .and_then(|name| name.rsplit_once('.'))
            .is_some_and(|(_, ext)| ext.trim().eq_ignore_ascii_case("mx3"))
    })
}

fn verify_fullmag_task_ownership(
    detail: &UpstreamTaskDetail,
    expected_task_id: u64,
    user_id: i64,
) -> Result<(), ApiError> {
    if let Some(id) = detail.id {
        if id <= 0 || id as u64 != expected_task_id {
            return Err(failure(StatusCode::BAD_GATEWAY));
        }
    }
    if detail.owner_id != Some(user_id)
        || detail.application.as_deref() != Some("fullmag")
        || is_mx3_simulation_file(detail.simulation_file.as_deref())
        || detail
            .mode
            .as_deref()
            .is_some_and(|m| !workspace::is_supported_mode(m))
    {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    if detail.status.trim().is_empty() {
        return Err(failure(StatusCode::BAD_GATEWAY));
    }
    Ok(())
}

fn is_terminal_status(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_uppercase().as_str(),
        "COMPLETED"
            | "FAILED"
            | "CANCELLED"
            | "CANCELED"
            | "STOPPED"
            | "TIMEOUT"
            | "OUT_OF_MEMORY"
            | "NODE_FAIL"
            | "BOOT_FAIL"
            | "DEADLINE"
            | "PREEMPTED"
    )
}

// An older deployment may reject or ignore new queue fields. Verify support
// before allocating a worker, including requests from Python and saved policies.
pub(super) async fn require_temporary_engine(
    access_token: &str,
    partition: Partition,
) -> Result<(), String> {
    let reply = ReqwestQueueTransport
        .request(
            reqwest::Method::POST,
            QUEUE_URL.to_owned(),
            access_token,
            Some(serde_json::json!({"operation": "catalog"})),
            2 * 1024 * 1024,
        )
        .await
        .map_err(|_| "Could not check MicroLab Compute Engine support.".to_owned())?;
    if reply.status != StatusCode::OK {
        return Err(format!(
            "MicroLab project catalog returned HTTP {}.",
            reply.status
        ));
    }
    check_engine_catalog(&reply.bytes, partition)
}

fn check_engine_catalog(bytes: &[u8], partition: Partition) -> Result<(), String> {
    match serde_json::from_slice::<Reply>(bytes) {
        Ok(Reply::Catalog {
            temporary_engine_protocol: Some(1),
            enabled: true,
            partitions: Some(partitions),
            temporary_engine_partitions: Some(verified),
            ..
        }) if partitions.contains(&partition) && verified.contains(&partition) => Ok(()),
        Ok(Reply::Catalog { temporary_engine_protocol: Some(1), .. }) => {
            Err("No verified Compute Engine image is available on the selected PCSS partition. No job was queued.".into())
        }
        Ok(Reply::Catalog { .. }) => Err(
            "MicroLab needs an update to support temporary Compute Engine jobs. No job was queued.".into(),
        ),
        _ => Err("Invalid MicroLab project catalog. No job was queued.".into()),
    }
}

async fn send(
    sessions: &MicroLabSessions,
    transport: &dyn QueueTransport,
    headers: &HeaderMap,
    url: &'static str,
    body: &impl Serialize,
    limit: usize,
) -> Result<(Vec<u8>, MicroLabUser), ApiError> {
    ensure_local_deployment(sessions)?;
    let handle = session_handle(headers)?;
    let (session, user) = sessions.revalidate_session(&handle).await?;
    let unavailable = || failure(StatusCode::BAD_GATEWAY);
    let json_body = serde_json::to_value(body).map_err(|_| unavailable())?;
    let inspect_mpi_error = is_cpu_mpi_status_request(url, Some(&json_body));
    let reply = transport
        .request(
            reqwest::Method::POST,
            url.to_owned(),
            &session.access_token,
            Some(json_body),
            limit,
        )
        .await
        .map_err(|_| unavailable())?;
    if reply.status != StatusCode::OK
        && !(url == client_context::URL && reply.status == StatusCode::NO_CONTENT)
    {
        if inspect_mpi_error
            && reply.status == StatusCode::NOT_FOUND
            && reply.bytes.len() <= MAX_MPI_ERROR_BYTES
            && serde_json::from_slice::<serde_json::Value>(&reply.bytes)
                .ok()
                .is_some_and(|value| value["detail"] == "MPI_RESERVATION_NOT_FOUND")
        {
            return Err(ApiError::with_status_and_code(
                StatusCode::NOT_FOUND,
                "microlab_mpi_reservation_not_found",
                "The requested MicroLab MPI reservation was not found.",
            ));
        }
        return Err(map_non_ok_status(reply.status));
    }
    if url == CHUNK_URL {
        use sha2::{Digest, Sha256};
        let digest = format!("{:x}", Sha256::digest(&reply.bytes));
        if reply.sha256_header.as_deref() != Some(digest.as_str()) {
            return Err(unavailable());
        }
    }
    let mut registry = sessions
        .registry
        .lock()
        .map_err(|_| registry_unavailable())?;
    assert_session_current(&mut registry, &handle, &session)?;
    Ok((reply.bytes, user))
}

async fn execute_cancel_task(
    sessions: &MicroLabSessions,
    transport: &dyn QueueTransport,
    headers: &HeaderMap,
    task_id: u64,
) -> Result<Reply, ApiError> {
    ensure_local_deployment(sessions)?;
    if task_id == 0 {
        return Err(failure(StatusCode::NOT_FOUND));
    }
    let handle = session_handle(headers)?;
    let (session, user) = sessions.revalidate_session(&handle).await?;
    let unavailable = || failure(StatusCode::BAD_GATEWAY);

    // 1. Try Fullmag queue bridge cancel first.
    let bridge_resp = transport
        .request(
            reqwest::Method::POST,
            QUEUE_URL.to_owned(),
            &session.access_token,
            Some(serde_json::json!({
                "operation": "cancel",
                "task_id": task_id
            })),
            64 * 1024,
        )
        .await
        .map_err(|_| unavailable())?;

    if bridge_resp.status == StatusCode::OK {
        let parsed: UpstreamCancelPayload =
            serde_json::from_slice(&bridge_resp.bytes).map_err(|_| unavailable())?;
        {
            let mut registry = sessions
                .registry
                .lock()
                .map_err(|_| registry_unavailable())?;
            assert_session_current(&mut registry, &handle, &session)?;
        }
        sessions.invalidate_history_cache(user.id);
        let status = parsed
            .status
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "CANCELLED".to_string());
        let cancelled = parsed.cancelled.unwrap_or(true);
        let message =
            workspace::redact_and_truncate(parsed.message.0.or(parsed.detail.0), MAX_SUMMARY_CHARS);
        return Ok(Reply::Cancel {
            cancelled,
            status,
            message,
        });
    }

    if !matches!(
        bridge_resp.status,
        StatusCode::BAD_REQUEST
            | StatusCode::NOT_FOUND
            | StatusCode::METHOD_NOT_ALLOWED
            | StatusCode::UNPROCESSABLE_ENTITY
    ) {
        return Err(map_non_ok_status(bridge_resp.status));
    }

    // 2. Fallback: verify task ownership & Fullmag attribution via GET /api/v1/tasks/{task_id},
    //    then call POST /api/v1/tasks/{task_id}/cancel (or DELETE /api/v1/tasks/{task_id}).
    let detail_resp = transport
        .request(
            reqwest::Method::GET,
            format!("{TASKS_API_PREFIX}/{task_id}"),
            &session.access_token,
            None,
            MAX_DETAIL_RESPONSE_BYTES,
        )
        .await
        .map_err(|_| unavailable())?;
    if !detail_resp.status.is_success() {
        return Err(map_non_ok_status(detail_resp.status));
    }
    let detail: UpstreamTaskDetail =
        serde_json::from_slice(&detail_resp.bytes).map_err(|_| unavailable())?;
    verify_fullmag_task_ownership(&detail, task_id, user.id)?;

    if is_terminal_status(&detail.status) {
        let mut registry = sessions
            .registry
            .lock()
            .map_err(|_| registry_unavailable())?;
        assert_session_current(&mut registry, &handle, &session)?;
        return Ok(Reply::Cancel {
            cancelled: false,
            status: detail.status,
            message: Some("Task has already finished.".to_string()),
        });
    }

    let mut cancel_resp = transport
        .request(
            reqwest::Method::POST,
            format!("{TASKS_API_PREFIX}/{task_id}/cancel"),
            &session.access_token,
            Some(serde_json::json!({})),
            64 * 1024,
        )
        .await
        .map_err(|_| unavailable())?;

    if matches!(
        cancel_resp.status,
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
    ) {
        cancel_resp = transport
            .request(
                reqwest::Method::DELETE,
                format!("{TASKS_API_PREFIX}/{task_id}"),
                &session.access_token,
                None,
                64 * 1024,
            )
            .await
            .map_err(|_| unavailable())?;
    }

    {
        let mut registry = sessions
            .registry
            .lock()
            .map_err(|_| registry_unavailable())?;
        assert_session_current(&mut registry, &handle, &session)?;
    }

    if cancel_resp.status.is_success() {
        sessions.invalidate_history_cache(user.id);
        let parsed: UpstreamCancelPayload =
            serde_json::from_slice(&cancel_resp.bytes).unwrap_or_default();
        let status = parsed
            .status
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "CANCELLED".to_string());
        let message =
            workspace::redact_and_truncate(parsed.message.0.or(parsed.detail.0), MAX_SUMMARY_CHARS);
        return Ok(Reply::Cancel {
            cancelled: parsed.cancelled.unwrap_or(true),
            status,
            message,
        });
    }

    if cancel_resp.status == StatusCode::CONFLICT {
        return Ok(Reply::Cancel {
            cancelled: false,
            status: detail.status,
            message: Some("Task could not be cancelled in its current state.".to_string()),
        });
    }

    Err(map_non_ok_status(cancel_resp.status))
}

async fn execute_cancel_job(
    sessions: &MicroLabSessions,
    transport: &dyn QueueTransport,
    headers: &HeaderMap,
    job_id: u64,
) -> Result<Reply, ApiError> {
    ensure_local_deployment(sessions)?;
    if job_id == 0 {
        return Err(failure(StatusCode::NOT_FOUND));
    }
    let handle = session_handle(headers)?;
    let (session, user) = sessions.revalidate_session(&handle).await?;
    let unavailable = || failure(StatusCode::BAD_GATEWAY);

    let detail_resp = transport
        .request(
            reqwest::Method::GET,
            format!("{JOBS_API_PREFIX}/{job_id}"),
            &session.access_token,
            None,
            256 * 1024,
        )
        .await
        .map_err(|_| unavailable())?;
    if !detail_resp.status.is_success() {
        return Err(map_non_ok_status(detail_resp.status));
    }
    let detail: UpstreamJobDetail =
        serde_json::from_slice(&detail_resp.bytes).map_err(|_| unavailable())?;
    if let Some(id) = detail.id {
        if id <= 0 || id as u64 != job_id {
            return Err(unavailable());
        }
    }
    if detail.owner_id != Some(user.id) || detail.template_name != FULLMAG_TEMPLATE {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    if detail.status.trim().is_empty() {
        return Err(unavailable());
    }
    if is_terminal_status(&detail.status) {
        let mut registry = sessions
            .registry
            .lock()
            .map_err(|_| registry_unavailable())?;
        assert_session_current(&mut registry, &handle, &session)?;
        return Ok(Reply::CancelJob {
            cancelled: false,
            status: detail.status,
            message: Some("Session has already ended.".to_string()),
        });
    }

    let mut stop_resp = transport
        .request(
            reqwest::Method::POST,
            format!("{JOBS_API_PREFIX}/{job_id}/stop"),
            &session.access_token,
            Some(serde_json::json!({})),
            64 * 1024,
        )
        .await
        .map_err(|_| unavailable())?;

    if matches!(
        stop_resp.status,
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
    ) {
        stop_resp = transport
            .request(
                reqwest::Method::POST,
                format!("{JOBS_API_PREFIX}/{job_id}/cancel"),
                &session.access_token,
                Some(serde_json::json!({})),
                64 * 1024,
            )
            .await
            .map_err(|_| unavailable())?;
    }
    if matches!(
        stop_resp.status,
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
    ) {
        stop_resp = transport
            .request(
                reqwest::Method::DELETE,
                format!("{JOBS_API_PREFIX}/{job_id}"),
                &session.access_token,
                None,
                64 * 1024,
            )
            .await
            .map_err(|_| unavailable())?;
    }

    {
        let mut registry = sessions
            .registry
            .lock()
            .map_err(|_| registry_unavailable())?;
        assert_session_current(&mut registry, &handle, &session)?;
    }

    if stop_resp.status.is_success() {
        sessions.invalidate_history_cache(user.id);
        let parsed: UpstreamCancelPayload =
            serde_json::from_slice(&stop_resp.bytes).unwrap_or_default();
        let status = parsed
            .status
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "CANCELLED".to_string());
        let message =
            workspace::redact_and_truncate(parsed.message.0.or(parsed.detail.0), MAX_SUMMARY_CHARS);
        return Ok(Reply::CancelJob {
            cancelled: parsed.cancelled.unwrap_or(true),
            status,
            message,
        });
    }

    if stop_resp.status == StatusCode::CONFLICT {
        return Ok(Reply::CancelJob {
            cancelled: false,
            status: detail.status,
            message: Some("Session could not be stopped in its current state.".to_string()),
        });
    }

    Err(map_non_ok_status(stop_resp.status))
}

async fn execute_task_details(
    sessions: &MicroLabSessions,
    transport: &dyn QueueTransport,
    headers: &HeaderMap,
    task_id: u64,
) -> Result<Reply, ApiError> {
    ensure_local_deployment(sessions)?;
    if task_id == 0 {
        return Err(failure(StatusCode::NOT_FOUND));
    }
    let handle = session_handle(headers)?;
    let (session, user) = sessions.revalidate_session(&handle).await?;
    let unavailable = || failure(StatusCode::BAD_GATEWAY);

    let detail_resp = transport
        .request(
            reqwest::Method::GET,
            format!("{TASKS_API_PREFIX}/{task_id}"),
            &session.access_token,
            None,
            MAX_DETAIL_RESPONSE_BYTES,
        )
        .await
        .map_err(|_| unavailable())?;
    if !detail_resp.status.is_success() {
        return Err(map_non_ok_status(detail_resp.status));
    }
    let detail: UpstreamTaskDetail =
        serde_json::from_slice(&detail_resp.bytes).map_err(|_| unavailable())?;
    verify_fullmag_task_ownership(&detail, task_id, user.id)?;

    {
        let mut registry = sessions
            .registry
            .lock()
            .map_err(|_| registry_unavailable())?;
        assert_session_current(&mut registry, &handle, &session)?;
    }

    let state_reason = workspace::redact_and_truncate(
        detail
            .state_reason
            .0
            .or(detail.slurm_state_reason.0)
            .or(detail.reason.0),
        MAX_REASON_CHARS,
    );
    let exit_code = detail.exit_code.0.or(detail.return_code.0);
    let error_summary = workspace::redact_and_truncate(
        detail
            .error_summary
            .0
            .or(detail.error_message.0)
            .or(detail.error.0),
        MAX_SUMMARY_CHARS,
    );
    let error_details = redact_and_tail(
        detail
            .error_details
            .0
            .or(detail.traceback.0)
            .or(detail.exception.0)
            .or(detail.stack_trace.0),
        MAX_TAIL_CHARS,
    );
    let stdout_tail = redact_and_tail(
        detail
            .stdout_tail
            .0
            .or(detail.stdout.0)
            .or(detail.log_stdout.0),
        MAX_TAIL_CHARS,
    );
    let stderr_tail = redact_and_tail(
        detail
            .stderr_tail
            .0
            .or(detail.stderr.0)
            .or(detail.log_stderr.0),
        MAX_TAIL_CHARS,
    );
    let started_at_ms = detail
        .started_at_ms
        .0
        .or(detail.started_at.0)
        .or(detail.start_time.0);
    let ended_at_ms = detail
        .ended_at_ms
        .0
        .or(detail.ended_at.0)
        .or(detail.completed_at.0)
        .or(detail.finished_at.0)
        .or(detail.end_time.0);

    Ok(Reply::Details {
        task_id,
        status: detail.status,
        state_reason,
        exit_code,
        error_summary,
        error_details,
        stdout_tail,
        stderr_tail,
        started_at_ms,
        ended_at_ms,
    })
}

fn valid_enqueue_scope(project: Option<u64>, workspace: Option<&TemporaryWorkspace>, mode: &str, scripts: &[String]) -> bool {
    project != Some(0)
        && (project.is_some() || (workspace.is_some() && mode == "remote-controlled"))
        && (workspace.is_none() || (mode == "remote-controlled" && scripts.is_empty()))
}

async fn queue(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    Extension(transport): Extension<Arc<dyn QueueTransport>>,
    headers: HeaderMap,
    Json(command): Json<Command>,
) -> Result<Json<Reply>, ApiError> {
    match &command {
        Command::ClientContext { payload } => {
            let _ = tokio::time::timeout(Duration::from_secs(3),
                client_context::forward(&sessions, transport.as_ref(), &headers, payload)).await;
            return Ok(Json(Reply::ClientContext {}));
        }
        Command::Cancel { task_id } => {
            let reply =
                execute_cancel_task(&sessions, transport.as_ref(), &headers, *task_id).await?;
            return Ok(Json(reply));
        }
        Command::CancelJob { job_id } => {
            let reply =
                execute_cancel_job(&sessions, transport.as_ref(), &headers, *job_id).await?;
            return Ok(Json(reply));
        }
        Command::Details { task_id } => {
            let reply =
                execute_task_details(&sessions, transport.as_ref(), &headers, *task_id).await?;
            return Ok(Json(reply));
        }
        Command::StageCpuMpiModel(request) => {
            if !request.valid() {
                return Err(failure(StatusCode::UNPROCESSABLE_ENTITY));
            }
        }
        Command::Enqueue { project_id, workspace, mode, scripts, .. } => {
            // Personal allocations are restricted to the temporary Compute Engine.
            // Every project-backed queue operation retains its explicit project.
            if !valid_enqueue_scope(*project_id, workspace.as_ref(), mode, scripts) {
                return Err(failure(StatusCode::UNPROCESSABLE_ENTITY));
            }
        }
        Command::SolveCpuMpi(request) => {
            if !request.valid() {
                return Err(failure(StatusCode::UNPROCESSABLE_ENTITY));
            }
        }
        Command::StatusCpuMpiSolve(request) => {
            if !request.valid_status() {
                return Err(failure(StatusCode::UNPROCESSABLE_ENTITY));
            }
        }
        Command::ReserveCpuMpi(request) => {
            if !request.valid() {
                return Err(failure(StatusCode::UNPROCESSABLE_ENTITY));
            }
        }
        Command::StatusCpuMpi { request_id } => {
            if !cpu_mpi::reservations::valid_id(request_id) {
                return Err(failure(StatusCode::UNPROCESSABLE_ENTITY));
            }
        }
        Command::ReleaseCpuMpi(request) => {
            if !request.valid() {
                return Err(failure(StatusCode::UNPROCESSABLE_ENTITY));
            }
        }
        Command::PlanCpuMpi(request) => {
            if !request.valid() {
                return Err(failure(StatusCode::UNPROCESSABLE_ENTITY));
            }
        }
        Command::ClientContext { .. } => unreachable!(),
        Command::Catalog {}
        | Command::Connect { .. }
        | Command::ConnectSession { .. }
        | Command::Log { .. }
        | Command::Results { .. } => {}
    }

    let (data, user) = send(
        &sessions,
        transport.as_ref(),
        &headers,
        QUEUE_URL,
        &command,
        2 * 1024 * 1024,
    )
    .await?;
    let mut reply: Reply =
        serde_json::from_slice(&data).map_err(|_| failure(StatusCode::BAD_GATEWAY))?;
    if let Reply::Catalog { cpu_mpi_model_v2_enabled, cpu_mpi_study_enabled, .. } = &mut reply {
        // This is a Fullmag capability, derived locally after the upstream catalog
        // has been parsed. Never trust an upstream assertion of Study support.
        *cpu_mpi_study_enabled = Some(*cpu_mpi_model_v2_enabled == Some(true)
            && super::remote_engine::study_enabled());
    }
    if !compatible(&command, &reply, &user.username) {
        return Err(failure(StatusCode::BAD_GATEWAY));
    }
    if matches!(command, Command::Enqueue { .. }) {
        sessions.invalidate_history_cache(user.id);
    }
    Ok(Json(reply))
}

async fn chunk(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    Extension(transport): Extension<Arc<dyn QueueTransport>>,
    headers: HeaderMap,
    Json(request): Json<ChunkRequest>,
) -> Result<Response, ApiError> {
    let (bytes, _) = send(
        &sessions,
        transport.as_ref(),
        &headers,
        CHUNK_URL,
        &request,
        MAX_CHUNK,
    )
    .await?;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use std::collections::VecDeque;

    const TEST_CLI_TOKEN: &str = "A_valid_cli_token-123";
    const TEST_USER_ID: i64 = 17;

    struct MockAuth;

    impl MicroLabAuthenticator for MockAuth {
        fn cli_login<'a>(
            &'a self,
            _cli_token: &'a str,
        ) -> BoxFuture<'a, Result<UpstreamToken, UpstreamError>> {
            Box::pin(async {
                Ok(UpstreamToken {
                    access_token: "mock-queue-token".to_string(),
                    expires_at_ms: unix_time_ms() + 60_000,
                })
            })
        }

        fn current_user<'a>(
            &'a self,
            _access_token: &'a str,
        ) -> BoxFuture<'a, Result<MicroLabUser, UpstreamError>> {
            Box::pin(async {
                Ok(MicroLabUser {
                    id: TEST_USER_ID,
                    username: "researcher".to_string(),
                    is_active: true,
                    requires_two_fa_setup: false,
                })
            })
        }

        fn active_jobs_page<'a>(
            &'a self,
            _access_token: &'a str,
            _skip: usize,
            _limit: usize,
        ) -> BoxFuture<'a, Result<workspace::ActiveJobsPage, UpstreamError>> {
            Box::pin(async { Err(UpstreamError::Unavailable) })
        }

        fn active_tasks_page<'a>(
            &'a self,
            _access_token: &'a str,
            _page: usize,
            _page_size: usize,
        ) -> BoxFuture<'a, Result<workspace::ActiveTasksPage, UpstreamError>> {
            Box::pin(async { Err(UpstreamError::Unavailable) })
        }
    }

    struct ExpectedCall {
        method: reqwest::Method,
        url: String,
        status: StatusCode,
        body: serde_json::Value,
    }

    struct MockQueueTransport {
        expectations: Mutex<VecDeque<ExpectedCall>>,
    }

    impl MockQueueTransport {
        fn new(calls: Vec<ExpectedCall>) -> Self {
            Self {
                expectations: Mutex::new(VecDeque::from(calls)),
            }
        }
    }

    impl QueueTransport for MockQueueTransport {
        fn request<'a>(
            &'a self,
            method: reqwest::Method,
            url: String,
            _access_token: &'a str,
            _json_body: Option<serde_json::Value>,
            _limit: usize,
        ) -> BoxFuture<'a, Result<UpstreamHttpReply, StatusCode>> {
            Box::pin(async move {
                let expected = self
                    .expectations
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("unexpected upstream queue transport call");
                assert_eq!(method, expected.method);
                assert_eq!(url, expected.url);
                Ok(UpstreamHttpReply {
                    status: expected.status,
                    bytes: serde_json::to_vec(&expected.body).unwrap(),
                    sha256_header: None,
                })
            })
        }
    }

    #[tokio::test]
    async fn only_explicit_cpu_mpi_status_not_found_gets_reservation_code() {
        use tower::ServiceExt;
        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(MockAuth)));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();
        let status_request = serde_json::json!({
            "operation": "status_cpu_mpi", "request_id": "9ed25cb0-eda3-45a1-88c9-eab60fa246b7"
        });
        let cases = [
            (
                status_request.clone(),
                StatusCode::NOT_FOUND,
                serde_json::json!({"detail": "MPI_RESERVATION_NOT_FOUND"}),
                "microlab_mpi_reservation_not_found",
            ),
            (
                status_request.clone(),
                StatusCode::NOT_FOUND,
                serde_json::json!({"detail": "another private error"}),
                "microlab_queue_error",
            ),
            (
                status_request.clone(),
                StatusCode::NOT_FOUND,
                serde_json::json!({"detail": {"code": "MPI_RESERVATION_NOT_FOUND"}}),
                "microlab_queue_error",
            ),
            (
                status_request,
                StatusCode::CONFLICT,
                serde_json::json!({"detail": "MPI_RESERVATION_NOT_FOUND"}),
                "microlab_queue_error",
            ),
            (
                serde_json::json!({"operation": "catalog"}),
                StatusCode::NOT_FOUND,
                serde_json::json!({"detail": "MPI_RESERVATION_NOT_FOUND"}),
                "microlab_queue_error",
            ),
        ];
        let transport = Arc::new(MockQueueTransport::new(
            cases
                .iter()
                .map(|(_, status, body, _)| ExpectedCall {
                    method: reqwest::Method::POST,
                    url: QUEUE_URL.to_owned(),
                    status: *status,
                    body: body.clone(),
                })
                .collect(),
        ));
        let app = axum::Router::new().route(
            "/queue",
            routes_with_transport(sessions, transport.clone(), false),
        );
        for (request, status, _, code) in cases {
            let response = app
                .clone()
                .oneshot(
                    Request::post("/queue")
                        .header(header::CONTENT_TYPE, "application/json")
                        .header(SESSION_HEADER, &login.session_handle)
                        .body(Body::from(serde_json::to_vec(&request).unwrap()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), status);
            let body: serde_json::Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap())
                    .unwrap();
            assert_eq!(body["code"], code);
            assert!(!body.to_string().contains("private error"));
            assert!(!body.to_string().contains("MPI_RESERVATION_NOT_FOUND"));
        }
        assert!(transport.expectations.lock().unwrap().is_empty());
    }

    #[test]
    fn catalog_only_returns_distinct_canonical_reservation_ids() {
        let id = "9ed25cb0-eda3-45a1-88c9-eab60fa246b7";
        for (requests, valid) in [
            (vec![id], true),
            (vec![id, id], false),
            (vec!["bad"], false),
            (vec!["00000000-0000-0000-0000-000000000000"], false),
        ] {
            let reply: Reply = serde_json::from_value(serde_json::json!({
                "operation": "catalog", "enabled": true, "workers": [], "projects": [],
                "cpu_mpi_max_nodes": 3, "cpu_mpi_open_requests": requests,
                "cpu_mpi_box_solve_enabled": true,
            }))
            .unwrap();
            assert_eq!(compatible(&Command::Catalog {}, &reply, "user"), valid);
            assert_eq!(
                serde_json::to_value(reply).unwrap()["cpu_mpi_box_solve_enabled"],
                true
            );
        }
    }

    #[test]
    fn temporary_engine_needs_protocol_and_partition_but_legacy_catalog_still_works() {
        let mut catalog = serde_json::json!({
            "operation": "catalog", "enabled": true, "workers": [], "projects": [],
            "partitions": ["standard"],
        });
        let previous = serde_json::to_vec(&catalog).unwrap();
        let reply: Reply = serde_json::from_slice(&previous).unwrap();
        assert_eq!(serde_json::to_value(reply).unwrap(), catalog);
        assert!(check_engine_catalog(&previous, Partition::Standard).is_err());
        catalog["temporary_engine_protocol"] = 1.into();
        let unverified = serde_json::to_vec(&catalog).unwrap();
        assert!(check_engine_catalog(&unverified, Partition::Standard).is_err());
        catalog["temporary_engine_partitions"] = serde_json::json!(["proxima"]);
        let disjoint = serde_json::to_vec(&catalog).unwrap();
        assert!(check_engine_catalog(&disjoint, Partition::Standard).is_err());
        assert!(check_engine_catalog(&disjoint, Partition::Proxima).is_err());
        catalog["partitions"] = serde_json::json!(["standard", "proxima"]);
        catalog["temporary_engine_partitions"] = serde_json::json!(["standard"]);
        for version in [2, 1] {
            catalog["temporary_engine_protocol"] = version.into();
            let bytes = serde_json::to_vec(&catalog).unwrap();
            assert_eq!(
                check_engine_catalog(&bytes, Partition::Standard).is_ok(),
                version == 1
            );
            assert!(check_engine_catalog(&bytes, Partition::Proxima).is_err());
        }
        catalog["enabled"] = false.into();
        let disabled = serde_json::to_vec(&catalog).unwrap();
        assert!(check_engine_catalog(&disabled, Partition::Standard).is_err());
    }

    #[test]
    fn selected_partition_survives_the_queue_bridge() {
        let request = serde_json::json!({"operation":"enqueue","name":"sim","mode":"headless",
            "scripts":["sim.py"],"project_id":1,"num_cpus":5,"memory_gb":24,
            "time_limit":"01:00:00","request_id":"r"});
        let mut settings = request.clone();
        let old: Command = serde_json::from_value(request.clone()).unwrap();
        assert_eq!(serde_json::to_value(old).unwrap(), request);
        for partition in ["proxima-cpu", "standard", "proxima"] {
            settings["partition"] = partition.into();
            let command: Command = serde_json::from_value(settings.clone()).unwrap();
            assert_eq!(serde_json::to_value(command).unwrap(), settings);
        }
        settings["partition"] = "elsewhere".into();
        assert!(serde_json::from_value::<Command>(settings).is_err());
    }

    #[test]
    fn webui_grant_pins_owner_container_and_allocation() {
        let cmd = Command::ConnectSession {
            job_id: 42,
            slurm_job_id: "117".into(),
        };
        let reply = |base_url: String, allocation: &str| Reply::ConnectSession {
            base_url,
            slurm_job_id: allocation.into(),
            token: "x".repeat(48),
        };
        let url = format!("{WORKLOAD}/@alice/fullmag-session-42");
        assert!(compatible(&cmd, &reply(url.clone(), "117"), "alice"));
        assert!(!compatible(&cmd, &reply(url.clone(), "117"), "bob"));
        assert!(!compatible(&cmd, &reply(url.clone(), "118"), "alice"));
        assert!(!compatible(
            &cmd,
            &reply(url.replace("session", "worker"), "117"),
            "alice"
        ));
        assert!(!compatible(
            &cmd,
            &reply(url.replace("42", "43"), "117"),
            "alice"
        ));
    }

    #[test]
    fn restricts_the_grant_to_its_host_owner_and_task() {
        let command = Command::Connect { task_id: 42 };
        let reply = |base_url: String| Reply::Connect {
            ready: true,
            base_url,
            token: "x".repeat(48),
        };
        let url = format!("{WORKLOAD}/@alice/fullmag-worker-42");
        assert!(compatible(&command, &reply(url.clone()), "alice"));
        assert!(!compatible(&command, &reply(url.clone()), "bob"));
        assert!(!compatible(
            &command,
            &reply(url.replace("42", "43")),
            "alice"
        ));
        assert!(!compatible(
            &command,
            &reply(url.replace("https:", "http:")),
            "alice"
        ));
        assert!(
            serde_json::from_str::<Command>(r#"{"operation":"catalog","url":"other"}"#).is_err()
        );
    }

    #[tokio::test]
    async fn anonymous_requests_never_reach_microlab() {
        use tower::ServiceExt;
        for (binary, body) in [
            (false, r#"{"operation":"catalog"}"#),
            (true, r#"{"task_id":1,"path":"a","version":"b","offset":0}"#),
        ] {
            let router =
                axum::Router::new().route("/", routes(Arc::new(MicroLabSessions::new()), binary));
            let response = router
                .oneshot(
                    Request::post("/")
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        }
    }

    #[tokio::test]
    async fn cancel_task_falls_back_to_verified_owner_task_endpoint_and_rejects_foreign_tasks() {
        use tower::ServiceExt;
        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(MockAuth)));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();

        let transport = Arc::new(MockQueueTransport::new(vec![
            // 1) Bridge returns 422 (cancel not supported on bridge) -> fallback to GET + POST /cancel
            ExpectedCall {
                method: reqwest::Method::POST,
                url: QUEUE_URL.to_string(),
                status: StatusCode::UNPROCESSABLE_ENTITY,
                body: serde_json::json!({"detail": "unsupported operation"}),
            },
            ExpectedCall {
                method: reqwest::Method::GET,
                url: format!("{TASKS_API_PREFIX}/77"),
                status: StatusCode::OK,
                body: serde_json::json!({
                    "id": 77,
                    "owner_id": TEST_USER_ID,
                    "application": "fullmag",
                    "mode": "headless",
                    "status": "RUNNING"
                }),
            },
            ExpectedCall {
                method: reqwest::Method::POST,
                url: format!("{TASKS_API_PREFIX}/77/cancel"),
                status: StatusCode::OK,
                body: serde_json::json!({
                    "status": "CANCELLED",
                    "message": "SLURM job scancelled"
                }),
            },
            // 2) Foreign task owner must be rejected with 403 before POST /cancel
            ExpectedCall {
                method: reqwest::Method::POST,
                url: QUEUE_URL.to_string(),
                status: StatusCode::NOT_FOUND,
                body: serde_json::json!({}),
            },
            ExpectedCall {
                method: reqwest::Method::GET,
                url: format!("{TASKS_API_PREFIX}/88"),
                status: StatusCode::OK,
                body: serde_json::json!({
                    "id": 88,
                    "owner_id": TEST_USER_ID + 99,
                    "application": "fullmag",
                    "mode": "headless",
                    "status": "RUNNING"
                }),
            },
        ]));

        let app = axum::Router::new().route(
            "/queue",
            routes_with_transport(sessions, transport.clone(), false),
        );

        let ok_resp = app
            .clone()
            .oneshot(
                Request::post("/queue")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &login.session_handle)
                    .body(Body::from(r#"{"operation":"cancel","task_id":77}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        let ok_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(ok_resp.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(
            ok_json,
            serde_json::json!({
                "operation": "cancel",
                "cancelled": true,
                "status": "CANCELLED",
                "message": "SLURM job scancelled"
            })
        );

        let forbidden_resp = app
            .oneshot(
                Request::post("/queue")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &login.session_handle)
                    .body(Body::from(r#"{"operation":"cancel","task_id":88}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(forbidden_resp.status(), StatusCode::FORBIDDEN);
        assert!(transport.expectations.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn cancel_job_verifies_fullmag_template_and_stops_session() {
        use tower::ServiceExt;
        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(MockAuth)));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();

        let transport = Arc::new(MockQueueTransport::new(vec![
            ExpectedCall {
                method: reqwest::Method::GET,
                url: format!("{JOBS_API_PREFIX}/501"),
                status: StatusCode::OK,
                body: serde_json::json!({
                    "id": 501,
                    "owner_id": TEST_USER_ID,
                    "template_name": FULLMAG_TEMPLATE,
                    "status": "RUNNING"
                }),
            },
            ExpectedCall {
                method: reqwest::Method::POST,
                url: format!("{JOBS_API_PREFIX}/501/stop"),
                status: StatusCode::OK,
                body: serde_json::json!({
                    "status": "CANCELLED",
                    "message": "Interactive session terminated"
                }),
            },
            // Non-fullmag template must be rejected with 403
            ExpectedCall {
                method: reqwest::Method::GET,
                url: format!("{JOBS_API_PREFIX}/502"),
                status: StatusCode::OK,
                body: serde_json::json!({
                    "id": 502,
                    "owner_id": TEST_USER_ID,
                    "template_name": "mumax.template",
                    "status": "RUNNING"
                }),
            },
        ]));

        let app = axum::Router::new().route(
            "/queue",
            routes_with_transport(sessions, transport.clone(), false),
        );

        let ok_resp = app
            .clone()
            .oneshot(
                Request::post("/queue")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &login.session_handle)
                    .body(Body::from(r#"{"operation":"cancel_job","job_id":501}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        let ok_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(ok_resp.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(
            ok_json,
            serde_json::json!({
                "operation": "cancel_job",
                "cancelled": true,
                "status": "CANCELLED",
                "message": "Interactive session terminated"
            })
        );

        let forbidden_resp = app
            .oneshot(
                Request::post("/queue")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &login.session_handle)
                    .body(Body::from(r#"{"operation":"cancel_job","job_id":502}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(forbidden_resp.status(), StatusCode::FORBIDDEN);
        assert!(transport.expectations.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn task_details_parses_exceptions_redacts_tokens_and_tails_logs() {
        use tower::ServiceExt;
        let sessions = Arc::new(MicroLabSessions::with_authenticator(Arc::new(MockAuth)));
        let login = sessions.create(TEST_CLI_TOKEN).await.unwrap();
        let long_stdout = format!("HEAD_DROP_{}_FINAL_LINE", "x".repeat(MAX_TAIL_CHARS + 64));

        let transport = Arc::new(MockQueueTransport::new(vec![ExpectedCall {
            method: reqwest::Method::GET,
            url: format!("{TASKS_API_PREFIX}/901"),
            status: StatusCode::OK,
            body: serde_json::json!({
                "id": 901,
                "owner_id": TEST_USER_ID,
                "application": "fullmag",
                "mode": "headless",
                "simulation_file": "sweep_01.py",
                "status": "FAILED",
                "slurm_state_reason": "NonZeroExitCode",
                "exit_code": "137",
                "error_message": "Solver killed (SIGKILL) using Bearer secret_jwt_value",
                "traceback": "Traceback (most recent call last):\nMemoryError: out of GPU memory",
                "stdout": long_stdout,
                "stderr": "CUDA error: out of memory",
                "started_at": "2026-12-15T12:00:00Z",
                "completed_at": "2026-12-15T12:05:30Z"
            }),
        }]));

        let app =
            axum::Router::new().route("/queue", routes_with_transport(sessions, transport, false));

        let resp = app
            .oneshot(
                Request::post("/queue")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(SESSION_HEADER, &login.session_handle)
                    .body(Body::from(r#"{"operation":"details","task_id":901}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let json: serde_json::Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 32 * 1024).await.unwrap()).unwrap();
        assert_eq!(json["operation"], "details");
        assert_eq!(json["task_id"], 901);
        assert_eq!(json["status"], "FAILED");
        assert_eq!(json["state_reason"], "NonZeroExitCode");
        assert_eq!(json["exit_code"], 137);
        assert!(json["error_summary"]
            .as_str()
            .unwrap()
            .contains("Bearer [REDACTED]"));
        assert!(!json["error_summary"]
            .as_str()
            .unwrap()
            .contains("secret_jwt_value"));
        assert!(json["error_details"]
            .as_str()
            .unwrap()
            .contains("MemoryError: out of GPU memory"));
        let stdout_tail = json["stdout_tail"].as_str().unwrap();
        assert!(stdout_tail.starts_with('…'));
        assert!(stdout_tail.ends_with("_FINAL_LINE"));
        assert!(!stdout_tail.contains("HEAD_DROP_"));
        assert_eq!(json["stderr_tail"], "CUDA error: out of memory");
        assert_eq!(json["started_at_ms"], 1_797_336_000_000_u64);
        assert_eq!(json["ended_at_ms"], 1_797_336_330_000_u64);
    }
}

#[cfg(test)]
mod personal_scope_tests {
    use super::*;

    #[test]
    fn personal_enqueue_requires_temporary_remote_controlled_scope() {
        let temporary = TemporaryWorkspace::Temporary;
        assert!(valid_enqueue_scope(None, Some(&temporary), "remote-controlled", &[]));
        assert!(valid_enqueue_scope(Some(42), None, "headless", &["model.py".into()]));
        assert!(!valid_enqueue_scope(None, None, "remote-controlled", &[]));
        assert!(!valid_enqueue_scope(None, Some(&temporary), "headless", &[]));
        assert!(!valid_enqueue_scope(Some(0), Some(&temporary), "remote-controlled", &[]));
        assert!(!valid_enqueue_scope(None, Some(&temporary), "remote-controlled", &["model.py".into()]));
    }
}
