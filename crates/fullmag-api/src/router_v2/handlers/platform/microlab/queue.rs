//! Bridge for trusted MicroLab queue commands. No caller-supplied upstream URLs.
use super::*;
use axum::response::IntoResponse;
use std::sync::OnceLock;

const QUEUE_URL: &str = "https://amucontainers.orion.zfns.eu.org/api/v1/tasks/fullmag";
const CHUNK_URL: &str = "https://amucontainers.orion.zfns.eu.org/api/v1/tasks/fullmag/chunk";
const WORKLOAD: &str = "https://workloads.amucontainers.orion.zfns.eu.org";
const MAX_CHUNK: usize = 4 * 1024 * 1024;
static CLIENT: OnceLock<ReqwestMicroLabAuthenticator> = OnceLock::new();

pub(super) fn routes<S: Clone + Send + Sync + 'static>(
    sessions: Arc<MicroLabSessions>,
    binary: bool,
) -> axum::routing::MethodRouter<S> {
    let route = if binary {
        axum::routing::post(chunk)
    } else {
        axum::routing::post(queue)
    };
    route
        .route_layer(axum::extract::DefaultBodyLimit::max(64 * 1024))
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

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Partition {
    Proxima,
    ProximaCpu,
    Standard,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Catalog {},
    Enqueue {
        project_id: u64,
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
    project_id: u64,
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
    name: String,
    status: String,
    project_id: u64,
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
    Catalog {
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
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ChunkRequest {
    task_id: u64,
    path: String,
    version: String,
    offset: u64,
}

fn valid_grant(token: &str) -> bool {
    (32..=1024).contains(&token.len())
        && token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

fn compatible(command: &Command, reply: &Reply, username: &str) -> bool {
    match (command, reply) {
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
        (Command::Catalog {}, Reply::Catalog { .. })
        | (Command::Results { .. }, Reply::Results { .. })
        | (Command::Enqueue { .. }, Reply::Enqueue { .. }) => true,
        _ => false,
    }
}

async fn send(
    sessions: &MicroLabSessions,
    headers: &HeaderMap,
    url: &'static str,
    body: &impl Serialize,
    limit: usize,
) -> Result<(Vec<u8>, String), ApiError> {
    if !matches!(
        crate::server_mode::ServerDeploymentMode::from_env(),
        Ok(crate::server_mode::ServerDeploymentMode::Local)
    ) {
        return Err(failure(StatusCode::FORBIDDEN));
    }
    let handle = session_handle(headers)?;
    let (session, user) = sessions.revalidate_session(&handle).await?;
    let unavailable = || failure(StatusCode::BAD_GATEWAY);
    let mut response = CLIENT
        .get_or_init(ReqwestMicroLabAuthenticator::new)
        .client()
        .map_err(|_| unavailable())?
        .post(url)
        .bearer_auth(&session.access_token)
        .timeout(Duration::from_secs(60))
        .json(body)
        .send()
        .await
        .map_err(|_| unavailable())?;
    if response.status() != StatusCode::OK {
        let status = response.status();
        return Err(failure(if status.is_client_error() {
            status
        } else {
            StatusCode::BAD_GATEWAY
        }));
    }
    let mut bytes = Vec::new();
    while let Some(data) = response.chunk().await.map_err(|_| unavailable())? {
        if bytes.len().saturating_add(data.len()) > limit {
            return Err(unavailable());
        }
        bytes.extend_from_slice(&data);
    }
    if url == CHUNK_URL {
        use sha2::{Digest, Sha256};
        let digest = format!("{:x}", Sha256::digest(&bytes));
        if response
            .headers()
            .get("x-content-sha256")
            .and_then(|v| v.to_str().ok())
            != Some(digest.as_str())
        {
            return Err(unavailable());
        }
    }
    let mut registry = sessions
        .registry
        .lock()
        .map_err(|_| registry_unavailable())?;
    assert_session_current(&mut registry, &handle, &session)?;
    Ok((bytes, user.username))
}

async fn queue(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
    Json(command): Json<Command>,
) -> Result<Json<Reply>, ApiError> {
    let (data, username) = send(&sessions, &headers, QUEUE_URL, &command, 2 * 1024 * 1024).await?;
    let reply: Reply =
        serde_json::from_slice(&data).map_err(|_| failure(StatusCode::BAD_GATEWAY))?;
    if !compatible(&command, &reply, &username) {
        return Err(failure(StatusCode::BAD_GATEWAY));
    }
    Ok(Json(reply))
}

async fn chunk(
    Extension(sessions): Extension<Arc<MicroLabSessions>>,
    headers: HeaderMap,
    Json(request): Json<ChunkRequest>,
) -> Result<Response, ApiError> {
    let (bytes, _) = send(&sessions, &headers, CHUNK_URL, &request, MAX_CHUNK).await?;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
