#[path = "microlab_study_dag_orchestrator/fmr_parallel.rs"]
mod fmr_parallel;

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
use fullmag_application::{
    propose_bisection_midpoints_1d, BisectionTriggerReason, ProposedBisectionPoint,
};
use fullmag_authoring::{
    AdaptiveBisectionPolicyIR, ModalFieldRetentionPolicy, PortCarryRule, PrimitiveStageNode,
    SceneDocument, StudyPipelineDocument, StudyPipelineNode, StudyPrimitiveStageKind,
    SweepAxisGenerator, SweepAxisSpec, SweepCombinator, SweepInitialStateSeed,
    SweepInvalidationScope, SweepLoopNode, SweepStatePolicy, STUDY_PIPELINE_VERSION_V3,
};
use fullmag_ir::{SwitchingBoundaryMarkerIR, TrackedParametricSummary1DIR};
use fullmag_api::microlab::{
    pools::{
        is_valid_slurm_time_limit, sha256_hex, CreatePoolRequest, FailurePolicy,
        MicroLabPoolDetail, PoolControlDriver, PoolFsPolicy, PoolInputFile, PoolManager,
        PoolOutputFile, PoolShardStatus, PoolStatus, PoolTaskSpec, PoolTimingConfig,
        RequestedDevice, ShardArtifactCarrySpec, ShardStatus, SubmissionError, WorkerGrant,
        SESSION_SCOPE_HEADER,
    },
    queue::Partition,
    study_dag_orchestrator::{
        compile_adaptive_refinement_tasks, compile_study_sweep_pool_request, estimate_pilot_sizing,
        materialize_shard_scene_document, plan_study_sweep_dag, RetryStudySweepCasesRequest,
        StudyDagOrchestrator, StudySweepDagPlanPreview, StudySweepDagRunResponse,
        SubmitStudySweepDagRequest, SweepStatePolicyKind,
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
    session_creates_per_worker: Mutex<HashMap<usize, usize>>,
    fail_shard_ids_once: Mutex<HashSet<String>>,
    always_fail_shard_ids: Mutex<HashSet<String>>,
    force_cpu_device: AtomicBool,
    return_null_command_resolved_execution: AtomicBool,
    return_fallback_used: AtomicBool,
    per_shard_delay_ms: AtomicU64,
    pipelined_barrier: Option<Arc<PipelinedOverlapBarrier>>,
    fmr: Option<Arc<fmr_parallel::Harness>>,
}

impl SharedTestHarness {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            records: Mutex::default(),
            shared_mesh_uploads_per_worker: Mutex::default(),
            session_creates_per_worker: Mutex::default(),
            fail_shard_ids_once: Mutex::default(),
            always_fail_shard_ids: Mutex::default(),
            force_cpu_device: AtomicBool::new(false),
            return_null_command_resolved_execution: AtomicBool::new(false),
            return_fallback_used: AtomicBool::new(false),
            per_shard_delay_ms: AtomicU64::new(0),
            pipelined_barrier: None,
            fmr: None,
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
    fmr_imported: Option<fmr_parallel::Imported>,
    fmr_output: Option<serde_json::Value>,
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
                    *st.harness
                        .session_creates_per_worker
                        .lock()
                        .unwrap()
                        .entry(st.worker_slot)
                        .or_insert(0) += 1;
                    let mut sess = st.session.lock().unwrap();
                    sess.device = body["device"].as_str().unwrap_or("cpu").to_owned();
                    sess.files.clear();
                    sess.shard_id.clear();
                    sess.case_id.clear();
                    sess.stage_id.clear();
                    sess.solve_failed = None;
                    sess.fmr_imported = None;
                    sess.fmr_output = None;
                    Ok::<_, StatusCode>((
                        StatusCode::CREATED,
                        [(SESSION_SCOPE_HEADER, "session=s1&epoch=1&request_scope_epoch=1")],
                        Json(json!({"session_id": "s1", "status": {
                            "portable_fem_relax_handoff_ready": true
                        }})),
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
                                    // Uploading new parameters does not evict the session CAS.
                                    sess.fmr_output = None;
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

                    let is_fmr = st.session.lock().unwrap().files
                        .get("fullmag_shard_parameters.json")
                        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
                        .is_some_and(|p| p["fmr_map"] == true);
                    if is_fmr {
                        fmr_parallel::execute(&st).await?;
                        return Ok(Json(json!({"accepted": true, "command_id": "cmd-1"})));
                    }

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
                        } else if stage_id.starts_with("relax")
                            || stage_id.starts_with("eq")
                            || stage_id.starts_with("run")
                        {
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
                    if let Some(fmr) = &st.harness.fmr {
                        if !fmr.interrupted_poll.swap(true, Ordering::SeqCst) {
                            return Err(StatusCode::BAD_GATEWAY);
                        }
                    }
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
                    let resolved_exec = if st
                        .harness
                        .return_null_command_resolved_execution
                        .load(Ordering::SeqCst)
                    {
                        serde_json::Value::Null
                    } else if st.harness.return_fallback_used.load(Ordering::SeqCst) {
                        json!({
                            "backend": "fem",
                            "device": resolved_dev,
                            "fallback_used": true,
                            "resolved_fallback": {"occurred": true, "reason": "forced_test_fallback"}
                        })
                    } else {
                        json!({"backend": "fem", "device": resolved_dev})
                    };
                    Ok(Json(json!({
                        "command_id": "cmd-1",
                        "status": "completed",
                        "requested_execution": {"backend": "fem", "device": dev},
                        "resolved_execution": resolved_exec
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
            )
            .delete(
                move |AxumState(st): AxumState<Arc<FakeWorkerServerState>>,
                      headers: HeaderMap,
                      Query(q): Query<HashMap<String, String>>| async move {
                    check_auth(&headers, &st.expected_bearer)?;
                    let path = q.get("path").cloned().unwrap_or_default();
                    let recursive = q
                        .get("recursive")
                        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");
                    let mut sess = st.session.lock().unwrap();
                    let existed_file = sess.files.remove(&path).is_some();
                    let mut was_dir = false;
                    if recursive {
                        let prefix = format!("{path}/");
                        let before = sess.files.len();
                        sess.files.retain(|k, _| !k.starts_with(&prefix));
                        if sess.files.len() != before {
                            was_dir = true;
                        }
                    }
                    if !existed_file && !was_dir {
                        return Err(StatusCode::NOT_FOUND);
                    }
                    Ok::<_, StatusCode>(Json(json!({
                        "deleted_rel_path": path,
                        "was_dir": was_dir,
                        "session_files_revision": 3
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
        ;
    let router = fmr_parallel::routes(router).with_state(state);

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
        _project_id: Option<u64>,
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
        local: false,
        fmr_mesh_nodes: None,
        fmr_max_band_size: None,
        scene_revision: 7,
        request_id: Uuid::new_v4(),
        project_id: 44,
        partition,
        requested_device,
        max_workers,
        num_cpus: 10,
        memory_gb: 24,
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
    let mesh_bytes = "$MeshFormat\n2.2 0 8\n$EndMeshFormat\n";
    let expected_mesh_sha = sha256_hex(mesh_bytes.as_bytes());
    let mut req = base_submit_request(20, Partition::Proxima, RequestedDevice::Gpu);
    req.shared_mesh_files.push(PoolInputFile {
        remote_name: "shared_mesh.msh".to_string(),
        local_path: None,
        content_utf8: Some(mesh_bytes.to_string()),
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

    // CRITICAL: EVERY SINGLE ONE of the 30 executed shards MUST actually observe
    // `shared_mesh.msh` with exact SHA-256 present in the warm worker session!
    for rec in &records {
        assert_eq!(
            rec.received_files.get("shared_mesh.msh"),
            Some(&expected_mesh_sha),
            "shard '{}' on worker {} was missing shared_mesh.msh in its warm session",
            rec.shard_id,
            rec.worker_slot
        );
    }

    // Shared mesh uploaded at most once per warm worker (<= 20 total, never 30!)
    // and warm worker sessions were reused without calling POST /v2/sessions per shard.
    let uploads = harness.shared_mesh_uploads_per_worker.lock().unwrap().clone();
    let total_mesh_uploads: usize = uploads.values().sum();
    assert!(
        total_mesh_uploads >= 1 && total_mesh_uploads <= 20,
        "expected shared_mesh.msh uploaded once per active worker (<=20), got {total_mesh_uploads}"
    );
    assert_eq!(
        uploads.len(),
        distinct_workers.len(),
        "each active worker must upload shared_mesh.msh once"
    );
    for (slot, count) in &uploads {
        assert_eq!(
            *count, 1,
            "warm worker slot {slot} uploaded shared_mesh.msh {count} times instead of 1"
        );
    }
    let session_creates = harness.session_creates_per_worker.lock().unwrap().clone();
    for (slot, count) in &session_creates {
        assert_eq!(
            *count, 1,
            "warm worker slot {slot} recreated session {count} times instead of reusing 1 warm session"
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
        session_creates_per_worker: Mutex::default(),
        fail_shard_ids_once: Mutex::default(),
        always_fail_shard_ids: Mutex::default(),
        force_cpu_device: AtomicBool::new(false),
        return_null_command_resolved_execution: AtomicBool::new(false),
        return_fallback_used: AtomicBool::new(false),
        per_shard_delay_ms: AtomicU64::new(0),
        pipelined_barrier: Some(barrier.clone()),
        fmr: None,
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
                num_cpus: 10,
                memory_gb: 24,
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
                    num_cpus: 10,
                    memory_gb: 24,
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

#[tokio::test]
async fn multi_stage_carry_ports_for_continuation_pipelined_and_independent() {
    // 1. Continuation([relax, eigen]) with carry_ports: relax -> relax
    //    MUST carry case_0000::relax -> case_0001::relax (NEVER case_0000::eigen!),
    //    and execute cleanly end-to-end across a warm worker.
    {
        let temp = tempfile::tempdir().unwrap();
        let harness = SharedTestHarness::new();
        let token = "worker_multicont_0123456789abcdef01234567";
        let (url, handle) = spawn_fake_worker_server(0, token, harness.clone()).await;
        let driver = Arc::new(MockSlurmDriver::new(vec![(url, token.to_string())]));
        let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
            driver,
            PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
            fast_timings(),
        ));
        let orchestrator = Arc::new(StudyDagOrchestrator::new(pool_manager));

        let sweep = SweepLoopNode {
            id: "cont_relax_eigen".to_string(),
            label: "Continuation relax + eigen".to_string(),
            enabled: true,
            notes: None,
            source: None,
            axes: vec![build_bias_field_axis(2)],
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
            children: vec![
                make_primitive("relax", StudyPrimitiveStageKind::Relax),
                make_primitive("eigen", StudyPrimitiveStageKind::Eigenmodes),
            ],
        };
        let scene = build_scene_with_sweep(sweep);
        let req = base_submit_request(4, Partition::Proxima, RequestedDevice::Gpu);
        let (_, pool_req) = compile_study_sweep_pool_request(&scene, &req).unwrap();
        let relax1 = pool_req
            .tasks
            .iter()
            .find(|t| t.shard_id == "case_0001::relax")
            .unwrap();
        assert_eq!(
            relax1.carry_artifacts_from,
            vec![ShardArtifactCarrySpec {
                source_shard_id: "case_0000::relax".to_string(),
                source_relative_path: "m_final.json".to_string(),
                target_remote_name: "m_seed.json".to_string(),
                required: true,
            }]
        );
        let eigen1 = pool_req
            .tasks
            .iter()
            .find(|t| t.shard_id == "case_0001::eigen")
            .unwrap();
        assert_eq!(
            eigen1.carry_artifacts_from,
            vec![ShardArtifactCarrySpec {
                source_shard_id: "case_0001::relax".to_string(),
                source_relative_path: "m_final.json".to_string(),
                target_remote_name: "m_equilibrium.json".to_string(),
                required: true,
            }]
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
            .unwrap();
        let done = wait_for_terminal_run(&orchestrator, &submitted.pool_id).await;
        assert_eq!(done.pool.status, PoolStatus::Completed);
        assert_eq!(done.pool.completed_tasks, 4);

        let records = harness.records.lock().unwrap().clone();
        let r0_sha = records
            .iter()
            .find(|r| r.shard_id == "case_0000::relax")
            .and_then(|r| r.produced_m_final_sha256.clone())
            .unwrap();
        let r1 = records
            .iter()
            .find(|r| r.shard_id == "case_0001::relax")
            .unwrap();
        assert_eq!(r1.received_files.get("m_seed.json"), Some(&r0_sha));
        handle.abort();
    }

    // 2. PipelinedContinuation([relax_1, relax_2, eigen]) with carry_ports: relax_2 -> relax_2
    {
        let sweep = SweepLoopNode {
            id: "pipe_r1_r2_eigen".to_string(),
            label: "Pipelined two-stage relax + eigen".to_string(),
            enabled: true,
            notes: None,
            source: None,
            axes: vec![build_bias_field_axis(2)],
            combinator: SweepCombinator::Product,
            state_policy: SweepStatePolicy::PipelinedContinuation {
                carry_ports: vec![PortCarryRule {
                    from_stage_id: "relax_2".to_string(),
                    from_port: "final_state".to_string(),
                    to_stage_id: "relax_2".to_string(),
                    to_port: "initial_state".to_string(),
                }],
                rollback_supervisor: None,
                sequential_prefix_until_stage_id: "relax_2".to_string(),
            },
            invalidation_scope: None,
            field_retention: ModalFieldRetentionPolicy::default(),
            adaptive_bisection: None,
            compute_routing: None,
            children: vec![
                make_primitive("relax_1", StudyPrimitiveStageKind::Relax),
                make_primitive("relax_2", StudyPrimitiveStageKind::Relax),
                make_primitive("eigen", StudyPrimitiveStageKind::Eigenmodes),
            ],
        };
        let scene = build_scene_with_sweep(sweep);
        let req = base_submit_request(4, Partition::Proxima, RequestedDevice::Gpu);
        let (preview, pool_req) = compile_study_sweep_pool_request(&scene, &req).unwrap();
        assert_eq!(preview.sequential_prefix_stage_ids, vec!["relax_1", "relax_2"]);

        let c1_r1 = pool_req
            .tasks
            .iter()
            .find(|t| t.shard_id == "case_0001::relax_1")
            .unwrap();
        assert!(
            c1_r1.carry_artifacts_from.is_empty(),
            "explicit carry_port targeting relax_2 must not inject m_seed.json into relax_1"
        );
        let c1_r2 = pool_req
            .tasks
            .iter()
            .find(|t| t.shard_id == "case_0001::relax_2")
            .unwrap();
        assert_eq!(
            c1_r2.carry_artifacts_from,
            vec![ShardArtifactCarrySpec {
                source_shard_id: "case_0000::relax_2".to_string(),
                source_relative_path: "m_final.json".to_string(),
                target_remote_name: "m_seed.json".to_string(),
                required: true,
            }]
        );
        for cid in ["case_0000", "case_0001"] {
            let eigen = pool_req
                .tasks
                .iter()
                .find(|t| t.shard_id == format!("{cid}::eigen"))
                .unwrap();
            assert_eq!(
                eigen.carry_artifacts_from,
                vec![ShardArtifactCarrySpec {
                    source_shard_id: format!("{cid}::relax_2"),
                    source_relative_path: "m_final.json".to_string(),
                    target_remote_name: "m_equilibrium.json".to_string(),
                    required: true,
                }]
            );
        }
    }

    // 3. Independent([relax, eigen, frequency_response]):
    //    BOTH eigen AND frequency_response carry m_equilibrium.json from relax (NEVER from eigen!).
    {
        let sweep = SweepLoopNode {
            id: "indep_relax_eigen_fmr".to_string(),
            label: "Independent relax + eigen + frequency_response".to_string(),
            enabled: true,
            notes: None,
            source: None,
            axes: vec![build_bias_field_axis(2)],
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
                make_primitive("fmr", StudyPrimitiveStageKind::FrequencyResponse),
            ],
        };
        let scene = build_scene_with_sweep(sweep);
        let req = base_submit_request(4, Partition::Proxima, RequestedDevice::Gpu);
        let (_, pool_req) = compile_study_sweep_pool_request(&scene, &req).unwrap();

        for cid in ["case_0000", "case_0001"] {
            let eigen = pool_req
                .tasks
                .iter()
                .find(|t| t.shard_id == format!("{cid}::eigen"))
                .unwrap();
            let fmr = pool_req
                .tasks
                .iter()
                .find(|t| t.shard_id == format!("{cid}::fmr"))
                .unwrap();
            let expected = vec![ShardArtifactCarrySpec {
                source_shard_id: format!("{cid}::relax"),
                source_relative_path: "m_final.json".to_string(),
                target_remote_name: "m_equilibrium.json".to_string(),
                required: true,
            }];
            assert_eq!(eigen.carry_artifacts_from, expected);
            assert_eq!(
                fmr.carry_artifacts_from, expected,
                "frequency_response must carry equilibrium from nearest preceding relax, not eigen"
            );
            assert!(fmr.depends_on_shards.contains(&format!("{cid}::relax")));
        }
    }
}

#[test]
fn materialize_shard_scene_document_evaluates_cartesian_and_spherical_set_field_and_preserves_scene()
{
    const MU_0: f64 = 4.0e-7 * std::f64::consts::PI;

    // Base scene with real object, material, magnetization asset, and host output_storage that must be cleared per shard.
    let base_scene: SceneDocument = serde_json::from_value(json!({
        "revision": 12,
        "objects": [{
            "id": "obj_disk",
            "name": "YIG Disk",
            "role": "magnet",
            "geometry": {
                "geometry_kind": "cylinder",
                "geometry_params": { "radius": 500e-9, "height": 20e-9 }
            },
            "material_ref": "mat_yig",
            "magnetization_ref": "mag_x"
        }],
        "materials": [{
            "id": "mat_yig",
            "name": "YIG",
            "properties": { "Ms": 140000.0, "Aex": 3.7e-12, "alpha": 0.001 }
        }],
        "magnetization_assets": [{
            "id": "mag_x",
            "name": "Uniform +X",
            "kind": "uniform",
            "value": [1.0, 0.0, 0.0]
        }],
        "study": {
            "backend": "fem",
            "requested_backend": "fem",
            "requested_device": "gpu",
            "solver": { "integrator": "rk4", "fixed_timestep": "1e-13" },
            "wait_for_solve": true,
            "interactive_session_requested": true,
            "output_storage": { "output_dir": "/host/private/out" }
        }
    }))
    .unwrap();

    // 1. Cartesian `set_field` (0.1 T = 79577.47154594767 A/m) + material damping axis + carried m_seed.json & m_equilibrium.json
    let h_0p1_t = 0.1_f64 / MU_0;
    let h_gen = SweepAxisGenerator::ExplicitList {
        values_si: vec![10_000.0, h_0p1_t],
    };
    let alpha_gen = SweepAxisGenerator::ExplicitList {
        values_si: vec![0.005],
    };
    let mut cart_set_field_payload = BTreeMap::new();
    cart_set_field_payload.insert(
        "h_ext_a_per_m_expr".to_string(),
        json!(["$sw.H_x", 0.002_f64 / MU_0, -0.0005_f64 / MU_0]),
    );
    let mut relax_payload = BTreeMap::new();
    relax_payload.insert("torque_tolerance".to_string(), json!(1e-4));
    let mut eigen_payload = BTreeMap::new();
    eigen_payload.insert("eigen_count".to_string(), json!(12));

    let cart_sweep = SweepLoopNode {
        id: "cart_sweep".to_string(),
        label: "Cartesian set_field + alpha".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![
            SweepAxisSpec {
                name: "H_x".to_string(),
                target_path: "interactions.zeeman.field_a_per_m[0]".to_string(),
                expression: None,
                generator: h_gen,
                si_unit: "A/m".to_string(),
                display_unit: Some("T".to_string()),
                values_si: vec![10_000.0, h_0p1_t],
            },
            SweepAxisSpec {
                name: "alpha".to_string(),
                target_path: "material.alpha".to_string(),
                expression: None,
                generator: alpha_gen,
                si_unit: "1".to_string(),
                display_unit: None,
                values_si: vec![0.005],
            },
        ],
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
            StudyPipelineNode::Primitive(PrimitiveStageNode {
                id: "set_field_cart".to_string(),
                label: "Set Field Cartesian".to_string(),
                enabled: true,
                notes: None,
                source: None,
                stage_kind: StudyPrimitiveStageKind::SetField,
                payload: cart_set_field_payload,
            }),
            StudyPipelineNode::Primitive(PrimitiveStageNode {
                id: "relax".to_string(),
                label: "Relax".to_string(),
                enabled: true,
                notes: None,
                source: None,
                stage_kind: StudyPrimitiveStageKind::Relax,
                payload: relax_payload,
            }),
            StudyPipelineNode::Primitive(PrimitiveStageNode {
                id: "eigen".to_string(),
                label: "Eigenmodes".to_string(),
                enabled: true,
                notes: None,
                source: None,
                stage_kind: StudyPrimitiveStageKind::Eigenmodes,
                payload: eigen_payload,
            }),
        ],
    };

    let mut cart_scene = base_scene.clone();
    cart_scene.study.study_pipeline = Some(StudyPipelineDocument {
        version: STUDY_PIPELINE_VERSION_V3.to_string(),
        nodes: vec![StudyPipelineNode::Sweep(cart_sweep)],
    });

    let req = base_submit_request(4, Partition::Proxima, RequestedDevice::Gpu);
    let (_, pool_req) = compile_study_sweep_pool_request(&cart_scene, &req).unwrap();

    // Check case_0001_0000::relax materialized SceneDocument and runnable bootstrap script.
    let relax_task = pool_req
        .tasks
        .iter()
        .find(|t| t.shard_id == "case_0001_0000::relax")
        .unwrap();
    assert!(
        relax_task
            .script_source
            .contains("render_scene_document_as_script"),
        "compiled shard script must render & exec fullmag_shard_scene.json into module globals"
    );
    assert!(
        !relax_task.script_source.contains("run_loaded_problem"),
        "compiled shard script must not reference nonexistent run_loaded_problem"
    );
    let scene_file = relax_task
        .input_files
        .iter()
        .find(|f| f.remote_name == "fullmag_shard_scene.json")
        .expect("fullmag_shard_scene.json must be staged per shard");
    let mat_relax: SceneDocument =
        serde_json::from_str(scene_file.content_utf8.as_deref().unwrap()).unwrap();
    assert_eq!(mat_relax.objects.len(), 1);
    assert_eq!(mat_relax.objects[0].id, "obj_disk");
    assert_eq!(mat_relax.materials[0].properties.ms, Some(140_000.0));
    assert_eq!(mat_relax.materials[0].properties.aex, Some(3.7e-12));
    assert_eq!(mat_relax.materials[0].properties.alpha, Some(0.005));
    // CRITICAL UNIT CHECK: SceneDocument.study.external_field MUST be in Tesla (0.1 T), NOT 79577 A/m!
    let ext_b = mat_relax
        .study
        .external_field
        .expect("external_field must be materialized in Tesla");
    for (got, want) in ext_b.iter().zip([0.1_f64, 0.002, -0.0005]) {
        assert!(
            (got - want).abs() < 1e-12,
            "external_field must be in Tesla: got {got}, expected {want}"
        );
    }
    assert_eq!(mat_relax.study.output_storage, None);
    assert_eq!(mat_relax.study.wait_for_solve, Some(false));
    // CRITICAL LOAD-STATE CHECK: m_seed.json MUST use declarative LoadState stage, NEVER study.initial_state!
    assert_eq!(
        mat_relax.study.initial_state, None,
        "study.initial_state must remain None so rendering does not eagerly open m_seed.json"
    );
    let nodes = &mat_relax.study.study_pipeline.as_ref().unwrap().nodes;
    assert_eq!(nodes.len(), 2);
    let StudyPipelineNode::Primitive(load_stage) = &nodes[0] else {
        panic!("expected prepended declarative LoadState stage");
    };
    assert_eq!(load_stage.stage_kind, StudyPrimitiveStageKind::LoadState);
    assert_eq!(load_stage.id, "relax_load_seed");
    assert_eq!(load_stage.payload.get("state_path"), Some(&json!("m_seed.json")));
    assert_eq!(load_stage.payload.get("format"), Some(&json!("json")));
    let StudyPipelineNode::Primitive(target_relax) = &nodes[1] else {
        panic!("expected target Relax stage");
    };
    assert_eq!(target_relax.id, "relax");

    // Check case_0001_0000::eigen binds m_equilibrium.json and preserves eigen_count=12!
    let eigen_task = pool_req
        .tasks
        .iter()
        .find(|t| t.shard_id == "case_0001_0000::eigen")
        .unwrap();
    let eigen_scene_file = eigen_task
        .input_files
        .iter()
        .find(|f| f.remote_name == "fullmag_shard_scene.json")
        .unwrap();
    let mat_eigen: SceneDocument =
        serde_json::from_str(eigen_scene_file.content_utf8.as_deref().unwrap()).unwrap();
    let StudyPipelineNode::Primitive(eigen_stage) =
        &mat_eigen.study.study_pipeline.as_ref().unwrap().nodes[0]
    else {
        panic!("expected isolated primitive eigen stage");
    };
    assert_eq!(eigen_stage.id, "eigen");
    assert_eq!(eigen_stage.payload.get("eigen_count"), Some(&json!(12)));
    assert_eq!(
        eigen_stage.payload.get("eigen_equilibrium_source"),
        Some(&json!("artifact"))
    );
    assert_eq!(
        eigen_stage.payload.get("eigen_equilibrium_artifact"),
        Some(&json!("m_equilibrium.json"))
    );

    // 2. Spherical `set_field` (`h_ext_spherical_si_expr`):
    //    H = 0.25 / mu_0 A/m (0.25 T), theta = pi/3, phi = pi/6 -> B_ext in Tesla!
    let b_mag_t = 0.25_f64;
    let h_mag = b_mag_t / MU_0;
    let theta = std::f64::consts::FRAC_PI_3;
    let phi = std::f64::consts::FRAC_PI_6;
    let mut sph_payload = BTreeMap::new();
    sph_payload.insert(
        "h_ext_spherical_si_expr".to_string(),
        json!({
            "magnitude_a_per_m": "$sw.H_mag",
            "theta_rad": "$sw.theta",
            "phi_rad": phi
        }),
    );
    let sph_sweep = SweepLoopNode {
        id: "sph_sweep".to_string(),
        label: "Spherical field sweep".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![
            SweepAxisSpec {
                name: "H_mag".to_string(),
                target_path: "interactions.zeeman.magnitude".to_string(),
                expression: None,
                generator: SweepAxisGenerator::ExplicitList {
                    values_si: vec![h_mag],
                },
                si_unit: "A/m".to_string(),
                display_unit: Some("T".to_string()),
                values_si: vec![h_mag],
            },
            SweepAxisSpec {
                name: "theta".to_string(),
                target_path: "interactions.zeeman.theta_rad".to_string(),
                expression: None,
                generator: SweepAxisGenerator::ExplicitList {
                    values_si: vec![theta],
                },
                si_unit: "rad".to_string(),
                display_unit: Some("deg".to_string()),
                values_si: vec![theta],
            },
        ],
        combinator: SweepCombinator::Zip,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![
            StudyPipelineNode::Primitive(PrimitiveStageNode {
                id: "set_field_sph".to_string(),
                label: "Set Field Spherical".to_string(),
                enabled: true,
                notes: None,
                source: None,
                stage_kind: StudyPrimitiveStageKind::SetField,
                payload: sph_payload,
            }),
            make_primitive("relax", StudyPrimitiveStageKind::Relax),
        ],
    };
    let dag = fullmag_plan::sweep_invalidation::expand_sweep_execution_dag(&sph_sweep).unwrap();
    let mat_sph = materialize_shard_scene_document(
        &base_scene,
        &sph_sweep,
        &dag.cases[0],
        &dag.dag_nodes[0],
        &[],
    )
    .expect("spherical set_field materialization must succeed");
    let field = mat_sph
        .study
        .external_field
        .expect("spherical external_field must be materialized in Tesla");
    let expected = [
        b_mag_t * theta.sin() * phi.cos(),
        b_mag_t * theta.sin() * phi.sin(),
        b_mag_t * theta.cos(),
    ];
    for i in 0..3 {
        assert!(
            (field[i] - expected[i]).abs() < 1e-12,
            "component {i}: got {} T, expected {} T",
            field[i],
            expected[i]
        );
    }
    assert_eq!(mat_sph.objects[0].id, "obj_disk");
    assert_eq!(mat_sph.materials[0].id, "mat_yig");

    // 3. Canonical stage mutations (`eigen.k_vector[0]` -> `eigen_k_vector`, `frequency_hz` ->
    //    `frequency_values_hz`) and fail-closed rejection on unsupported stage target_path!
    let k_sweep = SweepLoopNode {
        id: "k_sweep".to_string(),
        label: "Canonical k + frequency sweep".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![
            SweepAxisSpec {
                name: "k_x".to_string(),
                target_path: "eigen.k_vector[0]".to_string(),
                expression: None,
                generator: SweepAxisGenerator::ExplicitList {
                    values_si: vec![1.5e7],
                },
                si_unit: "rad/m".to_string(),
                display_unit: None,
                values_si: vec![1.5e7],
            },
            SweepAxisSpec {
                name: "f_hz".to_string(),
                target_path: "frequency_hz".to_string(),
                expression: None,
                generator: SweepAxisGenerator::ExplicitList {
                    values_si: vec![9.5e9],
                },
                si_unit: "Hz".to_string(),
                display_unit: Some("GHz".to_string()),
                values_si: vec![9.5e9],
            },
        ],
        combinator: SweepCombinator::Zip,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![
            make_primitive("eigen", StudyPrimitiveStageKind::Eigenmodes),
            make_primitive("fmr", StudyPrimitiveStageKind::FrequencyResponse),
        ],
    };
    let k_dag = fullmag_plan::sweep_invalidation::expand_sweep_execution_dag(&k_sweep).unwrap();
    let mat_k_eigen = materialize_shard_scene_document(
        &base_scene,
        &k_sweep,
        &k_dag.cases[0],
        &k_dag.dag_nodes[0],
        &[],
    )
    .unwrap();
    let StudyPipelineNode::Primitive(st_eigen) =
        &mat_k_eigen.study.study_pipeline.as_ref().unwrap().nodes[0]
    else {
        panic!("expected eigen primitive");
    };
    assert_eq!(
        st_eigen.payload.get("eigen_k_vector"),
        Some(&json!([1.5e7, 0.0, 0.0]))
    );
    assert_eq!(
        st_eigen.payload.get("eigen_target_frequency"),
        Some(&json!(9.5e9))
    );
    let mat_k_fmr = materialize_shard_scene_document(
        &base_scene,
        &k_sweep,
        &k_dag.cases[0],
        &k_dag.dag_nodes[1],
        &[],
    )
    .unwrap();
    let StudyPipelineNode::Primitive(st_fmr) =
        &mat_k_fmr.study.study_pipeline.as_ref().unwrap().nodes[0]
    else {
        panic!("expected fmr primitive");
    };
    assert_eq!(
        st_fmr.payload.get("frequency_k_vector"),
        Some(&json!([1.5e7, 0.0, 0.0]))
    );
    assert_eq!(
        st_fmr.payload.get("frequency_values_hz"),
        Some(&json!([9.5e9]))
    );

    // Unsupported stage target_path (`k_sampling.unknown_knob` without component selector) fails closed!
    let bad_k_sweep = SweepLoopNode {
        id: "bad_k_sweep".to_string(),
        label: "Unsupported k_sampling target".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![SweepAxisSpec {
            name: "k_bad".to_string(),
            target_path: "k_sampling.unsupported_knob".to_string(),
            expression: None,
            generator: SweepAxisGenerator::ExplicitList {
                values_si: vec![1.0],
            },
            si_unit: "rad/m".to_string(),
            display_unit: None,
            values_si: vec![1.0],
        }],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![make_primitive("eigen", StudyPrimitiveStageKind::Eigenmodes)],
    };
    let bad_dag = fullmag_plan::sweep_invalidation::expand_sweep_execution_dag(&bad_k_sweep).unwrap();
    let err = materialize_shard_scene_document(
        &base_scene,
        &bad_k_sweep,
        &bad_dag.cases[0],
        &bad_dag.dag_nodes[0],
        &[],
    )
    .expect_err("unsupported stage target_path must fail closed instead of injecting raw keys");
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
}

#[test]
fn compiled_shards_load_cleanly_through_live_python_load_problem_from_script() {
    use std::path::Path;
    use std::process::Command;

    const MU_0: f64 = 4.0e-7 * std::f64::consts::PI;

    let py_src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/fullmag-py/src")
        .canonicalize()
        .expect("packages/fullmag-py/src must exist");

    // Verify python3 is available in this test environment.
    let probe = Command::new("python3")
        .env("PYTHONPATH", &py_src)
        .args(["-c", "import fullmag"])
        .output()
        .expect("python3 must be runnable in container test environment");
    assert!(
        probe.status.success(),
        "python3 fullmag import failed: {}",
        String::from_utf8_lossy(&probe.stderr)
    );

    let base_scene: SceneDocument = serde_json::from_value(json!({
        "revision": 15,
        "objects": [{
            "id": "obj_disk",
            "name": "YIG Disk",
            "role": "magnet",
            "geometry": {
                "geometry_kind": "cylinder",
                "geometry_params": { "radius": 500e-9, "height": 20e-9 }
            },
            "material_ref": "mat_yig",
            "magnetization_ref": "mag_x"
        }],
        "materials": [{
            "id": "mat_yig",
            "name": "YIG",
            "properties": { "Ms": 140000.0, "Aex": 3.7e-12, "alpha": 0.005 }
        }],
        "magnetization_assets": [{
            "id": "mag_x",
            "name": "Uniform +X",
            "kind": "uniform",
            "value": [1.0, 0.0, 0.0]
        }],
        "study": {
            "backend": "fem",
            "requested_backend": "fem",
            "requested_device": "gpu",
            "solver": { "integrator": "rk4", "fixed_timestep": "1e-13" },
            "wait_for_solve": true,
            "interactive_session_requested": true
        }
    }))
    .unwrap();

    let h_0p1_t = 0.1_f64 / MU_0;
    let mut set_field_payload = BTreeMap::new();
    set_field_payload.insert(
        "h_ext_a_per_m_expr".to_string(),
        json!(["$sw.H_x", 0.002_f64 / MU_0, 0.0]),
    );
    let mut relax_payload = BTreeMap::new();
    relax_payload.insert("torque_tolerance".to_string(), json!(1e-4));
    let mut eigen_payload = BTreeMap::new();
    eigen_payload.insert("eigen_count".to_string(), json!(12));

    let make_sweep_scene = |policy: SweepStatePolicy, include_eigen: bool| {
        let mut children = vec![
            StudyPipelineNode::Primitive(PrimitiveStageNode {
                id: "set_field".to_string(),
                label: "Set Field".to_string(),
                enabled: true,
                notes: None,
                source: None,
                stage_kind: StudyPrimitiveStageKind::SetField,
                payload: set_field_payload.clone(),
            }),
            StudyPipelineNode::Primitive(PrimitiveStageNode {
                id: "relax".to_string(),
                label: "Relax".to_string(),
                enabled: true,
                notes: None,
                source: None,
                stage_kind: StudyPrimitiveStageKind::Relax,
                payload: relax_payload.clone(),
            }),
        ];
        if include_eigen {
            children.push(StudyPipelineNode::Primitive(PrimitiveStageNode {
                id: "eigen".to_string(),
                label: "Eigenmodes".to_string(),
                enabled: true,
                notes: None,
                source: None,
                stage_kind: StudyPrimitiveStageKind::Eigenmodes,
                payload: eigen_payload.clone(),
            }));
        }
        let sweep = SweepLoopNode {
            id: "py_e2e_sweep".to_string(),
            label: "Python E2E Sweep".to_string(),
            enabled: true,
            notes: None,
            source: None,
            axes: vec![SweepAxisSpec {
                name: "H_x".to_string(),
                target_path: "interactions.zeeman.field_a_per_m[0]".to_string(),
                expression: None,
                generator: SweepAxisGenerator::ExplicitList {
                    values_si: vec![0.05_f64 / MU_0, h_0p1_t],
                },
                si_unit: "A/m".to_string(),
                display_unit: Some("T".to_string()),
                values_si: vec![0.05_f64 / MU_0, h_0p1_t],
            }],
            combinator: SweepCombinator::Product,
            state_policy: policy,
            invalidation_scope: None,
            field_retention: ModalFieldRetentionPolicy::default(),
            adaptive_bisection: None,
            compute_routing: None,
            children,
        };
        let mut scene = base_scene.clone();
        scene.study.study_pipeline = Some(StudyPipelineDocument {
            version: STUDY_PIPELINE_VERSION_V3.to_string(),
            nodes: vec![StudyPipelineNode::Sweep(sweep)],
        });
        scene
    };

    let req = base_submit_request(2, Partition::Proxima, RequestedDevice::Gpu);

    // Compile all 3 target shards directly via compile_study_sweep_pool_request:
    // (1) Independent shard with set_field = 0.1 T
    let indep_scene = make_sweep_scene(
        SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        false,
    );
    let (_, indep_pool) = compile_study_sweep_pool_request(&indep_scene, &req).unwrap();
    let indep_task = indep_pool
        .tasks
        .iter()
        .find(|t| t.shard_id == "case_0001::relax")
        .unwrap();

    // (2) Continuation shard carrying m_seed.json (m_seed.json does NOT exist on disk yet!)
    let cont_scene = make_sweep_scene(
        SweepStatePolicy::Continuation {
            carry_ports: vec![PortCarryRule {
                from_stage_id: "relax".to_string(),
                from_port: "final_state".to_string(),
                to_stage_id: "relax".to_string(),
                to_port: "initial_state".to_string(),
            }],
            rollback_supervisor: None,
        },
        false,
    );
    let (_, cont_pool) = compile_study_sweep_pool_request(&cont_scene, &req).unwrap();
    let cont_task = cont_pool
        .tasks
        .iter()
        .find(|t| t.shard_id == "case_0001::relax")
        .unwrap();

    // (3) PipelinedContinuation Eigenmodes shard carrying m_equilibrium.json
    let pipe_scene = make_sweep_scene(
        SweepStatePolicy::PipelinedContinuation {
            carry_ports: vec![PortCarryRule {
                from_stage_id: "relax".to_string(),
                from_port: "final_state".to_string(),
                to_stage_id: "relax".to_string(),
                to_port: "initial_state".to_string(),
            }],
            rollback_supervisor: None,
            sequential_prefix_until_stage_id: "relax".to_string(),
        },
        true,
    );
    let (_, pipe_pool) = compile_study_sweep_pool_request(&pipe_scene, &req).unwrap();
    let pipe_eigen_task = pipe_pool
        .tasks
        .iter()
        .find(|t| t.shard_id == "case_0001::eigen")
        .unwrap();

    let stage_and_run_python = |label: &str, task: &PoolTaskSpec| -> serde_json::Value {
        let dir = tempfile::tempdir().unwrap();
        let shard_py_path = dir.path().join("shard.py");
        fs::write(&shard_py_path, &task.script_source).unwrap();
        for inp in &task.input_files {
            if let Some(ref content) = inp.content_utf8 {
                fs::write(dir.path().join(&inp.remote_name), content).unwrap();
            }
        }
        if let Some(ref params) = task.parameters {
            fs::write(
                dir.path().join("fullmag_shard_parameters.json"),
                serde_json::to_vec_pretty(params).unwrap(),
            )
            .unwrap();
        }
        let verifier = r#"
import json, sys
from pathlib import Path
from fullmag.runtime.loader import load_problem_from_script

loaded = load_problem_from_script(Path(sys.argv[1]))
ir = loaded.problem.to_ir()
zeeman = [t["B"] for t in ir.get("energy_terms", []) if isinstance(t, dict) and t.get("kind") == "zeeman"]
stages = []
for s in loaded.stages:
    study_obj = getattr(s.problem, "study", None)
    stages.append({
        "stage_id": s.stage_id,
        "entrypoint_kind": s.entrypoint_kind,
        "action": s.action,
        "study_type": type(study_obj).__name__ if study_obj is not None else None,
        "equilibrium_source": getattr(study_obj, "equilibrium_source", None),
        "equilibrium_artifact": getattr(study_obj, "equilibrium_artifact", None),
        "count": getattr(study_obj, "count", None),
    })
print(json.dumps({"zeeman": zeeman, "stages": stages}))
"#;
        let out = Command::new("python3")
            .env("PYTHONPATH", &py_src)
            .args(["-c", verifier, shard_py_path.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "Python load_problem_from_script failed for {label}:\nSTDOUT:\n{}\nSTDERR:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("valid JSON from Python verifier")
    };

    // Assert (1): Independent shard with set_field = 0.1 T -> loaded Zeeman B == [0.1, 0.002, 0.0] T!
    let r1 = stage_and_run_python("independent_0p1T", indep_task);
    let b1 = r1["zeeman"][0].as_array().expect("zeeman B vector");
    assert!((b1[0].as_f64().unwrap() - 0.1).abs() < 1e-12, "got {b1:?}");
    assert!((b1[1].as_f64().unwrap() - 0.002).abs() < 1e-12, "got {b1:?}");
    assert!(b1[2].as_f64().unwrap().abs() < 1e-12, "got {b1:?}");
    assert_eq!(r1["stages"].as_array().unwrap().len(), 1);
    assert_eq!(r1["stages"][0]["stage_id"], "relax");

    // Assert (2): Continuation shard with m_seed.json -> zero FileNotFoundError & declarative load_state stage!
    let r2 = stage_and_run_python("continuation_load_seed", cont_task);
    let s2 = r2["stages"].as_array().unwrap();
    assert_eq!(s2.len(), 2);
    assert_eq!(s2[0]["stage_id"], "relax_load_seed");
    assert_eq!(s2[0]["action"]["kind"], "load_state");
    assert_eq!(s2[0]["action"]["state_path"], "m_seed.json");
    assert_eq!(s2[0]["action"]["format"], "json");
    assert_eq!(s2[1]["stage_id"], "relax");

    // Assert (3): PipelinedContinuation Eigenmodes shard with m_equilibrium.json!
    let r3 = stage_and_run_python("pipelined_eigen_artifact", pipe_eigen_task);
    let s3 = r3["stages"].as_array().unwrap();
    assert_eq!(s3.len(), 1);
    assert_eq!(s3[0]["stage_id"], "eigen");
    assert_eq!(s3[0]["study_type"], "Eigenmodes");
    assert_eq!(s3[0]["equilibrium_source"], "artifact");
    assert_eq!(s3[0]["equilibrium_artifact"], "m_equilibrium.json");
    assert_eq!(s3[0]["count"], 12);
}

#[tokio::test]
async fn gpu_null_resolved_execution_and_fallback_used_fail_closed_and_retire_worker() {
    for mode in ["null_resolved_execution", "fallback_used"] {
        let temp = tempfile::tempdir().unwrap();
        let harness = SharedTestHarness::new();
        if mode == "null_resolved_execution" {
            harness
                .return_null_command_resolved_execution
                .store(true, Ordering::SeqCst);
        } else {
            harness.return_fallback_used.store(true, Ordering::SeqCst);
        }

        let token = "worker_gpunull_0123456789abcdef012345678";
        let (url, handle) = spawn_fake_worker_server(0, token, harness.clone()).await;
        let driver = Arc::new(MockSlurmDriver::new(vec![(url, token.to_string())]));
        let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
            driver.clone(),
            PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
            fast_timings(),
        ));
        let orchestrator = Arc::new(StudyDagOrchestrator::new(pool_manager));

        let sweep = SweepLoopNode {
            id: format!("sweep_gpu_{mode}"),
            label: "2-case GPU provenance strict test".to_string(),
            enabled: true,
            notes: None,
            source: None,
            axes: vec![build_bias_field_axis(2)],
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
            .unwrap();

        let finished = wait_for_terminal_run(&orchestrator, &submitted.pool_id).await;
        assert_eq!(finished.pool.status, PoolStatus::Failed, "mode={mode}");
        assert_eq!(finished.pool.failed_tasks, 2, "mode={mode}");
        assert_eq!(
            finished.pool.shards[0].attempts, 1,
            "mode={mode}: ExecutionLaneViolation must never retry"
        );
        assert!(
            finished.pool.shards[0]
                .error_summary
                .as_deref()
                .unwrap_or("")
                .contains("ExecutionLaneViolation"),
            "mode={mode}: expected ExecutionLaneViolation, got {:?}",
            finished.pool.shards[0].error_summary
        );
        // Because worker_unusable=true retired the broken worker after shard 0,
        // the worker MUST NOT have executed shard 1!
        assert_eq!(
            harness.records.lock().unwrap().len(),
            1,
            "mode={mode}: retired worker must not claim a second shard after ExecutionLaneViolation"
        );
        assert_eq!(finished.pool.shards[1].attempts, 0, "mode={mode}");
        assert_eq!(driver.cancelled_tasks.lock().unwrap().as_slice(), &[2001]);

        handle.abort();
    }
}

#[tokio::test]
async fn nested_independent_over_continuation_enforces_parallel_override_and_retry_parallelism_cap() {
    let temp = tempfile::tempdir().unwrap();
    let harness = SharedTestHarness::new();
    // Fail the last case of 2 independent chains so retry has 4 shards across 2 chains,
    // plus let's fail 2 cases in each of 2 chains (4 cases total) while dag_effective_max_parallelism == 2!
    {
        let mut fail_once = harness.fail_shard_ids_once.lock().unwrap();
        fail_once.insert("case_0000_0001::relax".to_string());
        fail_once.insert("case_0001_0001::relax".to_string());
    }

    let mut endpoints = Vec::new();
    let mut handles = Vec::new();
    for slot in 0..4 {
        let token = format!("worker_nested_{slot:02}_0123456789abcdef012345");
        let (url, handle) = spawn_fake_worker_server(slot, &token, harness.clone()).await;
        endpoints.push((url, token));
        handles.push(handle);
    }

    let driver = Arc::new(MockSlurmDriver::new(endpoints));
    let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
        driver,
        PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
        fast_timings(),
    ));
    let orchestrator = Arc::new(StudyDagOrchestrator::new(pool_manager));

    // Outer Independent (2 temperatures) wrapping inner Continuation (3 fields each) -> 6 cases,
    // dag.effective_max_parallelism == 2!
    let inner_cont = SweepLoopNode {
        id: "inner_field_cont".to_string(),
        label: "Inner field continuation".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![build_bias_field_axis(3)],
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
    let outer_indep = SweepLoopNode {
        id: "outer_temp_indep".to_string(),
        label: "Outer independent temperature".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![SweepAxisSpec {
            name: "T_k".to_string(),
            target_path: "temperature_k".to_string(),
            expression: None,
            generator: SweepAxisGenerator::ExplicitList {
                values_si: vec![100.0, 300.0],
            },
            si_unit: "K".to_string(),
            display_unit: None,
            values_si: vec![100.0, 300.0],
        }],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![StudyPipelineNode::Sweep(inner_cont)],
    };
    let scene = build_scene_with_sweep(outer_indep);

    // 1. Recursive parallel_override=true MUST be rejected even though outer loop is Independent!
    let mut bad_override = base_submit_request(10, Partition::Proxima, RequestedDevice::Gpu);
    bad_override.parallel_override = Some(true);
    let err = plan_study_sweep_dag(&scene, &bad_override)
        .expect_err("recursive parallel_override=true over nested Continuation must fail closed");
    assert_eq!(err.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        err.code.as_deref(),
        Some("sweep_continuation_parallel_override_forbidden")
    );

    // 2. Normal submission clamps workers to dag_effective_max_parallelism == 2.
    let req = base_submit_request(10, Partition::Proxima, RequestedDevice::Gpu);
    let submitted = orchestrator
        .submit_scene_sweep_direct(
            &scene,
            req,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
        )
        .await
        .unwrap();
    assert_eq!(submitted.plan.total_cases, 6);
    assert_eq!(submitted.plan.dag_effective_max_parallelism, 2);
    assert_eq!(submitted.plan.effective_max_workers, 2);

    let done = wait_for_terminal_run(&orchestrator, &submitted.pool_id).await;
    // case_0000_0000 & case_0001_0000 completed; 0001 failed and cascaded to 0002 -> 4 failed shards!
    assert_eq!(done.pool.status, PoolStatus::Failed);
    assert_eq!(done.pool.completed_tasks, 2);
    assert_eq!(done.pool.failed_tasks, 4);

    // 3. Retry the 4 failed cases with max_workers=10 -> MUST stay clamped to dag_effective_max_parallelism=2!
    let retried = orchestrator
        .retry_run_direct(
            &submitted.pool_id,
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
            RetryStudySweepCasesRequest {
                case_ids: None,
                memory_gb: None,
                time_limit: None,
                max_workers: Some(10),
            },
        )
        .await
        .unwrap();
    assert_eq!(retried.plan.total_dag_shards, 4);
    assert_eq!(
        retried.plan.effective_max_workers, 2,
        "retry must preserve dag_effective_max_parallelism=2 for nested Independent-over-Continuation"
    );
    let retry_done = wait_for_terminal_run(&orchestrator, &retried.pool_id).await;
    assert_eq!(retry_done.pool.status, PoolStatus::Completed);
    assert_eq!(retry_done.pool.completed_tasks, 4);

    for handle in handles {
        handle.abort();
    }
}

#[test]
fn plan_and_runs_share_unified_validation_and_deny_unknown_fields() {
    // 1. deny_unknown_fields on SubmitStudySweepDagRequest & RetryStudySweepCasesRequest
    let bad_submit = serde_json::from_value::<SubmitStudySweepDagRequest>(json!({
        "session_id": "s1",
        "scene_revision": 1,
        "request_id": Uuid::new_v4(),
        "project_id": 44,
        "partition": "proxima",
        "requested_device": "gpu",
        "max_workers": 2,
        "num_cpus": 4,
        "memory_gb": 16,
        "time_limit": "01:00:00",
        "bogus_key": 123
    }));
    assert!(bad_submit.is_err());

    let bad_retry = serde_json::from_value::<RetryStudySweepCasesRequest>(json!({
        "case_ids": ["case_0000"],
        "unknown_override": true
    }));
    assert!(bad_retry.is_err());

    // 2. Simultaneous pilot_only=true + retry_case_ids fails in /plan
    let cont_sweep = SweepLoopNode {
        id: "cont_val".to_string(),
        label: "Continuation validation".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![build_bias_field_axis(3)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Continuation {
            carry_ports: vec![],
            rollback_supervisor: None,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![make_primitive("relax", StudyPrimitiveStageKind::Relax)],
    };
    let scene = build_scene_with_sweep(cont_sweep);

    let mut both_req = base_submit_request(2, Partition::Proxima, RequestedDevice::Gpu);
    both_req.pilot_only = true;
    both_req.retry_case_ids = Some(vec!["case_0000".to_string()]);
    let err_both = plan_study_sweep_dag(&scene, &both_req)
        .expect_err("pilot_only + retry_case_ids must fail in /plan");
    assert_eq!(err_both.status, StatusCode::BAD_REQUEST);

    // 3. Direct retry_case_ids missing upstream Continuation predecessor fails in /plan
    let mut missing_pred_req = base_submit_request(2, Partition::Proxima, RequestedDevice::Gpu);
    missing_pred_req.retry_case_ids = Some(vec!["case_0002".to_string()]);
    let err_pred = plan_study_sweep_dag(&scene, &missing_pred_req)
        .expect_err("retry_case_ids missing upstream predecessor must fail in /plan");
    assert_eq!(err_pred.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        err_pred.code.as_deref(),
        Some("microlab_study_sweep_missing_upstream_case")
    );

    // 4. DAG exceeding MAX_POOL_TASKS (1000) fails in /plan
    let huge_sweep = SweepLoopNode {
        id: "huge_sweep".to_string(),
        label: "1001-shard sweep".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![build_bias_field_axis(501)],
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
    let huge_scene = build_scene_with_sweep(huge_sweep);
    let huge_req = base_submit_request(4, Partition::Proxima, RequestedDevice::Gpu);
    let err_huge = plan_study_sweep_dag(&huge_scene, &huge_req)
        .expect_err("1002-shard DAG must fail in /plan against MAX_POOL_TASKS");
    assert_eq!(err_huge.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn stop_on_first_error_cancels_remaining_dag_shards_with_timestamps() {
    let temp = tempfile::tempdir().unwrap();
    let harness = SharedTestHarness::new();
    harness
        .always_fail_shard_ids
        .lock()
        .unwrap()
        .insert("s1".to_string());

    let token = "worker_sofe_0123456789abcdef0123456789ab";
    let (url, handle) = spawn_fake_worker_server(0, token, harness.clone()).await;
    let driver = Arc::new(MockSlurmDriver::new(vec![(url, token.to_string())]));
    let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
        driver,
        PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
        fast_timings(),
    ));

    let created = pool_manager
        .create_pool_direct(
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
            CreatePoolRequest {
                name: "stop-on-first-error-dag".to_string(),
                project_id: 44,
                partition: Partition::Proxima,
                max_workers: 1,
                num_cpus: 10,
                memory_gb: 24,
                time_limit: "01:00:00".to_string(),
                requested_device: RequestedDevice::Gpu,
                failure_policy: FailurePolicy::StopOnFirstError,
                output_directory: None,
                shared_files: Vec::new(),
                tasks: vec![
                    PoolTaskSpec {
                        shard_id: "s1".to_string(),
                        label: "S1".to_string(),
                        script_source: "import fullmag as fm\n".to_string(),
                        input_files: Vec::new(),
                        parameters: Some(json!({"shard_id": "s1", "case_id": "c0", "stage_id": "relax"})),
                        depends_on_shards: Vec::new(),
                        carry_artifacts_from: Vec::new(),
                    },
                    PoolTaskSpec {
                        shard_id: "s2".to_string(),
                        label: "S2 (dependent)".to_string(),
                        script_source: "import fullmag as fm\n".to_string(),
                        input_files: Vec::new(),
                        parameters: Some(json!({"shard_id": "s2", "case_id": "c1", "stage_id": "relax"})),
                        depends_on_shards: vec!["s1".to_string()],
                        carry_artifacts_from: Vec::new(),
                    },
                    PoolTaskSpec {
                        shard_id: "s3".to_string(),
                        label: "S3 (independent queued)".to_string(),
                        script_source: "import fullmag as fm\n".to_string(),
                        input_files: Vec::new(),
                        parameters: Some(json!({"shard_id": "s3", "case_id": "c2", "stage_id": "relax"})),
                        depends_on_shards: Vec::new(),
                        carry_artifacts_from: Vec::new(),
                    },
                ],
            },
            None,
        )
        .await
        .unwrap();

    let finished = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let d = pool_manager
                .get_pool_direct(&created.pool_id, TEST_OWNER_ID)
                .unwrap();
            if d.status.is_terminal() {
                return d;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    assert_eq!(finished.status, PoolStatus::Failed);
    assert_eq!(finished.shards[0].status, ShardStatus::Failed);
    for other in &finished.shards[1..] {
        assert_eq!(other.status, ShardStatus::Cancelled);
        assert!(
            other.ended_at_ms.is_some(),
            "StopOnFirstError cancelled shard '{}' must record ended_at_ms",
            other.shard_id
        );
        assert_eq!(other.elapsed_ms, Some(0));
    }

    handle.abort();
}

#[test]
fn pilot_sizing_reads_nested_peak_memory_and_enforces_pipelined_prefix_floor() {
    let plan = StudySweepDagPlanPreview {
        sweep_node_id: "pipe_pilot".to_string(),
        total_cases: 20,
        effective_max_workers: 1,
        requested_max_workers: 16,
        dag_effective_max_parallelism: 10,
        shared_mesh_pinned: true,
        invalidation_scope: SweepInvalidationScope::EquilibriumFixedMesh,
        state_policy: SweepStatePolicyKind::PipelinedContinuation,
        clamping_reason: Some("pilot_only_single_case".to_string()),
        stages_per_case: 2,
        total_dag_shards: 2,
        pilot_only: true,
        requested_device: RequestedDevice::Gpu,
        partition: Partition::Proxima,
        sequential_prefix_stage_ids: vec!["relax".to_string()],
        fmr_frequency_bands: Vec::new(),
    };
    let detail = MicroLabPoolDetail {
        pool_id: "p-pilot".to_string(),
        name: "pilot".to_string(),
        status: PoolStatus::Completed,
        project_id: 44,
        partition: Partition::Proxima,
        requested_device: RequestedDevice::Gpu,
        failure_policy: FailurePolicy::ContinueIndependent,
        max_workers: 1,
        num_cpus: 8,
        memory_gb: 16,
        time_limit: "01:00:00".to_string(),
        total_tasks: 2,
        completed_tasks: 2,
        running_tasks: 0,
        failed_tasks: 0,
        queued_tasks: 0,
        output_directory: "/tmp".to_string(),
        workers: Vec::new(),
        shards: vec![
            PoolShardStatus {
                shard_id: "case_0000::relax".to_string(),
                label: "relax".to_string(),
                status: ShardStatus::Completed,
                worker_task_id: None,
                attempts: 1,
                started_at_ms: Some(1_000),
                ended_at_ms: Some(11_000),
                elapsed_ms: Some(10_000), // 10 s sequential prefix
                resolved_execution: Some(json!({
                    "requested_device": "gpu",
                    "effective_execution": { "device": "gpu", "peak_rss_mb": 20_480.0 }, // 20 GiB
                    "command_resolved_execution": { "device": "gpu", "peak_memory_gb": 24.0 }
                })),
                output_files: Vec::new(),
                error_summary: None,
                error_details: None,
            },
            PoolShardStatus {
                shard_id: "case_0000::eigen".to_string(),
                label: "eigen".to_string(),
                status: ShardStatus::Completed,
                worker_task_id: None,
                attempts: 1,
                started_at_ms: Some(11_000),
                ended_at_ms: Some(13_000),
                elapsed_ms: Some(2_000), // 2 s parallel tail
                resolved_execution: Some(json!({
                    "requested_device": "gpu",
                    "effective_execution": { "device": "gpu" },
                    "command_resolved_execution": { "device": "gpu", "peak_rss_mb": 49_152.0 } // 48 GiB
                })),
                output_files: Vec::new(),
                error_summary: None,
                error_details: None,
            },
        ],
        created_at_ms: 1_000,
        updated_at_ms: 13_000,
        ended_at_ms: Some(13_000),
    };

    let est = estimate_pilot_sizing(&plan, &detail).expect("estimate should be produced");
    // Max peak memory across nested effective_execution / command_resolved_execution is 48 GiB -> * 1.25 = 60 GiB!
    assert_eq!(est.recommended_memory_gb, 60);
    // Recommended workers capped by dag_effective_max_parallelism (10), not requested_max_workers (16)!
    assert_eq!(est.recommended_workers, 10);
    // Sequential prefix floor: 20 cases * 10s + 2s = 202 s (naive wave estimate would be only 2 * 12s = 24s!).
    assert_eq!(est.estimated_full_sweep_wall_s, 202);
    // 50% margin: ceil(202 * 3 / 2) = 303 s -> 00:05:03
    assert_eq!(est.recommended_time_limit, "00:05:03");
}

#[tokio::test]
async fn compile_adaptive_refinement_tasks_independent_parallel_and_continuation_left_seed_sha256() {
    const MU_0: f64 = 4.0e-7 * std::f64::consts::PI;
    let temp = tempfile::tempdir().unwrap();
    let completed_dir = temp.path().join("completed-pool");
    fs::create_dir_all(&completed_dir).unwrap();

    // Baseline 3-point sweep: 10 mT, 125 mT, 240 mT in SI A/m.
    let axis = build_bias_field_axis(3);
    let coords = axis.values_si.clone();
    let existing_case_ids = vec![
        "case_0000".to_string(),
        "case_0001".to_string(),
        "case_0002".to_string(),
    ];

    let mut set_field_payload = BTreeMap::new();
    set_field_payload.insert(
        "h_ext_a_per_m_expr".to_string(),
        json!(["$sw.B_ext_x", 0.0, 0.0]),
    );
    let set_field_node = StudyPipelineNode::Primitive(PrimitiveStageNode {
        id: "set_field".to_string(),
        label: "Set Field".to_string(),
        enabled: true,
        notes: None,
        source: None,
        stage_kind: StudyPrimitiveStageKind::SetField,
        payload: set_field_payload,
    });

    // ------------------------------------------------------------------
    // 1. Independent sweep: parallel refinement tasks, NO carry seed.
    // ------------------------------------------------------------------
    let indep_sweep = SweepLoopNode {
        id: "adaptive_indep".to_string(),
        label: "Adaptive Independent".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![axis.clone()],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![
            set_field_node.clone(),
            make_primitive("relax", StudyPrimitiveStageKind::Relax),
            make_primitive("eigen", StudyPrimitiveStageKind::Eigenmodes),
        ],
    };
    let indep_scene = build_scene_with_sweep(indep_sweep.clone());

    let policy = AdaptiveBisectionPolicyIR {
        enabled: true,
        max_depth: 3,
        max_additional_cases: 8,
        min_step_si: Some(100.0),
        overlap_trigger_threshold: 0.75,
        equilibrium_jump_trigger: 0.15,
        soft_mode_frequency_hz: None,
        holonomy_trigger: true,
    };

    let indep_summary = TrackedParametricSummary1DIR {
        axis_len: 3,
        mode_count: 2,
        matched_min_overlap_per_interval: vec![Some(0.45), Some(0.55)],
        unmatched_count_per_interval: vec![0, 0],
        max_delta_m_per_interval: vec![0.02, 0.03],
        switching_boundaries: Vec::new(),
        points: Vec::new(),
    };
    let indep_report = propose_bisection_midpoints_1d(
        &coords,
        &[0, 0],
        None,
        &indep_summary,
        &indep_sweep.state_policy,
        &policy,
        0,
    )
    .unwrap();
    assert_eq!(indep_report.proposals.len(), 2);

    let gpu_resolved = json!({
        "requested_device": "gpu",
        "effective_execution": { "backend": "fem", "device": "gpu", "precision": "double" },
        "command_resolved_execution": { "backend": "fem", "device": "gpu", "precision": "double" }
    });

    let indep_pool_detail = MicroLabPoolDetail {
        pool_id: "pool-indep-base".to_string(),
        name: "sweep-adaptive_indep".to_string(),
        status: PoolStatus::Completed,
        project_id: 44,
        partition: Partition::Proxima,
        requested_device: RequestedDevice::Gpu,
        failure_policy: FailurePolicy::ContinueIndependent,
        max_workers: 4,
        num_cpus: 8,
        memory_gb: 32,
        time_limit: "02:00:00".to_string(),
        total_tasks: 6,
        completed_tasks: 6,
        running_tasks: 0,
        failed_tasks: 0,
        queued_tasks: 0,
        output_directory: completed_dir.to_string_lossy().into_owned(),
        workers: Vec::new(),
        shards: Vec::new(),
        created_at_ms: 1_000,
        updated_at_ms: 2_000,
        ended_at_ms: Some(2_000),
    };

    let indep_tasks = compile_adaptive_refinement_tasks(
        &indep_scene,
        &indep_sweep,
        &indep_report.proposals,
        &existing_case_ids,
        &completed_dir,
        &indep_pool_detail,
    )
    .expect("Independent adaptive refinement tasks must compile cleanly");

    // 2 proposals * 2 stages (relax + eigen) = 4 tasks!
    assert_eq!(indep_tasks.len(), 4);
    for relax_task in indep_tasks.iter().filter(|t| t.shard_id.ends_with("::relax")) {
        assert!(
            relax_task.depends_on_shards.is_empty(),
            "Independent refinement relax shard must have zero dependencies for parallel dispatch"
        );
        assert!(relax_task.carry_artifacts_from.is_empty());
        assert!(
            !relax_task
                .input_files
                .iter()
                .any(|f| f.remote_name == "m_seed.json"),
            "Independent refinement shard must never stage m_seed.json"
        );
        let params = relax_task.parameters.as_ref().unwrap();
        assert_eq!(params["requires_continuation_reverify"], json!(false));
        assert_eq!(params["refinement_depth"], json!(1));

        let scene_file = relax_task
            .input_files
            .iter()
            .find(|f| f.remote_name == "fullmag_shard_scene.json")
            .unwrap();
        let mat_scene: SceneDocument =
            serde_json::from_str(scene_file.content_utf8.as_deref().unwrap()).unwrap();
        let midpoint_si = params["midpoint_si"].as_f64().unwrap();
        let expected_bx_t = midpoint_si * MU_0;
        let actual_bx_t = mat_scene.study.external_field.unwrap()[0];
        assert!(
            (actual_bx_t - expected_bx_t).abs() < 1e-12,
            "external_field must be in Tesla matching midpoint_si * MU_0"
        );
        let nodes = &mat_scene.study.study_pipeline.as_ref().unwrap().nodes;
        assert_eq!(nodes.len(), 1, "Independent relax must not prepend LoadState");
    }
    for eigen_task in indep_tasks.iter().filter(|t| t.shard_id.ends_with("::eigen")) {
        let case_prefix = eigen_task.shard_id.split("::").next().unwrap();
        assert_eq!(
            eigen_task.depends_on_shards,
            vec![format!("{case_prefix}::relax")]
        );
        assert_eq!(eigen_task.carry_artifacts_from.len(), 1);
        assert_eq!(
            eigen_task.carry_artifacts_from[0].target_remote_name,
            "m_equilibrium.json"
        );
    }

    // ------------------------------------------------------------------
    // 2. Continuation sweep across SwitchingBoundary on interval (1, 2):
    //    MUST seed strictly from LEFT endpoint case_0001::relax/m_final.json
    //    (NEVER right endpoint case_0002::relax/m_final.json!), embed SHA-256
    //    m_seed.json, prepend declarative LoadState, and flag reverify=true!
    // ------------------------------------------------------------------
    let left_m_final_bytes = br#"{"schema":"magnetization_state.v1","case_id":"case_0001","m_avg":[0.95,0.05,0.0]}"#;
    let right_m_final_bytes = br#"{"schema":"magnetization_state.v1","case_id":"case_0002","m_avg":[-0.99,0.01,0.0]}"#;
    let left_sha = sha256_hex(left_m_final_bytes);
    let right_sha = sha256_hex(right_m_final_bytes);
    assert_ne!(left_sha, right_sha);

    let left_shard_dir = completed_dir.join("case_0001::relax");
    let right_shard_dir = completed_dir.join("case_0002::relax");
    fs::create_dir_all(&left_shard_dir).unwrap();
    fs::create_dir_all(&right_shard_dir).unwrap();
    fs::write(left_shard_dir.join("m_final.json"), left_m_final_bytes).unwrap();
    fs::write(right_shard_dir.join("m_final.json"), right_m_final_bytes).unwrap();

    let cont_sweep = SweepLoopNode {
        id: "adaptive_cont".to_string(),
        label: "Adaptive Continuation".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![axis],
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
            set_field_node,
            make_primitive("relax", StudyPrimitiveStageKind::Relax),
            make_primitive("eigen", StudyPrimitiveStageKind::Eigenmodes),
        ],
    };
    let cont_scene = build_scene_with_sweep(cont_sweep.clone());

    let cont_summary = TrackedParametricSummary1DIR {
        axis_len: 3,
        mode_count: 2,
        matched_min_overlap_per_interval: vec![Some(0.95), None],
        unmatched_count_per_interval: vec![0, 2],
        max_delta_m_per_interval: vec![0.02, 1.92],
        switching_boundaries: vec![SwitchingBoundaryMarkerIR {
            axis_index: 0,
            between_samples: (1, 2),
            max_delta_m: 1.92,
            antiparallel_triggered: true,
        }],
        points: Vec::new(),
    };
    let cont_report = propose_bisection_midpoints_1d(
        &coords,
        &[0, 0],
        None,
        &cont_summary,
        &cont_sweep.state_policy,
        &policy,
        0,
    )
    .unwrap();
    assert_eq!(cont_report.proposals.len(), 1);
    assert_eq!(cont_report.proposals[0].seed_from_left_case_index, Some(1));
    assert!(cont_report.proposals[0].requires_continuation_reverify);

    let cont_pool_detail = MicroLabPoolDetail {
        pool_id: "pool-cont-base".to_string(),
        name: "sweep-adaptive_cont".to_string(),
        status: PoolStatus::Completed,
        project_id: 44,
        partition: Partition::Proxima,
        requested_device: RequestedDevice::Gpu,
        failure_policy: FailurePolicy::ContinueIndependent,
        max_workers: 2,
        num_cpus: 8,
        memory_gb: 32,
        time_limit: "02:00:00".to_string(),
        total_tasks: 6,
        completed_tasks: 6,
        running_tasks: 0,
        failed_tasks: 0,
        queued_tasks: 0,
        output_directory: completed_dir.to_string_lossy().into_owned(),
        workers: Vec::new(),
        shards: vec![
            PoolShardStatus {
                shard_id: "case_0001::relax".to_string(),
                label: "case_0001 relax".to_string(),
                status: ShardStatus::Completed,
                worker_task_id: Some(1001),
                attempts: 1,
                started_at_ms: Some(1_000),
                ended_at_ms: Some(1_500),
                elapsed_ms: Some(500),
                resolved_execution: Some(gpu_resolved.clone()),
                output_files: vec![PoolOutputFile {
                    path: "m_final.json".to_string(),
                    size: left_m_final_bytes.len() as u64,
                    sha256: Some(left_sha.clone()),
                }],
                error_summary: None,
                error_details: None,
            },
            PoolShardStatus {
                shard_id: "case_0002::relax".to_string(),
                label: "case_0002 relax".to_string(),
                status: ShardStatus::Completed,
                worker_task_id: Some(1001),
                attempts: 1,
                started_at_ms: Some(1_500),
                ended_at_ms: Some(2_000),
                elapsed_ms: Some(500),
                resolved_execution: Some(gpu_resolved),
                output_files: vec![PoolOutputFile {
                    path: "m_final.json".to_string(),
                    size: right_m_final_bytes.len() as u64,
                    sha256: Some(right_sha),
                }],
                error_summary: None,
                error_details: None,
            },
        ],
        created_at_ms: 1_000,
        updated_at_ms: 2_000,
        ended_at_ms: Some(2_000),
    };

    let cont_tasks = compile_adaptive_refinement_tasks(
        &cont_scene,
        &cont_sweep,
        &cont_report.proposals,
        &existing_case_ids,
        &completed_dir,
        &cont_pool_detail,
    )
    .expect("Continuation refinement tasks must compile with verified left seed");

    assert_eq!(cont_tasks.len(), 2);
    let relax_ref = &cont_tasks[0];
    let eigen_ref = &cont_tasks[1];
    assert_eq!(relax_ref.shard_id, "case_ref_1_0000::relax");
    assert_eq!(eigen_ref.shard_id, "case_ref_1_0000::eigen");
    assert!(relax_ref.depends_on_shards.is_empty());
    assert_eq!(eigen_ref.depends_on_shards, vec!["case_ref_1_0000::relax"]);

    // Verify m_seed.json embedded with EXACT SHA-256 of left endpoint case_0001::relax!
    let seed_file = relax_ref
        .input_files
        .iter()
        .find(|f| f.remote_name == "m_seed.json")
        .expect("Continuation refinement relax shard must stage m_seed.json");
    assert_eq!(seed_file.expected_sha256.as_deref(), Some(left_sha.as_str()));
    assert_eq!(
        seed_file.content_utf8.as_deref(),
        Some(std::str::from_utf8(left_m_final_bytes).unwrap())
    );

    // Verify declarative LoadState prepended in fullmag_shard_scene.json!
    let scene_file = relax_ref
        .input_files
        .iter()
        .find(|f| f.remote_name == "fullmag_shard_scene.json")
        .unwrap();
    let mat_scene: SceneDocument =
        serde_json::from_str(scene_file.content_utf8.as_deref().unwrap()).unwrap();
    let pipeline_nodes = &mat_scene.study.study_pipeline.as_ref().unwrap().nodes;
    assert_eq!(pipeline_nodes.len(), 2);
    let StudyPipelineNode::Primitive(load_stage) = &pipeline_nodes[0] else {
        panic!("expected prepended LoadState primitive");
    };
    assert_eq!(load_stage.stage_kind, StudyPrimitiveStageKind::LoadState);
    assert_eq!(load_stage.payload["state_path"], json!("m_seed.json"));
    assert_eq!(load_stage.payload["format"], json!("json"));

    let expected_mid = 0.5 * (coords[1] + coords[2]);
    assert!((mat_scene.study.external_field.unwrap()[0] - expected_mid * MU_0).abs() < 1e-12);

    // Verify metadata parameters preserved cleanly.
    let params = relax_ref.parameters.as_ref().unwrap();
    assert_eq!(params["requires_continuation_reverify"], json!(true));
    assert_eq!(params["refinement_depth"], json!(1));
    assert_eq!(params["left_case_id"], json!("case_0001"));
    assert_eq!(params["right_case_id"], json!("case_0002"));
    assert_eq!(params["seed_from_left_case_index"], json!(1));
    assert_eq!(params["seed_source_shard_id"], json!("case_0001::relax"));
    assert_eq!(params["seed_sha256"], json!(left_sha));
    assert!((params["midpoint_si"].as_f64().unwrap() - expected_mid).abs() < 1e-9);

    // Submit the compiled refinement tasks directly to PoolManager to prove live worker dispatch!
    let harness = SharedTestHarness::new();
    let token = "adaptive_ref_worker_token_0123456789abcdef";
    let (url, handle) = spawn_fake_worker_server(0, token, harness.clone()).await;
    let driver = Arc::new(MockSlurmDriver::new(vec![(url, token.to_string())]));
    let pool_manager = Arc::new(PoolManager::with_driver_and_policy(
        driver,
        PoolFsPolicy::for_roots(vec![temp.path().to_path_buf()]),
        fast_timings(),
    ));
    let created = pool_manager
        .create_pool_direct(
            TEST_OWNER_ID,
            TEST_USERNAME.to_string(),
            TEST_ACCESS_TOKEN.to_string(),
            CreatePoolRequest {
                name: "adaptive-refinement-round-1".to_string(),
                project_id: 44,
                partition: Partition::Proxima,
                max_workers: 1,
                num_cpus: 10,
                memory_gb: 32,
                time_limit: "01:00:00".to_string(),
                requested_device: RequestedDevice::Gpu,
                failure_policy: FailurePolicy::ContinueIndependent,
                output_directory: None,
                shared_files: Vec::new(),
                tasks: cont_tasks,
            },
            None,
        )
        .await
        .expect("compiled refinement tasks must submit cleanly into PoolManager");

    let done = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let d = pool_manager
                .get_pool_direct(&created.pool_id, TEST_OWNER_ID)
                .unwrap();
            if d.status.is_terminal() {
                return d;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(done.status, PoolStatus::Completed);
    assert_eq!(done.completed_tasks, 2);

    let recs = harness.records.lock().unwrap();
    let executed_relax = recs
        .iter()
        .find(|r| r.shard_id == "case_ref_1_0000::relax")
        .unwrap();
    assert_eq!(
        executed_relax.received_files.get("m_seed.json").map(String::as_str),
        Some(left_sha.as_str()),
        "worker must receive verified left-endpoint m_seed.json"
    );
    let executed_eigen = recs
        .iter()
        .find(|r| r.shard_id == "case_ref_1_0000::eigen")
        .unwrap();
    assert_eq!(
        executed_eigen.received_files.get("m_equilibrium.json"),
        executed_relax.produced_m_final_sha256.as_ref(),
        "eigen shard must receive refinement relax m_final.json as m_equilibrium.json"
    );

    handle.abort();
}

#[test]
fn compile_adaptive_refinement_tasks_fails_closed_on_causality_symlink_sha256_lane_and_axis_violations() {
    let temp = tempfile::tempdir().unwrap();
    let completed_dir = temp.path().join("completed-pool");
    let outside_dir = temp.path().join("outside-secret");
    fs::create_dir_all(&completed_dir).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();

    let axis = build_bias_field_axis(3);
    let coords = axis.values_si.clone();
    let existing_case_ids = vec![
        "case_0000".to_string(),
        "case_0001".to_string(),
        "case_0002".to_string(),
    ];

    let cont_sweep = SweepLoopNode {
        id: "cont_sec".to_string(),
        label: "Continuation Security".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![axis.clone()],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Continuation {
            carry_ports: Vec::new(),
            rollback_supervisor: None,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![make_primitive("relax", StudyPrimitiveStageKind::Relax)],
    };
    let scene = build_scene_with_sweep(cont_sweep.clone());

    let m_bytes = br#"{"case":"case_0000"}"#;
    let m_sha = sha256_hex(m_bytes);
    let shard0_dir = completed_dir.join("case_0000::relax");
    fs::create_dir_all(&shard0_dir).unwrap();
    fs::write(shard0_dir.join("m_final.json"), m_bytes).unwrap();

    let valid_proposal = ProposedBisectionPoint {
        refinement_case_id: "case_ref_1_0000".to_string(),
        left_sample_index: 0,
        right_sample_index: 1,
        left_coord_si: coords[0],
        right_coord_si: coords[1],
        midpoint_si: 0.5 * (coords[0] + coords[1]),
        next_depth: 1,
        priority_score: 12.0,
        triggers: vec![BisectionTriggerReason::SwitchingBoundary {
            max_delta_m: 1.5,
            antiparallel: false,
        }],
        seed_from_left_case_index: Some(0),
        requires_continuation_reverify: true,
    };

    let make_detail = |partition: Partition,
                       device: RequestedDevice,
                       resolved_exec: Option<serde_json::Value>,
                       recorded_sha: Option<String>| MicroLabPoolDetail {
        pool_id: "pool-sec".to_string(),
        name: "sweep-cont_sec".to_string(),
        status: PoolStatus::Completed,
        project_id: 44,
        partition,
        requested_device: device,
        failure_policy: FailurePolicy::ContinueIndependent,
        max_workers: 1,
        num_cpus: 4,
        memory_gb: 16,
        time_limit: "01:00:00".to_string(),
        total_tasks: 3,
        completed_tasks: 3,
        running_tasks: 0,
        failed_tasks: 0,
        queued_tasks: 0,
        output_directory: completed_dir.to_string_lossy().into_owned(),
        workers: Vec::new(),
        shards: vec![PoolShardStatus {
            shard_id: "case_0000::relax".to_string(),
            label: "case_0000".to_string(),
            status: ShardStatus::Completed,
            worker_task_id: None,
            attempts: 1,
            started_at_ms: Some(1_000),
            ended_at_ms: Some(1_100),
            elapsed_ms: Some(100),
            resolved_execution: resolved_exec,
            output_files: vec![PoolOutputFile {
                path: "m_final.json".to_string(),
                size: m_bytes.len() as u64,
                sha256: recorded_sha,
            }],
            error_summary: None,
            error_details: None,
        }],
        created_at_ms: 1_000,
        updated_at_ms: 1_200,
        ended_at_ms: Some(1_200),
    };

    let gpu_ok = Some(json!({
        "requested_device": "gpu",
        "effective_execution": { "backend": "fem", "device": "gpu" },
        "command_resolved_execution": { "backend": "fem", "device": "gpu" }
    }));

    // 1. Causality violation: attempting to seed from right_sample_index (1) instead of left (0) -> fail closed!
    let mut right_seed_proposal = valid_proposal.clone();
    right_seed_proposal.seed_from_left_case_index = Some(1);
    let err_right = compile_adaptive_refinement_tasks(
        &scene,
        &cont_sweep,
        &[right_seed_proposal],
        &existing_case_ids,
        &completed_dir,
        &make_detail(Partition::Proxima, RequestedDevice::Gpu, gpu_ok.clone(), Some(m_sha.clone())),
    )
    .expect_err("seeding from right endpoint must fail closed");
    assert_eq!(err_right.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        err_right.code.as_deref(),
        Some("sweep_continuation_causality_violation")
    );

    // 1b. Blocker #2 regressions: reversed interval (left=2, right=1) & non-adjacent interval (0, 2) must fail closed!
    let mut reversed_interval = valid_proposal.clone();
    reversed_interval.left_sample_index = 2;
    reversed_interval.right_sample_index = 1;
    reversed_interval.left_coord_si = coords[2];
    reversed_interval.right_coord_si = coords[1];
    reversed_interval.midpoint_si = 0.5 * (coords[1] + coords[2]);
    reversed_interval.seed_from_left_case_index = Some(2);
    let err_rev = compile_adaptive_refinement_tasks(
        &scene,
        &cont_sweep,
        &[reversed_interval],
        &existing_case_ids,
        &completed_dir,
        &make_detail(Partition::Proxima, RequestedDevice::Gpu, gpu_ok.clone(), Some(m_sha.clone())),
    )
    .expect_err("reversed interval (left=2, right=1) must fail closed");
    assert_eq!(err_rev.status, StatusCode::BAD_REQUEST);
    assert_eq!(err_rev.code.as_deref(), Some("microlab_study_sweep_invalid"));

    let mut non_adj = valid_proposal.clone();
    non_adj.left_sample_index = 0;
    non_adj.right_sample_index = 2;
    non_adj.left_coord_si = coords[0];
    non_adj.right_coord_si = coords[2];
    non_adj.midpoint_si = 0.5 * (coords[0] + coords[2]);
    non_adj.seed_from_left_case_index = Some(0);
    let err_non_adj = compile_adaptive_refinement_tasks(
        &scene,
        &cont_sweep,
        &[non_adj],
        &existing_case_ids,
        &completed_dir,
        &make_detail(Partition::Proxima, RequestedDevice::Gpu, gpu_ok.clone(), Some(m_sha.clone())),
    )
    .expect_err("non-adjacent interval (0, 2) must fail closed");
    assert_eq!(err_non_adj.status, StatusCode::BAD_REQUEST);
    assert_eq!(err_non_adj.code.as_deref(), Some("microlab_study_sweep_invalid"));

    // 1c. Hardening: midpoint_si outside (left_coord_si, right_coord_si) must fail closed!
    let mut bad_mid = valid_proposal.clone();
    bad_mid.midpoint_si = coords[1] + 1000.0;
    let err_mid = compile_adaptive_refinement_tasks(
        &scene,
        &cont_sweep,
        &[bad_mid],
        &existing_case_ids,
        &completed_dir,
        &make_detail(Partition::Proxima, RequestedDevice::Gpu, gpu_ok.clone(), Some(m_sha.clone())),
    )
    .expect_err("midpoint_si outside interval bounds must fail closed");
    assert_eq!(err_mid.status, StatusCode::BAD_REQUEST);
    assert_eq!(err_mid.code.as_deref(), Some("microlab_study_sweep_invalid"));

    // 2. ExecutionLaneViolation: GPU scene on CPU pool / non-Proxima GPU / CPU fallback / missing resolved_execution!
    let err_cpu_pool = compile_adaptive_refinement_tasks(
        &scene,
        &cont_sweep,
        &[valid_proposal.clone()],
        &existing_case_ids,
        &completed_dir,
        &make_detail(Partition::ProximaCpu, RequestedDevice::Cpu, None, Some(m_sha.clone())),
    )
    .expect_err("GPU scene on CPU pool must fail closed");
    assert_eq!(err_cpu_pool.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        err_cpu_pool.code.as_deref(),
        Some("microlab_execution_lane_violation")
    );

    let err_bad_part = compile_adaptive_refinement_tasks(
        &scene,
        &cont_sweep,
        &[valid_proposal.clone()],
        &existing_case_ids,
        &completed_dir,
        &make_detail(Partition::ProximaCpu, RequestedDevice::Gpu, gpu_ok.clone(), Some(m_sha.clone())),
    )
    .expect_err("GPU pool on non-Proxima partition must fail closed");
    assert_eq!(err_bad_part.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        err_bad_part.code.as_deref(),
        Some("microlab_gpu_partition_required")
    );

    // Blocker #1 regression: completed shard with resolved_execution: None under GPU MUST fail closed
    // for BOTH Continuation AND Independent sweeps!
    let err_cont_missing_exec = compile_adaptive_refinement_tasks(
        &scene,
        &cont_sweep,
        &[valid_proposal.clone()],
        &existing_case_ids,
        &completed_dir,
        &make_detail(Partition::Proxima, RequestedDevice::Gpu, None, Some(m_sha.clone())),
    )
    .expect_err("Continuation completed shard missing resolved_execution under GPU must fail closed");
    assert_eq!(err_cont_missing_exec.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        err_cont_missing_exec.code.as_deref(),
        Some("microlab_execution_lane_violation")
    );

    let indep_sweep = SweepLoopNode {
        id: "indep_sec".to_string(),
        label: "Independent Security".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![axis],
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
    let indep_scene = build_scene_with_sweep(indep_sweep.clone());
    let mut indep_prop = valid_proposal.clone();
    indep_prop.seed_from_left_case_index = None;
    indep_prop.requires_continuation_reverify = false;
    let err_indep_missing_exec = compile_adaptive_refinement_tasks(
        &indep_scene,
        &indep_sweep,
        &[indep_prop.clone()],
        &existing_case_ids,
        &completed_dir,
        &make_detail(Partition::Proxima, RequestedDevice::Gpu, None, Some(m_sha.clone())),
    )
    .expect_err("Independent completed shard missing resolved_execution under GPU must fail closed");
    assert_eq!(err_indep_missing_exec.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        err_indep_missing_exec.code.as_deref(),
        Some("microlab_execution_lane_violation")
    );

    // Hardening: Independent sweep rejects requires_continuation_reverify == true!
    let mut indep_bad_reverify = indep_prop;
    indep_bad_reverify.requires_continuation_reverify = true;
    let err_indep_rev = compile_adaptive_refinement_tasks(
        &indep_scene,
        &indep_sweep,
        &[indep_bad_reverify],
        &existing_case_ids,
        &completed_dir,
        &make_detail(Partition::Proxima, RequestedDevice::Gpu, gpu_ok.clone(), Some(m_sha.clone())),
    )
    .expect_err("Independent sweep must reject requires_continuation_reverify=true");
    assert_eq!(err_indep_rev.status, StatusCode::BAD_REQUEST);
    assert_eq!(err_indep_rev.code.as_deref(), Some("microlab_study_sweep_invalid"));

    let cpu_fallback = Some(json!({
        "requested_device": "gpu",
        "effective_execution": { "backend": "fem", "device": "gpu" },
        "command_resolved_execution": { "backend": "fem", "device": "cpu", "fallback_used": true }
    }));
    let err_fallback = compile_adaptive_refinement_tasks(
        &scene,
        &cont_sweep,
        &[valid_proposal.clone()],
        &existing_case_ids,
        &completed_dir,
        &make_detail(Partition::Proxima, RequestedDevice::Gpu, cpu_fallback, Some(m_sha.clone())),
    )
    .expect_err("seed shard with CPU fallback must fail closed with ExecutionLaneViolation");
    assert_eq!(err_fallback.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        err_fallback.code.as_deref(),
        Some("microlab_execution_lane_violation")
    );

    // 3. SHA-256 tamper detection!
    let wrong_sha = "0".repeat(64);
    let err_sha = compile_adaptive_refinement_tasks(
        &scene,
        &cont_sweep,
        &[valid_proposal.clone()],
        &existing_case_ids,
        &completed_dir,
        &make_detail(Partition::Proxima, RequestedDevice::Gpu, gpu_ok.clone(), Some(wrong_sha)),
    )
    .expect_err("SHA-256 mismatch on m_final.json must fail closed");
    assert_eq!(err_sha.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        err_sha.code.as_deref(),
        Some("microlab_pool_input_sha256_mismatch")
    );

    // 4. Multi-axis SweepLoopNode rejected fail-closed!
    let mut multi_axis_sweep = cont_sweep.clone();
    multi_axis_sweep.axes.push(SweepAxisSpec {
        name: "T_k".to_string(),
        target_path: "temperature_k".to_string(),
        expression: None,
        generator: SweepAxisGenerator::ExplicitList {
            values_si: vec![100.0, 300.0],
        },
        si_unit: "K".to_string(),
        display_unit: None,
        values_si: vec![100.0, 300.0],
    });
    let multi_scene = build_scene_with_sweep(multi_axis_sweep.clone());
    let err_multi = compile_adaptive_refinement_tasks(
        &multi_scene,
        &multi_axis_sweep,
        &[valid_proposal.clone()],
        &existing_case_ids,
        &completed_dir,
        &make_detail(Partition::Proxima, RequestedDevice::Gpu, gpu_ok.clone(), Some(m_sha.clone())),
    )
    .expect_err("multi-axis sweep must fail closed");
    assert_eq!(err_multi.status, StatusCode::BAD_REQUEST);
    assert_eq!(err_multi.code.as_deref(), Some("microlab_study_sweep_invalid"));

    // 5. Collision with existing_case_ids rejected fail-closed!
    let mut colliding = valid_proposal.clone();
    colliding.refinement_case_id = "case_0001".to_string();
    let err_collide = compile_adaptive_refinement_tasks(
        &scene,
        &cont_sweep,
        &[colliding],
        &existing_case_ids,
        &completed_dir,
        &make_detail(Partition::Proxima, RequestedDevice::Gpu, gpu_ok.clone(), Some(m_sha.clone())),
    )
    .expect_err("collision with existing_case_ids must fail closed");
    assert_eq!(err_collide.status, StatusCode::BAD_REQUEST);
    assert_eq!(err_collide.code.as_deref(), Some("microlab_study_sweep_invalid"));

    // 6. Blocker #3 regressions: relative path, '..' traversal, symlinked completed_output_dir,
    //    AND symlinked shard output directory inside completed_output_dir all fail closed with 403!
    let rel_err = compile_adaptive_refinement_tasks(
        &scene,
        &cont_sweep,
        &[valid_proposal.clone()],
        &existing_case_ids,
        std::path::Path::new("relative/completed-pool"),
        &make_detail(Partition::Proxima, RequestedDevice::Gpu, gpu_ok.clone(), Some(m_sha.clone())),
    )
    .expect_err("relative completed_output_dir must fail closed");
    assert_eq!(rel_err.status, StatusCode::FORBIDDEN);
    assert_eq!(rel_err.code.as_deref(), Some("microlab_pool_path_forbidden"));

    let parent_dir_path = completed_dir.join("sub").join("..").join("..");
    let dotdot_err = compile_adaptive_refinement_tasks(
        &scene,
        &cont_sweep,
        &[valid_proposal.clone()],
        &existing_case_ids,
        &parent_dir_path,
        &make_detail(Partition::Proxima, RequestedDevice::Gpu, gpu_ok.clone(), Some(m_sha.clone())),
    )
    .expect_err("completed_output_dir containing '..' must fail closed");
    assert_eq!(dotdot_err.status, StatusCode::FORBIDDEN);
    assert_eq!(dotdot_err.code.as_deref(), Some("microlab_pool_path_forbidden"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        // 6a. completed_output_dir ITSELF is a symlink -> 403 microlab_pool_path_forbidden!
        let sym_root = temp.path().join("symlink-completed-root");
        symlink(&completed_dir, &sym_root).unwrap();
        let err_sym_root = compile_adaptive_refinement_tasks(
            &scene,
            &cont_sweep,
            &[valid_proposal.clone()],
            &existing_case_ids,
            &sym_root,
            &make_detail(Partition::Proxima, RequestedDevice::Gpu, gpu_ok.clone(), Some(m_sha.clone())),
        )
        .expect_err("symlinked completed_output_dir itself must fail closed");
        assert_eq!(err_sym_root.status, StatusCode::FORBIDDEN);
        assert_eq!(
            err_sym_root.code.as_deref(),
            Some("microlab_pool_path_forbidden")
        );

        // 6b. Symlinked shard output directory inside completed_output_dir -> 403!
        let sym_completed = temp.path().join("completed-symlink");
        fs::create_dir_all(&sym_completed).unwrap();
        fs::write(outside_dir.join("m_final.json"), m_bytes).unwrap();
        symlink(&outside_dir, sym_completed.join("case_0000::relax")).unwrap();

        let err_sym = compile_adaptive_refinement_tasks(
            &scene,
            &cont_sweep,
            &[valid_proposal],
            &existing_case_ids,
            &sym_completed,
            &make_detail(Partition::Proxima, RequestedDevice::Gpu, gpu_ok, Some(m_sha)),
        )
        .expect_err("symlinked shard output directory escaping completed_output_dir must fail closed");
        assert_eq!(err_sym.status, StatusCode::FORBIDDEN);
        assert_eq!(
            err_sym.code.as_deref(),
            Some("microlab_pool_path_forbidden")
        );
    }
}

#[test]
fn compile_adaptive_refinement_tasks_pipelined_continuation_fans_out_consumers_in_parallel() {
    // Blocker #4 regression: PipelinedContinuation with Relax -> Eigenmodes + FrequencyResponse
    // must wire BOTH stateless consumers directly to Relax (parallel fan-out), NOT serialize
    // FrequencyResponse behind Eigenmodes!
    let temp = tempfile::tempdir().unwrap();
    let completed_dir = temp.path().join("completed-fanout");
    let shard0_dir = completed_dir.join("case_0000::relax");
    fs::create_dir_all(&shard0_dir).unwrap();
    let m_bytes = br#"{"schema":"magnetization_state.v1","case_id":"case_0000"}"#;
    let m_sha = sha256_hex(m_bytes);
    fs::write(shard0_dir.join("m_final.json"), m_bytes).unwrap();

    let axis = build_bias_field_axis(3);
    let coords = axis.values_si.clone();
    let existing_case_ids = vec![
        "case_0000".to_string(),
        "case_0001".to_string(),
        "case_0002".to_string(),
    ];

    let sweep = SweepLoopNode {
        id: "pipelined_fanout".to_string(),
        label: "Pipelined Fanout".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![axis],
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
            make_primitive("freq", StudyPrimitiveStageKind::FrequencyResponse),
        ],
    };
    let scene = build_scene_with_sweep(sweep.clone());

    let proposal = ProposedBisectionPoint {
        refinement_case_id: "case_ref_1_0000".to_string(),
        left_sample_index: 0,
        right_sample_index: 1,
        left_coord_si: coords[0],
        right_coord_si: coords[1],
        midpoint_si: 0.5 * (coords[0] + coords[1]),
        next_depth: 1,
        priority_score: 12.0,
        triggers: vec![BisectionTriggerReason::SwitchingBoundary {
            max_delta_m: 1.2,
            antiparallel: false,
        }],
        seed_from_left_case_index: Some(0),
        requires_continuation_reverify: true,
    };

    let detail = MicroLabPoolDetail {
        pool_id: "pool-fanout".to_string(),
        name: "sweep-pipelined_fanout".to_string(),
        status: PoolStatus::Completed,
        project_id: 44,
        partition: Partition::Proxima,
        requested_device: RequestedDevice::Gpu,
        failure_policy: FailurePolicy::ContinueIndependent,
        max_workers: 4,
        num_cpus: 8,
        memory_gb: 32,
        time_limit: "01:00:00".to_string(),
        total_tasks: 9,
        completed_tasks: 9,
        running_tasks: 0,
        failed_tasks: 0,
        queued_tasks: 0,
        output_directory: completed_dir.to_string_lossy().into_owned(),
        workers: Vec::new(),
        shards: vec![PoolShardStatus {
            shard_id: "case_0000::relax".to_string(),
            label: "case_0000".to_string(),
            status: ShardStatus::Completed,
            worker_task_id: None,
            attempts: 1,
            started_at_ms: Some(1_000),
            ended_at_ms: Some(1_100),
            elapsed_ms: Some(100),
            resolved_execution: Some(json!({
                "requested_device": "gpu",
                "effective_execution": { "backend": "fem", "device": "gpu" },
                "command_resolved_execution": { "backend": "fem", "device": "gpu" }
            })),
            output_files: vec![PoolOutputFile {
                path: "m_final.json".to_string(),
                size: m_bytes.len() as u64,
                sha256: Some(m_sha),
            }],
            error_summary: None,
            error_details: None,
        }],
        created_at_ms: 1_000,
        updated_at_ms: 1_200,
        ended_at_ms: Some(1_200),
    };

    let tasks = compile_adaptive_refinement_tasks(
        &scene,
        &sweep,
        &[proposal],
        &existing_case_ids,
        &completed_dir,
        &detail,
    )
    .expect("PipelinedContinuation multi-consumer refinement must compile cleanly");

    assert_eq!(tasks.len(), 3);
    let relax_t = tasks.iter().find(|t| t.shard_id == "case_ref_1_0000::relax").unwrap();
    let eigen_t = tasks.iter().find(|t| t.shard_id == "case_ref_1_0000::eigen").unwrap();
    let freq_t = tasks.iter().find(|t| t.shard_id == "case_ref_1_0000::freq").unwrap();

    assert!(relax_t.depends_on_shards.is_empty());
    assert_eq!(eigen_t.depends_on_shards, vec!["case_ref_1_0000::relax"]);
    assert_eq!(
        freq_t.depends_on_shards,
        vec!["case_ref_1_0000::relax"],
        "FrequencyResponse must fan out in parallel from Relax, never serialized behind Eigenmodes"
    );
    assert_eq!(eigen_t.carry_artifacts_from.len(), 1);
    assert_eq!(
        eigen_t.carry_artifacts_from[0].source_shard_id,
        "case_ref_1_0000::relax"
    );
    assert_eq!(
        eigen_t.carry_artifacts_from[0].target_remote_name,
        "m_equilibrium.json"
    );
    assert_eq!(freq_t.carry_artifacts_from.len(), 1);
    assert_eq!(
        freq_t.carry_artifacts_from[0].source_shard_id,
        "case_ref_1_0000::relax"
    );
    assert_eq!(
        freq_t.carry_artifacts_from[0].target_remote_name,
        "m_equilibrium.json"
    );
}

#[test]
fn shard_compilation_overrides_execution_profile_device_and_preserves_auto_backend() {
    let sweep = SweepLoopNode {
        id: "sweep_profile_override".to_string(),
        label: "Profile Device Override Sweep".to_string(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![build_bias_field_axis(2)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: Some(SweepInvalidationScope::EquilibriumFixedMesh),
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![make_primitive("relax", StudyPrimitiveStageKind::Relax)],
    };

    // 1. Profile with device=Auto + existing Submit layer -> narrowing to GPU on proxima
    //    upserts cleanly into the single Submit layer and preserves BACKEND="auto".
    let mut auto_scene = build_scene_with_sweep(sweep.clone());
    auto_scene.study.backend = None;
    auto_scene.study.requested_backend = "auto".to_string();
    auto_scene.study.execution_profile = Some(fullmag_ir::ExecutionProfileIR {
        schema_version: fullmag_ir::EXECUTION_PROFILE_SCHEMA.to_string(),
        profile_id: "exec:test-auto-profile".to_string(),
        version: "1".to_string(),
        description: "Test profile with Auto device default".to_string(),
        defaults: fullmag_ir::ExecutionRequestPatchIR {
            device: fullmag_ir::FieldPatch::Value(fullmag_ir::ExecutionDevice::Auto),
            ..Default::default()
        },
    });
    auto_scene.study.execution_layers = vec![fullmag_ir::ExecutionRequestLayerIR {
        origin: fullmag_ir::ExecutionFieldOriginIR {
            kind: fullmag_ir::ExecutionOriginKindIR::Submit,
            location: "existing.submit".to_string(),
        },
        request: fullmag_ir::ExecutionRequestPatchIR {
            device: fullmag_ir::FieldPatch::Value(fullmag_ir::ExecutionDevice::Auto),
            ..Default::default()
        },
    }];

    let req_gpu = base_submit_request(2, Partition::Proxima, RequestedDevice::Gpu);
    let (_preview_gpu, pool_req_gpu) = compile_study_sweep_pool_request(&auto_scene, &req_gpu)
        .expect("GPU narrowing on Auto profile scene must compile");
    let first_task = &pool_req_gpu.tasks[0];
    assert!(
        first_task.script_source.contains("BACKEND = \"auto\""),
        "auto backend must be preserved verbatim in shard header"
    );
    let scene_input = first_task
        .input_files
        .iter()
        .find(|f| f.remote_name == "fullmag_shard_scene.json")
        .expect("fullmag_shard_scene.json input must be present");
    let shard_scene_gpu_json = scene_input.content_utf8.clone().unwrap();
    let shard_scene_gpu: SceneDocument =
        serde_json::from_str(&shard_scene_gpu_json).expect("shard scene must deserialize");
    assert_eq!(shard_scene_gpu.study.requested_device, "gpu");
    let mat_gpu = fullmag_ir::materialize_execution_request(
        shard_scene_gpu.study.execution_profile.clone(),
        shard_scene_gpu.study.execution_layers.clone(),
    )
    .expect("materialized execution layers must stay valid with single Submit layer");
    assert_eq!(mat_gpu.requested.device, fullmag_ir::ExecutionDevice::Gpu);

    // 2. Profile with device=Auto (no pre-existing Submit layer) -> narrowing to CPU succeeds cleanly
    let mut auto_cpu_scene = build_scene_with_sweep(sweep.clone());
    auto_cpu_scene.study.execution_profile = Some(fullmag_ir::ExecutionProfileIR {
        schema_version: fullmag_ir::EXECUTION_PROFILE_SCHEMA.to_string(),
        profile_id: "exec:test-auto-cpu-profile".to_string(),
        version: "1".to_string(),
        description: "Test profile with Auto device default".to_string(),
        defaults: fullmag_ir::ExecutionRequestPatchIR {
            device: fullmag_ir::FieldPatch::Value(fullmag_ir::ExecutionDevice::Auto),
            ..Default::default()
        },
    });
    let req_cpu = base_submit_request(2, Partition::Standard, RequestedDevice::Cpu);
    let (_preview_cpu, pool_req_cpu) = compile_study_sweep_pool_request(&auto_cpu_scene, &req_cpu)
        .expect("CPU narrowing on Auto profile scene must compile");
    let cpu_scene_input = pool_req_cpu.tasks[0]
        .input_files
        .iter()
        .find(|f| f.remote_name == "fullmag_shard_scene.json")
        .unwrap();
    let shard_scene_cpu: SceneDocument =
        serde_json::from_str(cpu_scene_input.content_utf8.as_deref().unwrap()).unwrap();
    let mat_cpu = fullmag_ir::materialize_execution_request(
        shard_scene_cpu.study.execution_profile.clone(),
        shard_scene_cpu.study.execution_layers.clone(),
    )
    .expect("CPU narrowing must produce a valid execution request");
    assert_eq!(mat_cpu.requested.device, fullmag_ir::ExecutionDevice::Cpu);
    assert!(mat_cpu.requested.resources.gpu.is_none());

    // 3. Explicit profile device=Cpu with submit requested_device=Gpu MUST fail closed
    //    with 400 microlab_execution_intent_conflict (never silently ignore requested_device!).
    let mut cpu_profile_scene = build_scene_with_sweep(sweep.clone());
    cpu_profile_scene.study.execution_profile = Some(fullmag_ir::ExecutionProfileIR {
        schema_version: fullmag_ir::EXECUTION_PROFILE_SCHEMA.to_string(),
        profile_id: "exec:test-cpu-profile".to_string(),
        version: "1".to_string(),
        description: "Explicit CPU profile".to_string(),
        defaults: fullmag_ir::ExecutionRequestPatchIR {
            device: fullmag_ir::FieldPatch::Value(fullmag_ir::ExecutionDevice::Cpu),
            ..Default::default()
        },
    });
    let conflict_gpu = compile_study_sweep_pool_request(&cpu_profile_scene, &req_gpu)
        .expect_err("GPU submit contradicting explicit CPU profile must fail closed");
    assert_eq!(conflict_gpu.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        conflict_gpu.code.as_deref(),
        Some("microlab_execution_intent_conflict")
    );

    // 4. Explicit profile device=Gpu with submit requested_device=Cpu MUST fail closed too.
    let mut gpu_profile_scene = build_scene_with_sweep(sweep);
    gpu_profile_scene.study.execution_profile = Some(fullmag_ir::ExecutionProfileIR {
        schema_version: fullmag_ir::EXECUTION_PROFILE_SCHEMA.to_string(),
        profile_id: "exec:test-gpu-profile".to_string(),
        version: "1".to_string(),
        description: "Explicit GPU profile".to_string(),
        defaults: fullmag_ir::ExecutionRequestPatchIR {
            device: fullmag_ir::FieldPatch::Value(fullmag_ir::ExecutionDevice::Gpu),
            resources: fullmag_ir::FieldPatch::Value(fullmag_ir::ComputeResourcePatchIR {
                gpu: fullmag_ir::FieldPatch::Value(Some(fullmag_ir::GpuResourcesIR::default())),
                ..Default::default()
            }),
            ..Default::default()
        },
    });
    let conflict_cpu = compile_study_sweep_pool_request(&gpu_profile_scene, &req_cpu)
        .expect_err("CPU submit contradicting explicit GPU profile must fail closed");
    assert_eq!(conflict_cpu.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        conflict_cpu.code.as_deref(),
        Some("microlab_execution_intent_conflict")
    );
}
