use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use axum::{
    extract::{Multipart, Query, State as AxumState},
    http::{header, HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use fullmag_authoring::{
    ModalFieldRetentionPolicy, PortCarryRule, PrimitiveStageNode, SceneDocument,
    StudyPipelineDocument, StudyPipelineNode, StudyPrimitiveStageKind, SweepAxisGenerator,
    SweepAxisSpec, SweepCombinator, SweepInitialStateSeed, SweepInvalidationScope, SweepLoopNode,
    SweepStatePolicy, STUDY_PIPELINE_VERSION_V3,
};
use fullmag_api::microlab::{
    pools::{
        is_valid_slurm_time_limit, sha256_hex, CreatePoolRequest, FailurePolicy, PoolControlDriver,
        PoolFsPolicy, PoolInputFile, PoolManager, PoolStatus, PoolTaskSpec, PoolTimingConfig,
        RequestedDevice, ShardStatus, SubmissionError, WorkerGrant, SESSION_SCOPE_HEADER,
    },
    queue::Partition,
    study_dag_orchestrator::{
        plan_study_sweep_dag, RetryStudySweepCasesRequest, StudyDagOrchestrator,
        StudySweepDagRunResponse, SubmitStudySweepDagRequest, SweepStatePolicyKind,
    },
    BoxFuture,
};
use serde_json::json;
use tokio::sync::Notify;
use uuid::Uuid;

const TEST_OWNER_ID: i64 = 42;
const TEST_USERNAME: &str = "researcher";
const TEST_ACCESS_TOKEN: &str = "test-microlab-jwt-token";

#[derive(Clone, Debug)]
struct ExecutedShardRecord {
    worker_slot: usize,
    shard_id: String,
    case_id: String,
    stage_id: String,
    received_files: HashMap<String, String>, // remote_rel_path -> sha256
    produced_m_final_sha256: Option<String>,
}

struct PipelinedOverlapBarrier {
    relax1_started: AtomicBool,
    eigen0_started: AtomicBool,
    overlap_observed: AtomicBool,
    notify: Notify,
}

impl PipelinedOverlapBarrier {
    fn new() -> Self {
        Self {
            relax1_started: AtomicBool::new(false),
            eigen0_started: AtomicBool::new(false),
            overlap_observed: AtomicBool::new(false),
            notify: Notify::new(),
        }
    }
}

struct SharedTestHarness {
    records: Mutex<Vec<ExecutedShardRecord>>,
    shared_mesh_uploads_per_worker: Mutex<HashMap<usize, usize>>,
    fail_shard_ids_once: Mutex<HashSet<String>>,
    always_fail_shard_ids: Mutex<HashSet<String>>,
    force_cpu_device: AtomicBool,
    per_shard_delay_ms: AtomicU64,
    pipelined_barrier: Option<Arc<PipelinedOverlapBarrier>>,
}

impl SharedTestHarness {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            records: Mutex::default(),
            shared_mesh_uploads_per_worker: Mutex::default(),
            fail_shard_ids_once: Mutex::default(),
            always_fail_shard_ids: Mutex::default(),
            force_cpu_device: AtomicBool::new(false),
            per_shard_delay_ms: AtomicU64::new(0),
            pipelined_barrier: None,
        })
    }
}

#[derive(Default)]
struct FakeWorkerSession {
    shard_id: String,
    case_id: String,
    stage_id: String,
    device: String,
    files: HashMap<String, Vec<u8>>,
    solve_failed: Option<String>,
}

struct FakeWorkerServerState {
    worker_slot: usize,
    expected_bearer: String,
    harness: Arc<SharedTestHarness>,
    session: Mutex<FakeWorkerSession>,
}

async fn spawn_fake_worker_server(
    worker_slot: usize,
    expected_bearer: &str,
    harness: Arc<SharedTestHarness>,
) -> (String, tokio::task::JoinHandle<()>) {
    let state = Arc::new(FakeWorkerServerState {
        worker_slot,
        expected_bearer: expected_bearer.to_owned(),
        harness,
        session: Mutex::default(),
    });

    let check_auth = |headers: &HeaderMap, expected: &str| -> Result<(), StatusCode> {
        let auth = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if auth == format!("Bearer {expected}") {
            Ok(())
        } else {
            Err(StatusCode::UNAUTHORIZED)
        }
    };

    let router = Router::new()
        .route(
            "/v2/sessions",
            post({
                let check_auth = check_auth;
                move |AxumState(st): AxumState<Arc<FakeWorkerServerState>>,
                      headers: HeaderMap,
                      Json(body): Json<serde_json::Value>| async move {
                    check_auth(&headers, &st.expected_bearer)?;
                    let mut sess = st.session.lock().unwrap();
                    sess.device = body["device"].as_str().unwrap_or("cpu").to_owned();
                    sess.files.clear();
                    sess.shard_id.clear();
                    sess.case_id.clear();
                    sess.stage_id.clear();
                    sess.solve_failed = None;
                    Ok::<_, StatusCode>((
                        StatusCode::CREATED,
                        [(SESSION_SCOPE_HEADER, "session=s1&epoch=1&request_scope_epoch=1")],
                        Json(json!({"session_id": "s1"})),
                    ))
                }
            }),
        )
        .route(
            "/v2/sessions/current/status",
            get(
                move |AxumState(st): AxumState<Arc<FakeWorkerServerState>>,
                      headers: HeaderMap| async move {
                    check_auth(&headers, &st.expected_bearer)?;
                    let dev = st.session.lock().unwrap().device.clone();
                    let eff_dev = if st.harness.force_cpu_device.load(Ordering::SeqCst) {
                        "cpu".to_string()
                    } else if dev == "auto" {
                        "gpu".to_string()
                    } else {
                        dev.clone()
                    };
                    Ok::<_, StatusCode>(Json(json!({
                        "requested_execution": {"backend": "fem", "device": dev, "precision": "double"},
                        "effective_execution": {"backend": "fem", "device": eff_dev, "precision": "double"},
                        "fallback": null
                    })))
                },
            ),
        )
        .route(
            "/v2/sessions/current/files/upload",
            post(
                move |AxumState(st): AxumState<Arc<FakeWorkerServerState>>,
                      headers: HeaderMap,
                      mut multipart: Multipart| async move {
                    check_auth(&headers, &st.expected_bearer)?;
                    let mut target_dir = String::new();
                    let mut uploaded = Vec::new();
                    while let Some(field) = multipart.next_field().await.unwrap() {
                        let name = field.name().unwrap_or("").to_owned();
                        if name == "target_dir" {
                            target_dir = field.text().await.unwrap();
                        } else if name == "file" {
                            let fname = field.file_name().unwrap().to_owned();
                            let data = field.bytes().await.unwrap().to_vec();
                            let sha = sha256_hex(&data);
                            let rel = if target_dir.is_empty() {
                                fname.clone()
                            } else {
                                format!("{target_dir}/{fname}")
                            };
                            if rel == "shared_mesh.msh" {
                                *st.harness
                                    .shared_mesh_uploads_per_worker
                                    .lock()
                                    .unwrap()
                                    .entry(st.worker_slot)
                                    .or_insert(0) += 1;
                            }
                            if rel == "fullmag_shard_parameters.json" {
                                if let Ok(params) =
                                    serde_json::from_slice::<serde_json::Value>(&data)
                                {
                                    let mut sess = st.session.lock().unwrap();
                                    sess.case_id = params["case_id"]
                                        .as_str()
                                        .unwrap_or("")
                                        .to_owned();
                                    sess.stage_id = params["stage_id"]
                                        .as_str()
                                        .unwrap_or("")
                                        .to_owned();
                                    sess.shard_id = params["shard_id"]
                                        .as_str()
                                        .map(str::to_owned)
                                        .unwrap_or_else(|| {
                                            format!("{}::{}", sess.case_id, sess.stage_id)
                                        });
                                }
                            }
                            st.session
                                .lock()
                                .unwrap()
                                .files
                                .insert(rel.clone(), data.clone());
                            uploaded.push(json!({
                                "relative_path": rel,
                                "absolute_path": format!("/worker-session/{rel}"),
                                "name": fname,
                                "size_bytes": data.len(),
                                "sha256": sha,
                                "kind": "file",
                                "invalidated_bound_script": false
                            }));
                        }
                    }
                    Ok::<_, StatusCode>((
                        StatusCode::CREATED,
                        Json(json!({
                            "session_id": "s1",
                            "session_dir": "/worker-session",
                            "uploaded": uploaded,
                            "session_files_revision": 1
                        })),
                    ))
                },
            ),
        )
        .route(
            "/v2/sessions/current/model/script/bind",
            post(
                move |AxumState(st): AxumState<Arc<FakeWorkerServerState>>,
                      headers: HeaderMap| async move {
                    check_auth(&headers, &st.expected_bearer)?;
                    Ok::<_, StatusCode>(Json(json!({
                        "script_binding_id": "bind-1",
                        "binding_revision": 1,
                        "script_revision": 1
                    })))
                },
            ),
        )
        .route(
            "/v2/sessions/current/model/script/apply",
            post(
                move |AxumState(st): AxumState<Arc<FakeWorkerServerState>>,
                      headers: HeaderMap,
                      Json(body): Json<serde_json::Value>| async move {
                    if let Err(code) = check_auth(&headers, &st.expected_bearer) {
                        return code.into_response();
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "scene_revision": 1,
                            "script_revision": 1,
                            "script_binding_id": "bind-1",
                            "binding_revision": 1,
                            "source_sha256": body["consent"]["script_sha256"]
                        })),
                    )
                        .into_response()
                },
            ),
        )
        .route(
            "/v2/sessions/current/simulation/commands",
            post(
                move |AxumState(st): AxumState<Arc<FakeWorkerServerState>>,
                      headers: HeaderMap,
                      Json(body): Json<serde_json::Value>| async move {
                    check_auth(&headers, &st.expected_bearer)?;
                    if body["kind"] == "stop" {
                        return Ok::<_, StatusCode>(Json(json!({
                            "accepted": true,
                            "command_id": "cmd-stop"
                        })));
                    }

                    let (shard_id, case_id, stage_id, received_files) = {
                        let sess = st.session.lock().unwrap();
                        let received = sess
                            .files
                            .iter()
                            .map(|(k, v)| (k.clone(), sha256_hex(v)))
                            .collect::<HashMap<_, _>>();
                        (
                            sess.shard_id.clone(),
                            sess.case_id.clone(),
                            sess.stage_id.clone(),
                            received,
                        )
                    };

                    // Optional pipelined overlap barrier to deterministically prove
                    // case_0000::eigen executes concurrently with case_0001::relax.
                    if let Some(barrier) = &st.harness.pipelined_barrier {
                        if shard_id == "case_0001::relax" {
                            barrier.relax1_started.store(true, Ordering::SeqCst);
                            barrier.notify.notify_waiters();
                            let _ = tokio::time::timeout(Duration::from_millis(800), async {
                                while !barrier.eigen0_started.load(Ordering::SeqCst) {
                                    let notified = barrier.notify.notified();
                                    tokio::pin!(notified);
                                    notified.as_mut().enable();
                                    if barrier.eigen0_started.load(Ordering::SeqCst) {
                                        break;
                                    }
                                    notified.await;
                                }
                            })
                            .await;
                            if barrier.eigen0_started.load(Ordering::SeqCst) {
                                barrier.overlap_observed.store(true, Ordering::SeqCst);
                            }
                        } else if shard_id == "case_0000::eigen" {
                            barrier.eigen0_started.store(true, Ordering::SeqCst);
                            barrier.notify.notify_waiters();
                            let _ = tokio::time::timeout(Duration::from_millis(800), async {
                                while !barrier.relax1_started.load(Ordering::SeqCst) {
                                    let notified = barrier.notify.notified();
                                    tokio::pin!(notified);
                                    notified.as_mut().enable();
                                    if barrier.relax1_started.load(Ordering::SeqCst) {
                                        break;
                                    }
                                    notified.await;
                                }
                            })
                            .await;
                            if barrier.relax1_started.load(Ordering::SeqCst) {
                                barrier.overlap_observed.store(true, Ordering::SeqCst);
                            }
                        }
                    }

                    let delay = st.harness.per_shard_delay_ms.load(Ordering::SeqCst);
                    if delay > 0 {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                    }

                    let should_fail = st
                        .harness
                        .always_fail_shard_ids
                        .lock()
                        .unwrap()
                        .contains(&shard_id)
                        || st
                            .harness
                            .fail_shard_ids_once
                            .lock()
                            .unwrap()
                            .remove(&shard_id);

                    let mut produced_m_final_sha = None;
                    {
                        let mut sess = st.session.lock().unwrap();
                        if should_fail {
                            sess.solve_failed = Some(format!(
                                "Simulated solver failure for shard '{shard_id}'"
                            ));
                        } else if stage_id == "relax" || stage_id == "eq" {
                            let m_final = serde_json::to_vec(&json!({
                                "schema": "magnetization_state.v1",
                                "case_id": case_id,
                                "stage_id": stage_id,
                                "seed_sha256": received_files.get("m_seed.json"),
                                "m_avg": [0.99, 0.01, 0.0]
                            }))
                            .unwrap();
                            produced_m_final_sha = Some(sha256_hex(&m_final));
                            sess.files.insert("m_final.json".to_string(), m_final);
                        } else {
                            let eigen = serde_json::to_vec(&json!({
                                "case_id": case_id,
                                "stage_id": stage_id,
                                "equilibrium_sha256": received_files.get("m_equilibrium.json"),
                                "frequencies_ghz": [5.1, 7.4]
                            }))
                            .unwrap();
                            sess.files
                                .insert("eigen_spectrum.json".to_string(), eigen);
                        }
                    }

                    st.harness.records.lock().unwrap().push(ExecutedShardRecord {
                        worker_slot: st.worker_slot,
                        shard_id,
                        case_id,
                        stage_id,
                        received_files,
                        produced_m_final_sha256: produced_m_final_sha,
                    });

                    Ok(Json(json!({
                        "accepted": true,
                        "command_id": "cmd-1"
                    })))
                },
            ),
        )
        .route(
            "/v2/sessions/current/simulation/commands/:command_id",
            get(
                move |AxumState(st): AxumState<Arc<FakeWorkerServerState>>,
                      headers: HeaderMap| async move {
                    check_auth(&headers, &st.expected_bearer)?;
                    let (failed, dev) = {
                        let sess = st.session.lock().unwrap();
                        (sess.solve_failed.clone(), sess.device.clone())
                    };
                    if let Some(err) = failed {
                        return Ok::<_, StatusCode>(Json(json!({
                            "command_id": "cmd-1",
                            "status": "failed",
                            "error": err
                        })));
                    }
                    let resolved_dev = if st.harness.force_cpu_device.load(Ordering::SeqCst) {
                        "cpu"
                    } else if dev == "auto" {
                        "gpu"
                    } else {
                        dev.as_str()
                    };
                    Ok(Json(json!({
                        "command_id": "cmd-1",
                        "status": "completed",
                        "requested_execution": {"backend": "fem", "device": dev},
                        "resolved_execution": {"backend": "fem", "device": resolved_dev}
                    })))
                },
            ),
        )
        .route(
            "/v2/sessions/current/files",
            get(
                move |AxumState(st): AxumState<Arc<FakeWorkerServerState>>,
                      headers: HeaderMap| async move {
                    check_auth(&headers, &st.expected_bearer)?;
                    let sess = st.session.lock().unwrap();
                    let entries: Vec<serde_json::Value> = sess
                        .files
                        .iter()
                        .map(|(rel, bytes)| {
                            json!({
                                "name": rel.rsplit('/').next().unwrap_or(rel),
                                "relative_path": rel,
                                "absolute_path": format!("/worker-session/{rel}"),
                                "kind": "file",
                                "size_bytes": bytes.len(),
                                "sha256": sha256_hex(bytes),
                                "readable": true,
                                "writable": true
                            })
                        })
                        .collect();
                    Ok::<_, StatusCode>(Json(json!({
                        "session_id": "s1",
                        "session_dir": "/worker-session",
                        "current_rel_path": "",
                        "parent_rel_path": null,
                        "entries": entries,
                        "total_bytes": 0,
                        "max_upload_bytes": 104857600,
                        "session_files_revision": 2
                    })))
                },
            ),
        )
        .route(
            "/v2/sessions/current/files/download",
            get(
                move |AxumState(st): AxumState<Arc<FakeWorkerServerState>>,
                      headers: HeaderMap,
                      Query(q): Query<HashMap<String, String>>| async move {
                    check_auth(&headers, &st.expected_bearer)?;
                    let path = q.get("path").cloned().unwrap_or_default();
                    let bytes = st
                        .session
                        .lock()
                        .unwrap()
                        .files
                        .get(&path)
                        .cloned()
                        .ok_or(StatusCode::NOT_FOUND)?;
                    Ok::<_, StatusCode>((
                        [(header::CONTENT_TYPE, "application/octet-stream")],
                        bytes,
                    ))
                },
            ),
        )
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("http://{addr}"), handle)
}

struct MockSlurmDriver {
    next_task_id: AtomicU64,
    enqueue_count: AtomicUsize,
    enqueued_tasks: Mutex<Vec<u64>>,
    cancelled_tasks: Mutex<Vec<u64>>,
    workers: Mutex<HashMap<u64, (String, String)>>,
    endpoints: Vec<(String, String)>,
    http_client: reqwest::Client,
}

impl MockSlurmDriver {
    fn new(endpoints: Vec<(String, String)>) -> Self {
        Self {
            next_task_id: AtomicU64::new(2000),
            enqueue_count: AtomicUsize::new(0),
            enqueued_tasks: Mutex::default(),
            cancelled_tasks: Mutex::default(),
            workers: Mutex::default(),
            endpoints,
            http_client: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
        }
    }
}

impl PoolControlDriver for MockSlurmDriver {
    fn enqueue_worker<'a>(
        &'a self,
        _access_token: &'a str,
        _project_id: u64,
        _name: &'a str,
        _partition: Partition,
        _num_cpus: u32,
        _memory_gb: u32,
        _time_limit: &'a str,
        _request_id: Uuid,
    ) -> BoxFuture<'a, Result<u64, SubmissionError>> {
        Box::pin(async move {
            let idx = self.enqueue_count.fetch_add(1, Ordering::SeqCst);
            let tid = self.next_task_id.fetch_add(1, Ordering::SeqCst) + 1;
            let cfg = self.endpoints[idx % self.endpoints.len()].clone();
            self.workers.lock().unwrap().insert(tid, cfg);
            self.enqueued_tasks.lock().unwrap().push(tid);
            Ok(tid)
        })
    }

    fn connect_worker<'a>(
        &'a self,
        _access_token: &'a str,
        _username: &'a str,
        task_id: u64,
    ) -> BoxFuture<'a, Result<WorkerGrant, String>> {
        Box::pin(async move {
            let guard = self.workers.lock().unwrap();
            let (url, token) = guard
                .get(&task_id)
                .ok_or_else(|| "unknown mock worker task".to_string())?;
            Ok(WorkerGrant {
                ready: true,
                base_url: url.clone(),
                token: token.clone(),
            })
        })
    }

    fn cancel_worker<'a>(
        &'a self,
        _access_token: &'a str,
        _user_id: i64,
        task_id: u64,
    ) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.cancelled_tasks.lock().unwrap().push(task_id);
            Ok(())
        })
    }

    fn worker_http_client(&self) -> Result<&reqwest::Client, String> {
        Ok(&self.http_client)
    }

    fn validate_worker_url(&self, base_url: &str, _username: &str, _task_id: u64) -> bool {
        base_url.starts_with("http://127.0.0.1:")
    }
}

fn fast_timings() -> PoolTimingConfig {
    PoolTimingConfig {
        connect_poll_interval: Duration::from_millis(5),
        max_connect_polls: 100,
        command_initial_poll: Duration::from_millis(5),
        command_max_poll: Duration::from_millis(20),
        max_command_polls: 400,
    }
}

fn build_bias_field_axis(count: usize) -> SweepAxisSpec {
    let generator = SweepAxisGenerator::Linspace {
        start_si: 7_957.747_154_594_767,
        stop_si: 238_732.414_637_843_03,
        count,
    };
    let values_si = generator.expand_values_si().unwrap();
    SweepAxisSpec {
        name: "B_ext_x".to_string(),
        target_path: "interactions.zeeman.field_a_per_m[0]".to_string(),
        expression: None,
        generator,
        si_unit: "A/m".to_string(),
        display_unit: Some("T".to_string()),
        values_si,
    }
}

fn make_primitive(id: &str, kind: StudyPrimitiveStageKind) -> StudyPipelineNode {
    StudyPipelineNode::Primitive(PrimitiveStageNode {
        id: id.to_string(),
        label: id.to_string(),
        enabled: true,
        notes: None,
        source: None,
        stage_kind: kind,
        payload: BTreeMap::new(),
    })
}

fn build_scene_with_sweep(sweep: SweepLoopNode) -> SceneDocument {
    let mut scene: SceneDocument = serde_json::from_value(json!({
        "revision": 7,
        "study": {
            "backend": "fem",
            "requested_backend": "fem",
            "requested_device": "gpu"
        }
    }))
    .unwrap();
    scene.study.study_pipeline = Some(StudyPipelineDocument {
        version: STUDY_PIPELINE_VERSION_V3.to_string(),
        nodes: vec![StudyPipelineNode::Sweep(sweep)],
    });
    scene
}

fn base_submit_request(
    max_workers: usize,
    partition: Partition,
    requested_device: RequestedDevice,
) -> SubmitStudySweepDagRequest {
    SubmitStudySweepDagRequest {
        session_id: "sess-test-1".to_string(),
        scene_revision: 7,
        request_id: Uuid::new_v4(),
        project_id: 44,
        partition,
        requested_device,
        max_workers,
        num_cpus: 8,
        memory_gb: 32,
        time_limit: "02:00:00".to_string(),
        pilot_only: false,
        retry_case_ids: None,
        sweep_node_id: None,
        parallel_override: None,
        output_directory: None,
        shared_mesh_files: Vec::new(),
    }
}

async fn wait_for_terminal_run(
    orchestrator: &StudyDagOrchestrator,
    pool_id: &str,
) -> StudySweepDagRunResponse {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let resp = orchestrator
                .get_run_direct(pool_id, TEST_OWNER_ID)
                .expect("run should exist");
            if matches!(
                resp.pool.status,
                PoolStatus::Completed | PoolStatus::Failed | PoolStatus::Cancelled
            ) {
                // Wait briefly until all worker slots finish Slurm teardown (`released` / `cancelled`).
                let all_workers_done = resp.pool.workers.iter().all(|w| {
                    matches!(
                        w.status.as_str(),
                        "released" | "cancelled" | "failed" | "release_unconfirmed"
                    )
                });
                if all_workers_done {
                    return resp;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("study sweep pool timed out waiting for terminal status")
}

#[tokio::test]
async fn independent_30_cases_uploads_shared_mesh_once_per_worker_and_steals_work_across_20_workers() {
    let temp = tempfile::tempdir().unwrap();
    let harness = SharedTestHarness::new();
    harness.per_shard_delay_ms.store(15, Ordering::SeqCst);

    let mut endpoints = Vec::new();
    let mut handles = Vec::new();
    for slot in 0..20 {
        let token = format!("worker_indep_token_{slot:02}_0123456789abcdef012345");
        let (url, handle) = spawn_fake_worker_server(slot, &token, harness.clone()).await;
        endpoints.push((url, token));
        handles.push(handle);
    }

    let driver = Arc::new(MockSlurmDriver::new(endpoints));
    let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
        driver.clone(),
        PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
        fast_timings(),
    ));
    let orchestrator = Arc::new(StudyDagOrchestrator::new(pool_manager));

    let sweep = SweepLoopNode {
        id: "sweep_independent_30".to_string(),
        label: "30-point independent field sweep".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![build_bias_field_axis(30)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![make_primitive("relax", StudyPrimitiveStageKind::Relax)],
    };
    let scene = build_scene_with_sweep(sweep);
    let mut req = base_submit_request(20, Partition::Proxima, RequestedDevice::Gpu);
    req.shared_mesh_files.push(PoolInputFile {
        remote_name: "shared_mesh.msh".to_string(),
        local_path: None,
        content_utf8: Some("$MeshFormat\n2.2 0 8\n$EndMeshFormat\n".to_string()),
        content_base64: None,
        expected_sha256: None,
    });

    let submitted = orchestrator
        .submit_scene_sweep_direct(
            &scene,
            req,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
        )
        .await
        .expect("30-case independent GPU sweep should submit");

    assert_eq!(submitted.plan.total_cases, 30);
    assert_eq!(submitted.plan.effective_max_workers, 20);
    assert!(submitted.plan.shared_mesh_pinned);
    assert_eq!(
        submitted.plan.invalidation_scope,
        SweepInvalidationScope::EquilibriumFixedMesh
    );
    assert_eq!(submitted.plan.state_policy, SweepStatePolicyKind::Independent);

    let finished = wait_for_terminal_run(&orchestrator, &submitted.pool_id).await;
    assert_eq!(finished.pool.status, PoolStatus::Completed);
    assert_eq!(finished.pool.completed_tasks, 30);
    assert_eq!(finished.pool.failed_tasks, 0);

    for shard in &finished.pool.shards {
        assert_eq!(shard.status, ShardStatus::Completed);
        assert_eq!(
            shard
                .resolved_execution
                .as_ref()
                .unwrap()["effective_execution"]["device"],
            "gpu"
        );
    }

    // Verify work-stealing across multiple distinct workers and exact 30 distinct shards.
    let records = harness.records.lock().unwrap().clone();
    let distinct_workers: HashSet<usize> = records.iter().map(|r| r.worker_slot).collect();
    let distinct_shards: HashSet<&str> = records.iter().map(|r| r.shard_id.as_str()).collect();
    assert!(
        distinct_workers.len() >= 2,
        "expected work-stealing across multiple workers, observed only {}",
        distinct_workers.len()
    );
    assert_eq!(distinct_shards.len(), 30);

    // Shared mesh uploaded at most once per warm worker (<= 20 total, never 30!).
    let uploads = harness.shared_mesh_uploads_per_worker.lock().unwrap().clone();
    let total_mesh_uploads: usize = uploads.values().sum();
    assert!(
        total_mesh_uploads >= 1 && total_mesh_uploads <= 20,
        "expected shared_mesh.msh uploaded once per active worker (<=20), got {total_mesh_uploads}"
    );
    for (slot, count) in &uploads {
        assert_eq!(
            *count, 1,
            "warm worker slot {slot} uploaded shared_mesh.msh {count} times instead of 1"
        );
    }

    // Automatic Slurm teardown for every single allocated worker!
    let mut enqueued = driver.enqueued_tasks.lock().unwrap().clone();
    let mut cancelled = driver.cancelled_tasks.lock().unwrap().clone();
    enqueued.sort_unstable();
    cancelled.sort_unstable();
    cancelled.dedup();
    assert_eq!(enqueued.len(), 20);
    assert_eq!(cancelled, enqueued);

    for handle in handles {
        handle.abort();
    }
}

#[tokio::test]
async fn pure_continuation_clamps_slurm_workers_to_one_and_rejects_parallel_override() {
    let temp = tempfile::tempdir().unwrap();
    let harness = SharedTestHarness::new();
    let token = "worker_cont_token_0123456789abcdef01234567";
    let (url, handle) = spawn_fake_worker_server(0, token, harness.clone()).await;

    let driver = Arc::new(MockSlurmDriver::new(vec![(url, token.to_string())]));
    let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
        driver.clone(),
        PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
        fast_timings(),
    ));
    let orchestrator = Arc::new(StudyDagOrchestrator::new(pool_manager));

    let sweep = SweepLoopNode {
        id: "sweep_hysteresis_5".to_string(),
        label: "5-step hysteresis continuation".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![build_bias_field_axis(5)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Continuation {
            carry_ports: vec![PortCarryRule {
                from_stage_id: "relax".to_string(),
                from_port: "final_state".to_string(),
                to_stage_id: "relax".to_string(),
                to_port: "initial_state".to_string(),
            }],
            rollback_supervisor: None,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![make_primitive("relax", StudyPrimitiveStageKind::Relax)],
    };
    let scene = build_scene_with_sweep(sweep);

    // 1. Explicit parallel_override: Some(true) MUST fail closed with 400 and allocate 0 workers.
    let mut bad_req = base_submit_request(20, Partition::Proxima, RequestedDevice::Gpu);
    bad_req.parallel_override = Some(true);
    let err = orchestrator
        .submit_scene_sweep_direct(
            &scene,
            bad_req,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
        )
        .await
        .expect_err("parallel_override on Continuation must fail closed");
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        err.code.as_deref(),
        Some("sweep_continuation_parallel_override_forbidden")
    );
    assert_eq!(driver.enqueue_count.load(Ordering::SeqCst), 0);

    // 2. Normal request with max_workers=20 clamps to 1 worker and executes strictly 0->1->2->3->4.
    let req = base_submit_request(20, Partition::Proxima, RequestedDevice::Gpu);
    let preview = plan_study_sweep_dag(&scene, &req).expect("plan preview should succeed");
    assert_eq!(preview.effective_max_workers, 1);
    assert_eq!(
        preview.clamping_reason.as_deref(),
        Some("pure_continuation_chain_serial")
    );

    let submitted = orchestrator
        .submit_scene_sweep_direct(
            &scene,
            req,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
        )
        .await
        .expect("continuation sweep should submit");
    let finished = wait_for_terminal_run(&orchestrator, &submitted.pool_id).await;
    assert_eq!(finished.pool.status, PoolStatus::Completed);
    assert_eq!(finished.pool.completed_tasks, 5);
    assert_eq!(driver.enqueue_count.load(Ordering::SeqCst), 1);

    let records = harness.records.lock().unwrap().clone();
    let executed_order: Vec<&str> = records.iter().map(|r| r.case_id.as_str()).collect();
    assert_eq!(
        executed_order,
        vec!["case_0000", "case_0001", "case_0002", "case_0003", "case_0004"]
    );
    assert!(!records[0].received_files.contains_key("m_seed.json"));
    for pair in records.windows(2) {
        let prev_sha = pair[0]
            .produced_m_final_sha256
            .as_deref()
            .expect("previous relax must emit m_final.json");
        let next_seed_sha = pair[1]
            .received_files
            .get("m_seed.json")
            .map(String::as_str)
            .expect("next relax must receive SHA-256 verified m_seed.json");
        assert_eq!(next_seed_sha, prev_sha);
    }

    assert_eq!(driver.cancelled_tasks.lock().unwrap().as_slice(), &[2001]);
    handle.abort();
}

#[tokio::test]
async fn pipelined_continuation_streams_relaxed_states_into_parallel_eigenmode_workers() {
    let temp = tempfile::tempdir().unwrap();
    let barrier = Arc::new(PipelinedOverlapBarrier::new());
    let harness = Arc::new(SharedTestHarness {
        records: Mutex::default(),
        shared_mesh_uploads_per_worker: Mutex::default(),
        fail_shard_ids_once: Mutex::default(),
        always_fail_shard_ids: Mutex::default(),
        force_cpu_device: AtomicBool::new(false),
        per_shard_delay_ms: AtomicU64::new(0),
        pipelined_barrier: Some(barrier.clone()),
    });

    let mut endpoints = Vec::new();
    let mut handles = Vec::new();
    for slot in 0..4 {
        let token = format!("worker_pipe_token_{slot:02}_0123456789abcdef0123456");
        let (url, handle) = spawn_fake_worker_server(slot, &token, harness.clone()).await;
        endpoints.push((url, token));
        handles.push(handle);
    }

    let driver = Arc::new(MockSlurmDriver::new(endpoints));
    let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
        driver.clone(),
        PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
        fast_timings(),
    ));
    let orchestrator = Arc::new(StudyDagOrchestrator::new(pool_manager));

    let sweep = SweepLoopNode {
        id: "sweep_pipelined_3".to_string(),
        label: "3-point pipelined relax -> eigenmodes".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![build_bias_field_axis(3)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::PipelinedContinuation {
            carry_ports: vec![PortCarryRule {
                from_stage_id: "relax".to_string(),
                from_port: "final_state".to_string(),
                to_stage_id: "relax".to_string(),
                to_port: "initial_state".to_string(),
            }],
            rollback_supervisor: None,
            sequential_prefix_until_stage_id: "relax".to_string(),
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![
            make_primitive("relax", StudyPrimitiveStageKind::Relax),
            make_primitive("eigen", StudyPrimitiveStageKind::Eigenmodes),
        ],
    };
    let scene = build_scene_with_sweep(sweep);
    let req = base_submit_request(4, Partition::Proxima, RequestedDevice::Gpu);

    let submitted = orchestrator
        .submit_scene_sweep_direct(
            &scene,
            req,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
        )
        .await
        .expect("pipelined continuation sweep should submit");

    assert_eq!(
        submitted.plan.state_policy,
        SweepStatePolicyKind::PipelinedContinuation
    );
    assert_eq!(submitted.plan.total_dag_shards, 6);
    assert!(submitted.plan.effective_max_workers >= 2);

    let finished = wait_for_terminal_run(&orchestrator, &submitted.pool_id).await;
    assert_eq!(finished.pool.status, PoolStatus::Completed);
    assert_eq!(finished.pool.completed_tasks, 6);

    // Proof of genuine parallel producer-consumer overlap:
    // case_0000::eigen ran concurrently with case_0001::relax on a separate worker!
    assert!(
        barrier.overlap_observed.load(Ordering::SeqCst),
        "case_0000::eigen must start concurrently with case_0001::relax on a parallel worker"
    );

    let records = harness.records.lock().unwrap().clone();
    let eigen0 = records
        .iter()
        .find(|r| r.shard_id == "case_0000::eigen")
        .expect("case_0000::eigen record");
    let relax1 = records
        .iter()
        .find(|r| r.shard_id == "case_0001::relax")
        .expect("case_0001::relax record");
    assert_ne!(
        eigen0.worker_slot, relax1.worker_slot,
        "case_0000::eigen and case_0001::relax must execute on distinct workers"
    );
    let hook_events = orchestrator
        .recorded_shard_events(&submitted.pool_id, TEST_OWNER_ID)
        .expect("shard completion hook events recorded");
    assert_eq!(hook_events.len(), 6);
    assert!(hook_events.iter().all(|(_, st)| *st == ShardStatus::Completed));
    let relax_records: Vec<&ExecutedShardRecord> =
        records.iter().filter(|r| r.stage_id == "relax").collect();
    let relax_order: Vec<&str> = relax_records.iter().map(|r| r.case_id.as_str()).collect();
    assert_eq!(relax_order, vec!["case_0000", "case_0001", "case_0002"]);

    // Verify SHA-256 chain across relax stages AND into each parallel eigen stage.
    let mut relax_sha_by_case = HashMap::new();
    for (idx, rec) in relax_records.iter().enumerate() {
        let m_final_sha = rec
            .produced_m_final_sha256
            .clone()
            .expect("relax must produce m_final.json");
        if idx > 0 {
            let prev_case = format!("case_{:04}", idx - 1);
            assert_eq!(
                rec.received_files.get("m_seed.json"),
                relax_sha_by_case.get(&prev_case)
            );
        }
        relax_sha_by_case.insert(rec.case_id.clone(), m_final_sha);
    }

    for eigen in records.iter().filter(|r| r.stage_id == "eigen") {
        let expected = relax_sha_by_case
            .get(&eigen.case_id)
            .expect("matching relax output SHA-256");
        assert_eq!(
            eigen.received_files.get("m_equilibrium.json"),
            Some(expected),
            "eigen shard for {} must receive exact SHA-256 m_equilibrium.json",
            eigen.case_id
        );
    }

    let mut enqueued = driver.enqueued_tasks.lock().unwrap().clone();
    let mut cancelled = driver.cancelled_tasks.lock().unwrap().clone();
    enqueued.sort_unstable();
    cancelled.sort_unstable();
    cancelled.dedup();
    assert_eq!(cancelled, enqueued);

    for handle in handles {
        handle.abort();
    }
}

#[tokio::test]
async fn pilot_only_executes_case_zero_and_returns_resource_sizing_estimate() {
    let temp = tempfile::tempdir().unwrap();
    let harness = SharedTestHarness::new();
    harness.per_shard_delay_ms.store(25, Ordering::SeqCst);
    let token = "worker_pilot_token_0123456789abcdef0123456";
    let (url, handle) = spawn_fake_worker_server(0, token, harness.clone()).await;

    let driver = Arc::new(MockSlurmDriver::new(vec![(url, token.to_string())]));
    let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
        driver.clone(),
        PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
        fast_timings(),
    ));
    let orchestrator = Arc::new(StudyDagOrchestrator::new(pool_manager));

    let sweep = SweepLoopNode {
        id: "sweep_pilot_30".to_string(),
        label: "30-point sweep with pilot sizing".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![build_bias_field_axis(30)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![
            make_primitive("relax", StudyPrimitiveStageKind::Relax),
            make_primitive("eigen", StudyPrimitiveStageKind::Eigenmodes),
        ],
    };
    let scene = build_scene_with_sweep(sweep);
    let mut req = base_submit_request(20, Partition::Proxima, RequestedDevice::Gpu);
    req.pilot_only = true;
    req.memory_gb = 32;

    let submitted = orchestrator
        .submit_scene_sweep_direct(
            &scene,
            req,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
        )
        .await
        .expect("pilot sweep should submit");

    assert!(submitted.plan.pilot_only);
    assert_eq!(submitted.plan.total_cases, 30);
    assert_eq!(submitted.plan.effective_max_workers, 1);
    assert_eq!(submitted.plan.total_dag_shards, 2);

    let finished = wait_for_terminal_run(&orchestrator, &submitted.pool_id).await;
    assert_eq!(finished.pool.status, PoolStatus::Completed);
    assert_eq!(finished.pool.completed_tasks, 2);
    assert_eq!(driver.enqueue_count.load(Ordering::SeqCst), 1);
    assert_eq!(driver.cancelled_tasks.lock().unwrap().as_slice(), &[2001]);

    let records = harness.records.lock().unwrap().clone();
    assert!(records.iter().all(|r| r.case_id == "case_0000"));

    let estimate = finished
        .pilot_sizing
        .expect("completed pilot run must return PilotSizingEstimate");
    assert_eq!(estimate.pilot_case_id, "case_0000");
    assert!(estimate.measured_wall_ms >= 1);
    assert_eq!(estimate.recommended_memory_gb, 40); // 32 * 1.25 rounded up
    assert!(is_valid_slurm_time_limit(&estimate.recommended_time_limit));
    assert_eq!(estimate.recommended_workers, 20);
    assert!(estimate.estimated_full_sweep_wall_s >= 1);

    handle.abort();
}

#[tokio::test]
async fn gpu_lane_violation_fails_shard_deterministically_without_cpu_retry() {
    let temp = tempfile::tempdir().unwrap();
    let harness = SharedTestHarness::new();
    harness.force_cpu_device.store(true, Ordering::SeqCst);

    let token = "worker_gpuv_token_0123456789abcdef01234567";
    let (url, handle) = spawn_fake_worker_server(0, token, harness.clone()).await;

    let driver = Arc::new(MockSlurmDriver::new(vec![(url, token.to_string())]));
    let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
        driver.clone(),
        PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
        fast_timings(),
    ));
    let orchestrator = Arc::new(StudyDagOrchestrator::new(pool_manager));

    let sweep = SweepLoopNode {
        id: "sweep_gpu_strict".to_string(),
        label: "GPU fail-closed test".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![build_bias_field_axis(1)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![make_primitive("relax", StudyPrimitiveStageKind::Relax)],
    };
    let scene = build_scene_with_sweep(sweep);

    // 1. Non-proxima partition with RequestedDevice::Gpu must fail closed before Slurm enqueue.
    let bad_partition_req = base_submit_request(1, Partition::ProximaCpu, RequestedDevice::Gpu);
    let err = orchestrator
        .submit_scene_sweep_direct(
            &scene,
            bad_partition_req,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
        )
        .await
        .expect_err("GPU request on proxima-cpu must fail closed");
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(err.code.as_deref(), Some("microlab_gpu_partition_required"));
    assert_eq!(driver.enqueue_count.load(Ordering::SeqCst), 0);

    // 2. Worker on proxima resolving device="cpu" MUST fail shard deterministically on attempt 1!
    let req = base_submit_request(1, Partition::Proxima, RequestedDevice::Gpu);
    let submitted = orchestrator
        .submit_scene_sweep_direct(
            &scene,
            req,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
        )
        .await
        .expect("submission on proxima should start");

    let finished = wait_for_terminal_run(&orchestrator, &submitted.pool_id).await;
    assert_eq!(finished.pool.status, PoolStatus::Failed);
    assert_eq!(finished.pool.failed_tasks, 1);
    assert_eq!(finished.pool.shards[0].status, ShardStatus::Failed);
    assert_eq!(
        finished.pool.shards[0].attempts, 1,
        "ExecutionLaneViolation must never retry"
    );
    let summary = finished.pool.shards[0]
        .error_summary
        .as_deref()
        .unwrap_or("");
    assert!(
        summary.contains("ExecutionLaneViolation"),
        "expected ExecutionLaneViolation in error_summary, got: {summary}"
    );
    assert_eq!(driver.cancelled_tasks.lock().unwrap().as_slice(), &[2001]);

    handle.abort();
}

#[tokio::test]
async fn selective_retry_reruns_only_failed_case_without_recomputing_completed_cases() {
    let temp = tempfile::tempdir().unwrap();
    let harness = SharedTestHarness::new();
    harness
        .fail_shard_ids_once
        .lock()
        .unwrap()
        .insert("case_0002::relax".to_string());

    let mut endpoints = Vec::new();
    let mut handles = Vec::new();
    for slot in 0..2 {
        let token = format!("worker_retry_token_{slot:02}_0123456789abcdef012345");
        let (url, handle) = spawn_fake_worker_server(slot, &token, harness.clone()).await;
        endpoints.push((url, token));
        handles.push(handle);
    }

    let driver = Arc::new(MockSlurmDriver::new(endpoints));
    let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
        driver.clone(),
        PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
        fast_timings(),
    ));
    let orchestrator = Arc::new(StudyDagOrchestrator::new(pool_manager));

    let sweep = SweepLoopNode {
        id: "sweep_retry_4".to_string(),
        label: "4-point independent sweep with selective retry".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![build_bias_field_axis(4)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![make_primitive("relax", StudyPrimitiveStageKind::Relax)],
    };
    let scene = build_scene_with_sweep(sweep);
    let req = base_submit_request(2, Partition::Proxima, RequestedDevice::Gpu);

    let first = orchestrator
        .submit_scene_sweep_direct(
            &scene,
            req,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
        )
        .await
        .expect("initial sweep should submit");

    let first_done = wait_for_terminal_run(&orchestrator, &first.pool_id).await;
    assert_eq!(first_done.pool.status, PoolStatus::Failed);
    assert_eq!(first_done.pool.completed_tasks, 3);
    assert_eq!(first_done.pool.failed_tasks, 1);

    // Clear execution log before selective retry so we can prove ONLY case_0002 runs!
    harness.records.lock().unwrap().clear();

    let retried = orchestrator
        .retry_run_direct(
            &first.pool_id,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
            RetryStudySweepCasesRequest::default(),
        )
        .await
        .expect("selective retry should submit");

    assert_eq!(retried.plan.total_dag_shards, 1);
    assert_eq!(retried.pool.total_tasks, 1);
    assert_eq!(retried.pool.shards[0].shard_id, "case_0002::relax");

    let retry_done = wait_for_terminal_run(&orchestrator, &retried.pool_id).await;
    assert_eq!(retry_done.pool.status, PoolStatus::Completed);
    assert_eq!(retry_done.pool.completed_tasks, 1);

    let retry_records = harness.records.lock().unwrap().clone();
    assert_eq!(retry_records.len(), 1);
    assert_eq!(retry_records[0].case_id, "case_0002");

    // All 4 cases' m_final.json artifacts are now present in the shared output directory!
    let out_dir = std::path::PathBuf::from(&first_done.pool.output_directory);
    for idx in 0..4 {
        let artifact = out_dir.join(format!("case_{idx:04}::relax")).join("m_final.json");
        assert!(
            fs::metadata(&artifact).is_ok(),
            "expected preserved/retried artifact at {}",
            artifact.display()
        );
    }

    for handle in handles {
        handle.abort();
    }
}

#[tokio::test]
async fn dag_cycle_is_rejected_and_dependency_failure_cascades_without_worker_deadlock() {
    let temp = tempfile::tempdir().unwrap();
    let harness = SharedTestHarness::new();
    harness
        .always_fail_shard_ids
        .lock()
        .unwrap()
        .insert("case_0000::relax".to_string());

    let mut endpoints = Vec::new();
    let mut handles = Vec::new();
    for slot in 0..3 {
        let token = format!("worker_casc_token_{slot:02}_0123456789abcdef0123456");
        let (url, handle) = spawn_fake_worker_server(slot, &token, harness.clone()).await;
        endpoints.push((url, token));
        handles.push(handle);
    }

    let driver = Arc::new(MockSlurmDriver::new(endpoints));
    let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
        driver.clone(),
        PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
        fast_timings(),
    ));

    // 1. Direct PoolManager DAG cycle must fail closed with 400 microlab_pool_dag_invalid.
    let cycle_err = pool_manager
        .create_pool_direct(
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
            CreatePoolRequest {
                name: "cycle-test".to_string(),
                project_id: 44,
                partition: Partition::Proxima,
                max_workers: 2,
                num_cpus: 4,
                memory_gb: 16,
                time_limit: "01:00:00".to_string(),
                requested_device: RequestedDevice::Gpu,
                failure_policy: FailurePolicy::ContinueIndependent,
                output_directory: None,
                shared_files: Vec::new(),
                tasks: vec![
                    PoolTaskSpec {
                        shard_id: "a".to_string(),
                        label: "A".to_string(),
                        script_source: "import fullmag as fm\n".to_string(),
                        input_files: Vec::new(),
                        parameters: None,
                        depends_on_shards: vec!["b".to_string()],
                        carry_artifacts_from: Vec::new(),
                    },
                    PoolTaskSpec {
                        shard_id: "b".to_string(),
                        label: "B".to_string(),
                        script_source: "import fullmag as fm\n".to_string(),
                        input_files: Vec::new(),
                        parameters: None,
                        depends_on_shards: vec!["a".to_string()],
                        carry_artifacts_from: Vec::new(),
                    },
                ],
            },
            None,
        )
        .await
        .expect_err("cyclic pool DAG must fail closed");
    assert_eq!(cycle_err.status, StatusCode::BAD_REQUEST);
    assert_eq!(cycle_err.code.as_deref(), Some("microlab_pool_dag_invalid"));

    // 2. When case_0000::relax fails in a 3-case pipelined DAG across 3 workers,
    //    all downstream shards fail deterministically and NO worker deadlocks!
    let orchestrator = Arc::new(StudyDagOrchestrator::new(pool_manager));
    let sweep = SweepLoopNode {
        id: "sweep_cascade_3".to_string(),
        label: "3-point cascade failure test".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![build_bias_field_axis(3)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::PipelinedContinuation {
            carry_ports: vec![PortCarryRule {
                from_stage_id: "relax".to_string(),
                from_port: "final_state".to_string(),
                to_stage_id: "relax".to_string(),
                to_port: "initial_state".to_string(),
            }],
            rollback_supervisor: None,
            sequential_prefix_until_stage_id: "relax".to_string(),
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![
            make_primitive("relax", StudyPrimitiveStageKind::Relax),
            make_primitive("eigen", StudyPrimitiveStageKind::Eigenmodes),
        ],
    };
    let scene = build_scene_with_sweep(sweep);
    let req = base_submit_request(3, Partition::Proxima, RequestedDevice::Gpu);
    let submitted = orchestrator
        .submit_scene_sweep_direct(
            &scene,
            req,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
        )
        .await
        .expect("cascade sweep should submit");

    let finished = wait_for_terminal_run(&orchestrator, &submitted.pool_id).await;
    assert_eq!(finished.pool.status, PoolStatus::Failed);
    assert_eq!(finished.pool.failed_tasks, 6);
    assert_eq!(finished.pool.queued_tasks, 0);

    for shard in &finished.pool.shards {
        assert_eq!(shard.status, ShardStatus::Failed);
        if shard.shard_id != "case_0000::relax" {
            let summary = shard.error_summary.as_deref().unwrap_or("");
            assert!(
                summary.contains("Upstream dependency shard"),
                "expected dependency cascade error on {}, got: {summary}",
                shard.shard_id
            );
        }
    }

    let mut enqueued = driver.enqueued_tasks.lock().unwrap().clone();
    let mut cancelled = driver.cancelled_tasks.lock().unwrap().clone();
    enqueued.sort_unstable();
    cancelled.sort_unstable();
    cancelled.dedup();
    assert_eq!(cancelled, enqueued);

    for handle in handles {
        handle.abort();
    }
}

#[tokio::test]
async fn pipelined_selective_retry_reuses_completed_relax_artifact_without_rerunning_relax() {
    let temp = tempfile::tempdir().unwrap();
    let harness = SharedTestHarness::new();
    // Fail ONLY case_0001::eigen on attempt 1 (after case_0001::relax already succeeded!).
    harness
        .fail_shard_ids_once
        .lock()
        .unwrap()
        .insert("case_0001::eigen".to_string());

    let mut endpoints = Vec::new();
    let mut handles = Vec::new();
    for slot in 0..2 {
        let token = format!("worker_pretry_token_{slot:02}_0123456789abcdef01234");
        let (url, handle) = spawn_fake_worker_server(slot, &token, harness.clone()).await;
        endpoints.push((url, token));
        handles.push(handle);
    }

    let driver = Arc::new(MockSlurmDriver::new(endpoints));
    let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
        driver.clone(),
        PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
        fast_timings(),
    ));
    let orchestrator = Arc::new(StudyDagOrchestrator::new(pool_manager));

    let sweep = SweepLoopNode {
        id: "sweep_pipe_retry".to_string(),
        label: "2-point pipelined retry test".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![build_bias_field_axis(2)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::PipelinedContinuation {
            carry_ports: vec![PortCarryRule {
                from_stage_id: "relax".to_string(),
                from_port: "final_state".to_string(),
                to_stage_id: "relax".to_string(),
                to_port: "initial_state".to_string(),
            }],
            rollback_supervisor: None,
            sequential_prefix_until_stage_id: "relax".to_string(),
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![
            make_primitive("relax", StudyPrimitiveStageKind::Relax),
            make_primitive("eigen", StudyPrimitiveStageKind::Eigenmodes),
        ],
    };
    let scene = build_scene_with_sweep(sweep);
    let req = base_submit_request(2, Partition::Proxima, RequestedDevice::Gpu);

    let first = orchestrator
        .submit_scene_sweep_direct(
            &scene,
            req,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
        )
        .await
        .expect("initial pipelined run should submit");
    let first_done = wait_for_terminal_run(&orchestrator, &first.pool_id).await;
    assert_eq!(first_done.pool.status, PoolStatus::Failed);
    assert_eq!(first_done.pool.completed_tasks, 3);
    assert_eq!(first_done.pool.failed_tasks, 1);

    let relax1_sha = harness
        .records
        .lock()
        .unwrap()
        .iter()
        .find(|r| r.shard_id == "case_0001::relax")
        .and_then(|r| r.produced_m_final_sha256.clone())
        .expect("case_0001::relax must have produced verified m_final.json");

    harness.records.lock().unwrap().clear();

    let retried = orchestrator
        .retry_run_direct(
            &first.pool_id,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
            RetryStudySweepCasesRequest::default(),
        )
        .await
        .expect("pipelined selective retry should submit");
    assert_eq!(retried.plan.total_dag_shards, 1);
    assert_eq!(retried.pool.shards[0].shard_id, "case_0001::eigen");

    let retry_done = wait_for_terminal_run(&orchestrator, &retried.pool_id).await;
    assert_eq!(retry_done.pool.status, PoolStatus::Completed);

    let retry_records = harness.records.lock().unwrap().clone();
    assert_eq!(retry_records.len(), 1);
    assert_eq!(retry_records[0].shard_id, "case_0001::eigen");
    assert_eq!(
        retry_records[0].received_files.get("m_equilibrium.json"),
        Some(&relax1_sha),
        "retried eigen shard must receive exact SHA-256 verified m_equilibrium.json from completed relax shard"
    );

    for handle in handles {
        handle.abort();
    }
}

#[tokio::test]
async fn geometry_and_mesh_sweep_rejects_pinned_shared_mesh_and_pool_rejects_invalid_deps() {
    let temp = tempfile::tempdir().unwrap();
    let driver = Arc::new(MockSlurmDriver::new(Vec::new()));
    let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
        driver,
        PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
        fast_timings(),
    ));

    // 1. GeometryAndMesh sweep rejects pinned shared_mesh_files fail-closed.
    let geom_gen = SweepAxisGenerator::Linspace {
        start_si: 50e-9,
        stop_si: 100e-9,
        count: 3,
    };
    let geom_vals = geom_gen.expand_values_si().unwrap();
    let sweep = SweepLoopNode {
        id: "sweep_geom".to_string(),
        label: "Disk radius sweep".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![SweepAxisSpec {
            name: "radius".to_string(),
            target_path: "geometry.disk.radius_m".to_string(),
            expression: None,
            generator: geom_gen,
            si_unit: "m".to_string(),
            display_unit: Some("nm".to_string()),
            values_si: geom_vals,
        }],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![make_primitive("relax", StudyPrimitiveStageKind::Relax)],
    };
    let scene = build_scene_with_sweep(sweep);
    let mut req = base_submit_request(3, Partition::Proxima, RequestedDevice::Gpu);
    let plan_ok = plan_study_sweep_dag(&scene, &req).expect("plan without shared mesh succeeds");
    assert_eq!(
        plan_ok.invalidation_scope,
        SweepInvalidationScope::GeometryAndMesh
    );
    assert!(!plan_ok.shared_mesh_pinned);

    req.shared_mesh_files.push(PoolInputFile {
        remote_name: "shared_mesh.msh".to_string(),
        local_path: None,
        content_utf8: Some("mesh".to_string()),
        content_base64: None,
        expected_sha256: None,
    });
    let err = plan_study_sweep_dag(&scene, &req)
        .expect_err("GeometryAndMesh sweep must reject pinned shared_mesh_files");
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        err.code.as_deref(),
        Some("microlab_study_sweep_shared_mesh_invalidated")
    );

    // 2. Unknown dependency & self-dependency in PoolManager fail closed with 400 microlab_pool_dag_invalid.
    for bad_dep in ["missing_shard", "s1"] {
        let err = pool_manager
            .create_pool_direct(
                TEST_OWNER_ID,
                TEST_USERNAME.to_string(),
                TEST_ACCESS_TOKEN.to_string(),
                CreatePoolRequest {
                    name: "invalid-dep".to_string(),
                    project_id: 44,
                    partition: Partition::Proxima,
                    max_workers: 1,
                    num_cpus: 4,
                    memory_gb: 16,
                    time_limit: "01:00:00".to_string(),
                    requested_device: RequestedDevice::Gpu,
                    failure_policy: FailurePolicy::ContinueIndependent,
                    output_directory: None,
                    shared_files: Vec::new(),
                    tasks: vec![PoolTaskSpec {
                        shard_id: "s1".to_string(),
                        label: "S1".to_string(),
                        script_source: "import fullmag as fm\n".to_string(),
                        input_files: Vec::new(),
                        parameters: None,
                        depends_on_shards: vec![bad_dep.to_string()],
                        carry_artifacts_from: Vec::new(),
                    }],
                },
                None,
            )
            .await
            .expect_err("unknown or self dependency must fail closed");
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert_eq!(err.code.as_deref(), Some("microlab_pool_dag_invalid"));
    }
}
