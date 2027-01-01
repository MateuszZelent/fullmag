//! In-process worker transport for local study sweeps. No socket is opened.

use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock, Weak,
    },
};

use axum::{
    body::{to_bytes, Body},
    extract::{Path, Query, State},
    http::{HeaderValue, Request, Response, StatusCode},
    middleware,
    routing::{delete, get, post},
    Router,
};
use tower::ServiceExt;
use uuid::Uuid;

use super::pools::{
    PoolControlDriver, RequestedDevice, ShardExecError, SubmissionError, WorkerGrant,
};
use super::{queue::Partition, BoxFuture};
use crate::{
    error::ApiError,
    router_v2::{
        self, handlers,
        middleware::{auth, session_scope, session_target},
    },
    server_mode::ServerDeploymentMode,
    types::AppState,
};

const LOCAL_HOST: &str = "fullmag-local.invalid";

/// Bound local pool workers using the exact configuration of the live native
/// service. The ledger remains the authority for every individual admission.
pub(super) async fn runtime_capacity(
    store_root: Option<PathBuf>,
    device: RequestedDevice,
) -> (usize, String) {
    blocking_capacity(move || {
        let root = store_root?;
        let path = PathBuf::from(std::env::var_os("FULLMAG_RUNTIME_SERVICE_CONFIG")?);
        let config = fullmag_session::runtime_service::RuntimeServiceConfig::read(&path).ok()?;
        if config.store_root != root {
            return None;
        }
        let capacity = configured_capacity(&config, device);
        fullmag_runtime_control::runtime_service_client::probe_configured(&config, 2).ok()?;
        Some(capacity)
    })
    .await
}

async fn blocking_capacity<F>(check: F) -> (usize, String)
where
    F: FnOnce() -> Option<(usize, String)> + Send + 'static,
{
    let result = tokio::task::spawn_blocking(check).await;
    match result {
        Ok(Some(capacity)) => capacity,
        _ => (1, "local_runtime_parallelism_unverified".into()),
    }
}

fn configured_capacity(
    config: &fullmag_session::runtime_service::RuntimeServiceConfig,
    device: RequestedDevice,
) -> (usize, String) {
    use fullmag_session::FmsResourceKind;

    let Some(host) = config.host_execution.as_ref() else {
        return (1, "local_runtime_host_placement_missing".into());
    };
    let offers = config
        .compute_resources
        .iter()
        .filter(|offer| match device {
            RequestedDevice::Cpu => offer.kind == FmsResourceKind::Cpu,
            RequestedDevice::Gpu => offer.kind == FmsResourceKind::Gpu,
            RequestedDevice::Auto => {
                matches!(offer.kind, FmsResourceKind::Cpu | FmsResourceKind::Gpu)
            }
        })
        .collect::<Vec<_>>();
    let mut cpus = BTreeSet::new();
    let mut gpus = BTreeSet::new();
    let mut cpu_millis = 0u64;
    let mut memory = 0u64;
    let mut storage = 0u64;
    let mut reserve = |ids: &BTreeSet<u32>, budget: &fullmag_session::FmsResourceBudget| {
        if ids.is_empty() || ids.iter().any(|id| !cpus.insert(*id)) {
            return false;
        }
        let Some(next_cpu) = cpu_millis.checked_add(budget.cpu_millis) else {
            return false;
        };
        let Some(next_memory) = memory.checked_add(budget.memory_bytes) else {
            return false;
        };
        let Some(next_storage) = storage.checked_add(budget.storage_bytes) else {
            return false;
        };
        cpu_millis = next_cpu;
        memory = next_memory;
        storage = next_storage;
        cpu_millis <= host.policy.total_budget.cpu_millis
            && memory <= host.policy.total_budget.memory_bytes
            && storage <= host.policy.total_budget.storage_bytes
    };
    for offer in &offers {
        let Some(placement) = host.compute_placements.get(&offer.resource_id) else {
            return (1, "local_runtime_host_placement_missing".into());
        };
        if !reserve(&placement.cpu_ids, &offer.budget) {
            return (1, "local_runtime_shared_cpu_or_budget".into());
        }
        if offer.kind == FmsResourceKind::Gpu {
            let Some(uuid) = placement.gpu_uuid.as_ref() else {
                return (1, "local_runtime_gpu_placement_missing".into());
            };
            if !gpus.insert(uuid.clone()) {
                return (1, "local_runtime_shared_gpu".into());
            }
        }
    }
    // Preparation can run concurrently with solves, including unrelated work.
    // Count its configured offers when checking disjoint placement and budgets.
    for offer in &config.preparation_resources {
        let Some(ids) = host.preparation_cpu_ids.get(&offer.resource_id) else {
            return (1, "local_runtime_host_placement_missing".into());
        };
        if !reserve(ids, &offer.budget) {
            return (1, "local_runtime_shared_cpu_or_budget".into());
        }
    }
    let capacity = offers.len().min(host.compute_max_concurrency).max(1);
    (capacity, format!("local_runtime_offer_capacity:{capacity}"))
}

struct LocalService {
    router: Router,
    state: Arc<AppState>,
    token: String,
    sessions: Mutex<HashMap<String, u64>>,
}

fn services() -> &'static Mutex<HashMap<String, Weak<LocalService>>> {
    static SERVICES: OnceLock<Mutex<HashMap<String, Weak<LocalService>>>> = OnceLock::new();
    SERVICES.get_or_init(Mutex::default)
}

fn worker_router(state: Arc<AppState>) -> Router {
    // Keep the worker surface limited to session operations. Building the full
    // application router here would also instantiate another pool manager.
    let routes: Router<Arc<AppState>> = Router::new()
        .route("/v2/sessions", post(handlers::sessions::create))
        .route(
            "/v2/sessions/:session_id",
            delete(handlers::sessions::delete_session),
        )
        .route(
            "/v2/sessions/current/status",
            get(handlers::sessions::get_status),
        )
        .route(
            "/v2/sessions/current/files",
            get(handlers::sessions::files::list_session_files)
                .delete(handlers::sessions::files::delete_session_file),
        )
        .route(
            "/v2/sessions/current/files/upload",
            post(handlers::sessions::files::upload_session_files)
                .layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route(
            "/v2/sessions/current/files/download",
            get(handlers::sessions::files::download_session_file),
        )
        .route(
            "/v2/sessions/current/files/mkdir",
            post(handlers::sessions::files::mkdir_session_files),
        )
        .route(
            "/v2/sessions/current/model/script",
            get(handlers::model::get_authoring_script_source),
        )
        .route(
            "/v2/sessions/current/model/script/bind",
            post(handlers::model::bind_authoring_script),
        )
        .route(
            "/v2/sessions/current/model/script/apply",
            post(handlers::model::apply_authoring_script).layer(
                axum::extract::DefaultBodyLimit::max(
                    handlers::model::script_authoring::MAX_SCRIPT_REQUEST_BYTES,
                ),
            ),
        )
        .route(
            "/v2/sessions/current/simulation/commands",
            get(handlers::simulation::get_command_status)
                .post(handlers::simulation::submit_command),
        )
        .route(
            "/v2/sessions/current/simulation/commands/:command_id",
            get(handlers::simulation::get_command_detail),
        )
        .route(
            "/v2/sessions/current/simulation/commands/:command_id/certified-relax-handoff",
            get(handlers::sessions::fmr_study::export_relax_handoff),
        )
        .route(
            "/v2/sessions/current/simulation/commands/:command_id/certified-relax-reference",
            get(handlers::sessions::fmr_study::export_relax_reference),
        )
        .route(
            "/v2/sessions/current/simulation/certified-relax-handoffs/import",
            post(handlers::sessions::fmr_study::import_relax_handoff).layer(
                axum::extract::DefaultBodyLimit::max(
                    handlers::sessions::fmr_study::MAX_HANDOFF_REQUEST_BYTES,
                ),
            ),
        )
        .route(
            "/v2/sessions/current/simulation/commands/:command_id/fmr-band",
            get(handlers::sessions::fmr_study::export_fmr_band),
        )
        .layer(middleware::from_fn(session_scope::session_scope_middleware));
    session_target::wrap_with_uncached_session_target(routes, state)
}

pub(super) fn require_local_mode() -> Result<(), ApiError> {
    if ServerDeploymentMode::from_env() != Ok(ServerDeploymentMode::Local) {
        return Err(ApiError::with_status_and_code(
            StatusCode::FORBIDDEN,
            "local_sweep_unavailable",
            "Local sweeps are available only on local Fullmag deployments.",
        ));
    }
    Ok(())
}

pub(super) struct LocalPoolControlDriver {
    id: String,
    service: Arc<LocalService>,
    client: reqwest::Client,
    next_slot: AtomicU64,
}

impl LocalPoolControlDriver {
    pub(super) fn start(state: Arc<AppState>) -> Result<Arc<Self>, ApiError> {
        require_local_mode()?;
        let id = Uuid::new_v4().to_string();
        let service = Arc::new(LocalService {
            router: worker_router(state.clone()),
            state,
            token: format!("{}{}", Uuid::new_v4(), Uuid::new_v4()),
            sessions: Mutex::default(),
        });
        services()
            .lock()
            .map_err(|_| ApiError::internal("Local worker registry unavailable."))?
            .insert(id.clone(), Arc::downgrade(&service));
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|_| ApiError::internal("Local worker client unavailable."))?;
        Ok(Arc::new(Self {
            id,
            service,
            client,
            next_slot: AtomicU64::new(1),
        }))
    }

    fn base_url(&self, slot: u64) -> String {
        format!("http://{LOCAL_HOST}/{}/{slot}", self.id)
    }

    async fn close_sessions(&self, slot: Option<u64>) -> Result<(), String> {
        let ids = self
            .service
            .sessions
            .lock()
            .map_err(|_| "Local session registry unavailable.".to_string())?
            .iter()
            .filter(|(_, owner)| slot.is_none_or(|slot| **owner == slot))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        let mut failure = None;
        for id in ids {
            match handlers::sessions::delete_session(
                State(self.service.state.clone()),
                Path(id.clone()),
                Query(crate::schemas::session_files::DeleteSessionQuery {
                    purge_files: Some(false),
                }),
            )
            .await
            {
                Ok(_) => {
                    self.service
                        .sessions
                        .lock()
                        .map_err(|_| "Local session registry unavailable.".to_string())?
                        .remove(&id);
                }
                Err(error) => {
                    failure = Some(error.message.clone());
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

impl Drop for LocalPoolControlDriver {
    fn drop(&mut self) {
        if let Ok(mut registry) = services().lock() {
            registry.remove(&self.id);
        }
        let sessions = self
            .service
            .sessions
            .lock()
            .map(|ids| ids.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let state = self.service.state.clone();
            runtime.spawn(async move {
                for id in sessions {
                    let _ = handlers::sessions::delete_session(
                        State(state.clone()),
                        Path(id),
                        Query(crate::schemas::session_files::DeleteSessionQuery {
                            purge_files: Some(false),
                        }),
                    )
                    .await;
                }
            });
        }
    }
}

impl PoolControlDriver for LocalPoolControlDriver {
    fn is_local(&self) -> bool {
        true
    }

    fn enqueue_worker<'a>(
        &'a self,
        _access_token: &'a str,
        _project_id: Option<u64>,
        _name: &'a str,
        _partition: Partition,
        _num_cpus: u32,
        _memory_gb: u32,
        _time_limit: &'a str,
        _request_id: Uuid,
    ) -> BoxFuture<'a, Result<u64, SubmissionError>> {
        // The pool slot is the worker identity. No Slurm allocation is made.
        let slot = self.next_slot.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move { Ok(slot) })
    }

    fn connect_worker<'a>(
        &'a self,
        _access_token: &'a str,
        _username: &'a str,
        task_id: u64,
    ) -> BoxFuture<'a, Result<WorkerGrant, String>> {
        Box::pin(async move {
            Ok(WorkerGrant {
                ready: true,
                base_url: self.base_url(task_id),
                token: self.service.token.clone(),
            })
        })
    }

    fn cancel_worker<'a>(
        &'a self,
        _access_token: &'a str,
        _user_id: i64,
        task_id: u64,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { self.close_sessions(Some(task_id)).await })
    }

    fn finish_pool<'a>(&'a self, _pool_id: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if let Ok(mut registry) = services().lock() {
                registry.remove(&self.id);
            }
            if let Err(error) = self.close_sessions(None).await {
                tracing::warn!(%error, "Cannot close all local sweep sessions");
            }
        })
    }

    fn worker_http_client(&self) -> Result<&reqwest::Client, String> {
        Ok(&self.client)
    }

    fn validate_worker_url(&self, base_url: &str, _username: &str, task_id: u64) -> bool {
        base_url == self.base_url(task_id)
    }
}

fn local_error(message: impl Into<String>) -> ShardExecError {
    ShardExecError::Deterministic {
        summary: message.into(),
        details: String::new(),
    }
}

/// Dispatch virtual local URLs in process and leave real worker requests unchanged.
pub(super) async fn dispatch_worker_request(
    builder: reqwest::RequestBuilder,
) -> Result<reqwest::Response, ShardExecError> {
    let probe = builder
        .try_clone()
        .ok_or_else(|| local_error("Worker request cannot be cloned."))?
        .build()
        .map_err(|error| local_error(error.to_string()))?;
    if probe.url().host_str() != Some(LOCAL_HOST) {
        return builder.send().await.map_err(|error| {
            ShardExecError::Transient(format!("Worker transport error: {error}"))
        });
    }
    let url = probe.url();
    let (id, rest) = url
        .path()
        .trim_start_matches('/')
        .split_once('/')
        .ok_or_else(|| local_error("Invalid local worker URL."))?;
    let (slot, rest) = rest
        .split_once('/')
        .ok_or_else(|| local_error("Invalid local worker slot."))?;
    let slot = slot
        .parse::<u64>()
        .map_err(|_| local_error("Invalid local worker slot."))?;
    let service = services()
        .lock()
        .map_err(|_| local_error("Local worker registry unavailable."))?
        .get(id)
        .and_then(Weak::upgrade)
        .ok_or_else(|| local_error("Local worker capability expired."))?;
    if !auth::is_bearer_authorized(probe.headers(), &service.token) {
        return Err(local_error("Invalid local worker capability."));
    }
    let body = probe
        .body()
        .map(|body| {
            body.as_bytes()
                .map(<[u8]>::to_vec)
                .ok_or_else(|| local_error("Streaming local worker request is unsupported."))
        })
        .transpose()?
        .unwrap_or_default();
    let path = format!("/{rest}");
    let mut target_path = path.clone();
    let method = probe.method().clone();
    let create = method == axum::http::Method::POST && path == "/v2/sessions";
    let delete_id = if method == axum::http::Method::DELETE {
        path.strip_prefix("/v2/sessions/")
            .filter(|id| !id.contains('/'))
            .map(str::to_owned)
    } else {
        None
    };
    if create {
        let doc: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|_| local_error("Invalid local session request."))?;
        if doc["create_new_slot"] != true || doc["replace_current"] == true {
            return Err(local_error(
                "Local workers may only create isolated session slots.",
            ));
        }
    } else if let Some(subpath) = path.strip_prefix("/v2/sessions/current/") {
        let scope = probe
            .headers()
            .get(session_scope::HEADER_NAME)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| session_scope::parse_expected_session_scope(value).ok())
            .ok_or_else(|| local_error("Local worker session scope is required."))?;
        if service
            .sessions
            .lock()
            .map_err(|_| local_error("Local session registry unavailable."))?
            .get(&scope.session_id)
            != Some(&slot)
        {
            return Err(local_error(
                "Local worker cannot access an unowned session.",
            ));
        }
        // The target middleware resolves explicit session IDs and rewrites them
        // to the current-session route within that session's context.
        target_path = format!(
            "/v2/sessions/{}/{}",
            session_scope::encode_uri_component(&scope.session_id),
            subpath,
        );
    } else if let Some(ref id) = delete_id {
        if service
            .sessions
            .lock()
            .map_err(|_| local_error("Local session registry unavailable."))?
            .get(id)
            != Some(&slot)
        {
            return Err(local_error(
                "Local worker cannot delete an unowned session.",
            ));
        }
    } else {
        return Err(local_error("Unsupported local worker request."));
    }
    let uri = match url.query() {
        Some(query) => format!("{target_path}?{query}"),
        None => target_path,
    };
    let mut request = Request::new(Body::from(body));
    *request.method_mut() = method;
    *request.uri_mut() = uri
        .parse()
        .map_err(|_| local_error("Invalid local worker URI."))?;
    *request.headers_mut() = probe.headers().clone();
    let response = service
        .router
        .clone()
        .oneshot(request)
        .await
        .map_err(|_| local_error("Local worker service failed."))?;
    let (mut parts, body) = response.into_parts();
    let bytes = to_bytes(body, usize::MAX)
        .await
        .map_err(|error| local_error(error.to_string()))?;
    let mut session_id = delete_id.clone();
    if create && parts.status.is_success() {
        let doc: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|_| local_error("Local session creation returned invalid JSON."))?;
        let id = doc["session_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| local_error("Local session creation returned no ID."))?
            .to_owned();
        service
            .sessions
            .lock()
            .map_err(|_| local_error("Local session registry unavailable."))?
            .insert(id.clone(), slot);
        session_id = Some(id);
    } else if delete_id.is_some() && parts.status.is_success() {
        if let Ok(mut sessions) = service.sessions.lock() {
            sessions.remove(delete_id.as_ref().unwrap());
        }
        session_id = None;
    } else if path.starts_with("/v2/sessions/current/") {
        session_id = probe
            .headers()
            .get(session_scope::HEADER_NAME)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| session_scope::parse_expected_session_scope(value).ok())
            .map(|scope| scope.session_id);
    }
    if let Some(ctx) = session_id.and_then(|id| service.state.get_live_session(&id)) {
        let live = ctx.current_live_state.read().await;
        if let Some(snapshot) = live.as_ref() {
            let scope = router_v2::session_scope_for_live_snapshot(
                &service.state.request_scope_instance_id,
                ctx.current_live_session_epoch.load(Ordering::Acquire),
                snapshot,
            );
            if let Ok(value) = HeaderValue::from_str(&scope) {
                parts.headers.insert(session_scope::HEADER_NAME, value);
            }
        }
    }
    Ok(reqwest::Response::from(Response::from_parts(
        parts,
        bytes.to_vec(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capacity_config() -> fullmag_session::runtime_service::RuntimeServiceConfig {
        use fullmag_session::{
            host_resource_ledger::{
                HostResourceLedgerPolicy, HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1,
            },
            runtime_service::{RuntimeServiceConfig, RUNTIME_SERVICE_CONFIG_SCHEMA_V2},
            runtime_service_host::{
                RuntimeServiceHostExecution, RuntimeServiceHostPlacement,
                RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1,
            },
            FmsPreparationResourceOffer, FmsResourceBudget, FmsResourceKind,
            FmsSchedulerResourceOffer,
        };
        let budget = FmsResourceBudget {
            cpu_millis: 1000,
            memory_bytes: 1024,
            gpu_memory_bytes: 0,
            storage_bytes: 1024,
        };
        RuntimeServiceConfig {
            schema_version: RUNTIME_SERVICE_CONFIG_SCHEMA_V2.into(),
            store_root: PathBuf::from("/tmp/fullmag-test-store"),
            target_id: "desktop".into(),
            compute_pool_id: "compute".into(),
            preparation_pool_id: "preparation".into(),
            compute_resources: ["compute.a", "compute.b"]
                .into_iter()
                .map(|id| FmsSchedulerResourceOffer {
                    resource_id: id.into(),
                    kind: FmsResourceKind::Cpu,
                    budget: budget.clone(),
                })
                .collect(),
            preparation_resources: vec![FmsPreparationResourceOffer {
                resource_id: "preparation.a".into(),
                budget,
            }],
            worker_timeout_seconds: 10,
            preparation_timeout_seconds: 10,
            heartbeat_interval_milliseconds: 100,
            startup_timeout_seconds: 10,
            drain_timeout_seconds: 10,
            host_execution: Some(RuntimeServiceHostExecution {
                schema_version: RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1.into(),
                ledger_root: PathBuf::from("/tmp/fullmag-test-ledger"),
                policy: HostResourceLedgerPolicy {
                    schema_version: HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1.into(),
                    host_id: "host:test".into(),
                    topology_sha256: "a".repeat(64),
                    revision: 1,
                    owner_epoch: 1,
                    total_budget: FmsResourceBudget {
                        cpu_millis: 4000,
                        memory_bytes: 4096,
                        gpu_memory_bytes: 0,
                        storage_bytes: 4096,
                    },
                    gpu_vram_bytes_by_uuid: Default::default(),
                    allowed_cpu_ids: [0, 1, 2, 3].into_iter().collect(),
                },
                runtime_generation_sha256: None,
                compute_max_concurrency: 2,
                preparation_max_concurrency: 1,
                compute_placements: [
                    (
                        "compute.a".into(),
                        RuntimeServiceHostPlacement {
                            cpu_ids: [0].into_iter().collect(),
                            gpu_uuid: None,
                        },
                    ),
                    (
                        "compute.b".into(),
                        RuntimeServiceHostPlacement {
                            cpu_ids: [1].into_iter().collect(),
                            gpu_uuid: None,
                        },
                    ),
                ]
                .into_iter()
                .collect(),
                preparation_cpu_ids: [("preparation.a".into(), [2].into_iter().collect())]
                    .into_iter()
                    .collect(),
            }),
        }
    }

    #[test]
    fn capacity_requires_disjoint_placements_and_aggregate_budgets() {
        let config = capacity_config();
        assert!(config.validate().is_ok());
        assert_eq!(configured_capacity(&config, RequestedDevice::Cpu).0, 2);
        let mut shared = config.clone();
        shared
            .host_execution
            .as_mut()
            .unwrap()
            .compute_placements
            .get_mut("compute.b")
            .unwrap()
            .cpu_ids = [0].into_iter().collect();
        assert_eq!(
            configured_capacity(&shared, RequestedDevice::Cpu),
            (1, "local_runtime_shared_cpu_or_budget".into())
        );
        let mut memory = config.clone();
        memory
            .host_execution
            .as_mut()
            .unwrap()
            .policy
            .total_budget
            .memory_bytes = 2048;
        assert_eq!(configured_capacity(&memory, RequestedDevice::Cpu).0, 1);
        let mut preparation = config.clone();
        preparation
            .host_execution
            .as_mut()
            .unwrap()
            .preparation_cpu_ids
            .insert("preparation.a".into(), [0].into_iter().collect());
        assert_eq!(configured_capacity(&preparation, RequestedDevice::Cpu).0, 1);
        let mut limited = config.clone();
        limited
            .host_execution
            .as_mut()
            .unwrap()
            .compute_max_concurrency = 1;
        assert_eq!(configured_capacity(&limited, RequestedDevice::Cpu).0, 1);
        let mut missing = config;
        missing.host_execution = None;
        assert_eq!(configured_capacity(&missing, RequestedDevice::Cpu).0, 1);
    }

    #[test]
    fn capacity_rejects_repeated_physical_gpu() {
        use fullmag_session::FmsResourceKind;
        let mut config = capacity_config();
        for offer in &mut config.compute_resources {
            offer.kind = FmsResourceKind::Gpu;
            offer.budget.gpu_memory_bytes = 128;
        }
        for placement in config
            .host_execution
            .as_mut()
            .unwrap()
            .compute_placements
            .values_mut()
        {
            placement.gpu_uuid = Some("GPU-shared".into());
        }
        assert_eq!(
            configured_capacity(&config, RequestedDevice::Gpu),
            (1, "local_runtime_shared_gpu".into())
        );
        assert_eq!(configured_capacity(&config, RequestedDevice::Cpu).0, 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn capacity_probe_does_not_block_the_async_executor() {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let task = tokio::spawn(blocking_capacity(move || {
            let _ = started_tx.send(());
            release_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .ok()?;
            Some((2, "verified".into()))
        }));
        started_rx.await.unwrap();
        release_tx.send(()).unwrap();
        assert_eq!(task.await.unwrap(), (2, "verified".into()));
    }

    #[tokio::test]
    async fn local_workers_cannot_replace_or_access_another_session() {
        let state = crate::router_v2::tests::test_app_state();
        let request = serde_json::from_value(serde_json::json!({
            "name": "User session", "backend": "fdm", "device": "cpu", "precision": "double"
        }))
        .unwrap();
        let (_, axum::Json(user)) =
            handlers::sessions::create(State(state.clone()), axum::Json(request))
                .await
                .unwrap();
        let user_id = user.session_id;
        let driver = LocalPoolControlDriver::start(state.clone()).unwrap();
        let slot_a = driver
            .enqueue_worker("", None, "a", Partition::ProximaCpu, 1, 1, "", Uuid::new_v4())
            .await
            .unwrap();
        let slot_b = driver
            .enqueue_worker("", None, "b", Partition::ProximaCpu, 1, 1, "", Uuid::new_v4())
            .await
            .unwrap();
        assert_ne!(slot_a, slot_b);
        let a = driver.connect_worker("", "local", slot_a).await.unwrap();
        let b = driver.connect_worker("", "local", slot_b).await.unwrap();
        let create = || {
            driver
                .client
                .post(format!("{}/v2/sessions", a.base_url))
                .bearer_auth(&a.token)
                .json(&serde_json::json!({
                    "name": "Worker", "backend": "fdm", "device": "cpu", "precision": "double",
                    "create_new_slot": true
                }))
        };
        let mut scope = None;
        let response = super::super::pools::send_worker_request(create(), &mut scope)
            .await
            .unwrap();
        assert!(response.status().is_success());
        let worker: serde_json::Value = response.json().await.unwrap();
        assert_ne!(worker["session_id"], user_id);
        let worker_a_id = worker["session_id"].as_str().unwrap().to_owned();
        let mut scope_b = None;
        let response = super::super::pools::send_worker_request(
            driver
                .client
                .post(format!("{}/v2/sessions", b.base_url))
                .bearer_auth(&b.token)
                .json(&serde_json::json!({
                    "name": "Worker B", "backend": "fdm", "device": "cpu", "precision": "double",
                    "create_new_slot": true
                })),
            &mut scope_b,
        )
        .await
        .unwrap();
        assert!(response.status().is_success());
        let worker_b: serde_json::Value = response.json().await.unwrap();
        let worker_b_id = worker_b["session_id"].as_str().unwrap().to_owned();
        assert_ne!(worker_a_id, worker_b_id);
        assert_ne!(worker_b_id, user_id);
        // The private template must ignore the public router cache.
        let context_id = state.get_live_session(&worker_a_id).unwrap().context_id;
        state
            .session_router_cache
            .write()
            .unwrap()
            .insert(worker_a_id.clone(), (context_id, Router::new()));
        for (grant, scope, expected) in [(&a, &scope, &worker_a_id), (&b, &scope_b, &worker_b_id)] {
            let response = super::super::pools::send_worker_request(
                driver
                    .client
                    .get(format!("{}/v2/sessions/current/status", grant.base_url))
                    .bearer_auth(&grant.token)
                    .header(session_scope::HEADER_NAME, scope.as_ref().unwrap()),
                &mut None,
            )
            .await
            .unwrap();
            assert!(response.status().is_success());
            let status: crate::schemas::status::LiveStatus = response.json().await.unwrap();
            assert_eq!(&status.session.session_id, expected);
        }
        {
            let mut cache = state.session_router_cache.write().unwrap();
            assert!(cache.contains_key(&worker_a_id));
            assert!(!cache.contains_key(&worker_b_id));
            cache.remove(&worker_a_id);
        }
        assert_eq!(
            state.current_session_id().as_deref(),
            Some(user_id.as_str())
        );
        assert!(dispatch_worker_request(
            driver
                .client
                .get(format!("{}/v2/sessions/current/status", b.base_url))
                .bearer_auth(&b.token)
                .header(session_scope::HEADER_NAME, scope.as_ref().unwrap())
        )
        .await
        .is_err());
        assert!(dispatch_worker_request(
            driver
                .client
                .post(format!("{}/v2/sessions", a.base_url))
                .bearer_auth("invalid")
                .json(&serde_json::json!({"create_new_slot": true}))
        )
        .await
        .is_err());
        assert!(dispatch_worker_request(
            driver
                .client
                .post(format!("{}/v2/sessions", a.base_url))
                .bearer_auth(&a.token)
                .json(&serde_json::json!({"replace_current": true}))
        )
        .await
        .is_err());
        driver.cancel_worker("", -1, slot_a).await.unwrap();
        driver.finish_pool("test").await;
        assert!(state.get_live_session(&worker_a_id).is_none());
        assert!(state.get_live_session(&worker_b_id).is_none());
        assert!(dispatch_worker_request(
            driver
                .client
                .get(format!("{}/v2/sessions/current/status", b.base_url))
                .bearer_auth(&b.token)
                .header(session_scope::HEADER_NAME, scope_b.as_ref().unwrap())
        )
        .await
        .is_err());
        assert_eq!(
            state.current_session_id().as_deref(),
            Some(user_id.as_str())
        );
        handlers::sessions::delete_session(
            State(state),
            Path(user_id),
            Query(crate::schemas::session_files::DeleteSessionQuery {
                purge_files: Some(true),
            }),
        )
        .await
        .unwrap();
    }
}
