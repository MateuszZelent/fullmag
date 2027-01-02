//! TDD tests for P06: execution evidence separation (`fm_get_execution`) and
//! solver stage completion (`fm_get_solver_status`).

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fullmag_application::agent_control::{
    Availability, DecimalU64, ExecutionModeCode, LiveRef, ObservationData, ObservationSource,
    ObserverPermission, PrincipalId, QualificationStatus, ReadContext, ReadError, SessionPin,
    StageMetricName, StageStopReasonCode, WarningCode, OBSERVER_AUDIENCE,
};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::agent_control::auth::{ApprovedBinding, GrantStore, Secret};
use crate::agent_control::context::resolve_bound;
use crate::agent_control::execution::get_execution;
use crate::agent_control::solver::get_solver_status;
use crate::router_v2::middleware::version;
use crate::types::{
    AcceptedLiveScalarIdentity, AppState, CurrentScalarSourceState, LiveSessionContext,
    RunManifest, RuntimeLifecycleState, ScalarRow, SessionStateResponse, StageExecutionRecord,
    StageExecutionState, StageLifecycleState,
};

fn sha256_bytes(input: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(input.as_bytes()));
    out
}

fn all_observer_permissions() -> BTreeSet<ObserverPermission> {
    ObserverPermission::ALL.into_iter().collect()
}

#[inline(never)]
fn clone_snapshot_box(snapshot: &SessionStateResponse) -> Box<SessionStateResponse> {
    Box::new(snapshot.clone())
}

#[inline(never)]
fn store_snapshot_box(slot: &mut Option<SessionStateResponse>, snapshot: Box<SessionStateResponse>) {
    *slot = Some(*snapshot);
}

#[inline(never)]
fn attach_scene_with_execution(
    snap: &mut SessionStateResponse,
    revision: u64,
    backend: &str,
    device: &str,
    precision: &str,
    mode: &str,
) {
    let mut scene = crate::router_v2::tests::sample_scene_document();
    scene.revision = revision;
    scene.study.requested_backend = backend.to_string();
    scene.study.requested_device = device.to_string();
    scene.study.requested_precision = precision.to_string();
    scene.study.requested_mode = mode.to_string();
    snap.scene_document = Some(scene);
}

async fn make_snapshot(session_id: &str) -> Box<SessionStateResponse> {
    let template = crate::router_v2::tests::test_app_state_with_live_session().await;
    let mut snap = {
        let guard = template.bound_session.current_live_state.read().await;
        clone_snapshot_box(guard.as_ref().expect("template live snapshot"))
    };
    snap.session.session_id = session_id.to_string();
    snap.session.problem_name = "PRIVATE_P06_MODEL".to_string();
    snap.session.started_at_unix_ms = 1_700_000_100_000;
    snap.session.finished_at_unix_ms = 0;
    snap.session.status = "running".to_string();
    snap.session.requested_backend = "fdm".to_string();
    snap.session.authored_requested_device = "gpu".to_string();
    snap.session.requested_device = "gpu".to_string();
    snap.session.requested_precision = "double".to_string();
    snap.session.requested_mode = "strict".to_string();
    snap.session.resolved_backend = None;
    snap.session.resolved_device = None;
    snap.session.resolved_precision = None;
    snap.session.resolved_mode = None;
    snap.session.resolved_runtime_family = None;
    snap.session.resolved_engine_id = None;
    snap.session.resolved_worker = None;
    snap.session.resolved_fallback = None;
    snap.capabilities = None;
    snap.metadata = None;
    snap.scene_document = None;
    snap.applied_script = None;
    snap.script_revision = 0;
    snap.run = None;
    snap.live_state = None;
    snap.stage_execution = None;
    snap.stage_execution_revision = 4;
    snap.latest_scalar_source = None;
    snap.clear_scalar_rows_with_cache();
    snap.engine_log.clear();
    snap.solver_profile = Default::default();
    snap.state_version = 12;
    snap
}

fn make_run(session_id: &str, run_id: &str, status: &str) -> RunManifest {
    RunManifest {
        run_id: run_id.to_string(),
        session_id: session_id.to_string(),
        status: status.to_string(),
        total_steps: 0,
        final_time: None,
        final_e_ex: None,
        final_e_demag: None,
        final_e_ext: None,
        final_e_ani: None,
        final_e_dmi: None,
        final_e_rotated_dmi: None,
        final_e_total: None,
        artifact_dir: "/secret/artifacts".to_string(),
    }
}

fn make_attempt(run_id: &str, attempt_id: &str, ownership_epoch: u64) -> AcceptedLiveScalarIdentity {
    AcceptedLiveScalarIdentity {
        run_id: run_id.to_string(),
        task_id: "task-1".to_string(),
        step_id: "relax-1".to_string(),
        case_id: "case-0".to_string(),
        attempt_id: attempt_id.to_string(),
        ownership_epoch,
    }
}

async fn register_and_issue(
    state: &Arc<AppState>,
    grants: &Arc<GrantStore>,
    session_id: &str,
    snapshot: Box<SessionStateResponse>,
) -> (Arc<LiveSessionContext>, ReadContext, LiveRef) {
    let ctx = state.new_live_session_context(64, 1_700_000_100_000);
    let epoch_counter = state
        .allocate_live_session_epoch_at_least(1)
        .expect("allocate epoch");
    ctx.current_live_session_epoch
        .store(epoch_counter, Ordering::Release);
    let session_epoch =
        crate::router_v2::handlers::sessions::current_live_session_epoch(&snapshot);
    let request_scope_epoch = format!("{}:{epoch_counter}", state.request_scope_instance_id);
    {
        let mut guard = ctx.current_live_state.write().await;
        store_snapshot_box(&mut guard, snapshot);
    }
    state.register_or_rekey_live_session(None, session_id.to_string(), ctx.clone(), true);
    let pin = SessionPin {
        api_instance_id: version::instance_id().to_string(),
        session_id: session_id.to_string(),
        session_epoch,
        request_scope_epoch,
    };
    let issued = grants
        .issue(ApprovedBinding {
            principal_id: PrincipalId::parse("codex-p06").unwrap(),
            audience: OBSERVER_AUDIENCE.to_string(),
            session_pin: pin,
            permissions: all_observer_permissions(),
            ttl: Duration::from_secs(900),
        })
        .expect("issue grant");
    let raw = issued.bearer_token.expose_str().unwrap().as_bytes().to_vec();
    let read_ctx = grants
        .authorize(&Secret::new(raw), "req-p06".to_string(), Instant::now())
        .expect("authorize");
    let bound = resolve_bound(state, grants, &read_ctx, None)
        .await
        .expect("initial bind");
    (ctx, read_ctx, bound.live_ref)
}

#[tokio::test]
async fn limit_is_not_convergence() {
    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p06"),
    ));

    // Mandatory Trial #3: GPU requested, unresolved execution, stage completed on max_steps!
    let mut snap = make_snapshot("sess-limit").await;
    snap.run = Some(make_run("sess-limit", "run-limit-1", "completed"));
    snap.stage_execution_revision = 42;
    let max_steps_stage: StageExecutionRecord = serde_json::from_value(json!({
        "stage_id": "relax-1",
        "kind": "relax",
        "status": "completed",
        "completed_step": 1000,
        "applied_time_seconds": 1.2e-9,
        "started_at_unix_ms": 1_000,
        "completed_at_unix_ms": 9_000,
        "reason": "max_steps",
        "converged": false,
        "metric": "max_torque_apm",
        "metric_name": "max_torque_apm",
        "metric_value": 0.0007,
        "threshold": 0.0001
    }))
    .expect("max_steps stage");
    let converged_stage: StageExecutionRecord = serde_json::from_value(json!({
        "stage_id": "relax-2",
        "kind": "relax",
        "status": "completed",
        "completed_step": 420,
        "applied_time_seconds": 5.0e-10,
        "started_at_unix_ms": 10_000,
        "completed_at_unix_ms": 15_500,
        "reason": "torque",
        "converged": true,
        "metric": "max_torque_apm",
        "metric_name": "max_torque_apm",
        "metric_value": 5.0e-5,
        "threshold": 1.0e-4
    }))
    .expect("converged stage");
    let torque_t_stage: StageExecutionRecord = serde_json::from_value(json!({
        "stage_id": "relax-tesla",
        "kind": "relax",
        "status": "completed",
        "completed_step": 50,
        "reason": "max_steps",
        "converged": false,
        "metric_name": "max_torque_T",
        "metric_value": 2.5e-6,
        "threshold": 1.0e-6
    }))
    .expect("torque_T stage");
    let rhs_stage: StageExecutionRecord = serde_json::from_value(json!({
        "stage_id": "relax-rhs",
        "kind": "relax",
        "status": "completed",
        "completed_step": 60,
        "reason": "max_steps",
        "converged": false,
        "metric_name": "max_rhs_norm_per_s",
        "metric_value": 3.0e5,
        "threshold": 1.0e4
    }))
    .expect("rhs stage");
    snap.stage_execution = Some(StageExecutionState {
        total_stages: 4,
        completed_stage_indexes: vec![0, 1, 2, 3],
        stages: vec![max_steps_stage, converged_stage, torque_t_stage, rhs_stage],
        stage_statuses: vec![StageLifecycleState::Completed; 4],
        active_stage_index: None,
        active_stage_kind: None,
        runtime_state: RuntimeLifecycleState::Completed,
    });

    let (ctx, read_ctx, live_ref) = register_and_issue(&state, &grants, "sess-limit", snap).await;

    // 1. Execution must NOT assert GPU execution without proof.
    let exec_obs = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("get_execution");
    let Some(ObservationData::Execution(exec)) = exec_obs.data else {
        panic!("expected ExecutionSummary");
    };
    assert_eq!(exec.requested.as_ref().unwrap().device, "gpu");
    assert!(exec.resolved.is_none());
    assert!(exec.executed.is_none());

    // 2. Omitting stage_id when no active_stage_index and >1 stages -> StageRequired!
    assert_eq!(
        get_solver_status(&state, &grants, &read_ctx, &live_ref, None)
            .await
            .err(),
        Some(ReadError::StageRequired)
    );

    // 3. Explicit max_steps stage -> converged=false, exact A/m unit & threshold, no time_to_tolerance.
    let s1_obs = get_solver_status(&state, &grants, &read_ctx, &live_ref, Some("relax-1"))
        .await
        .expect("relax-1 summary");
    assert_eq!(s1_obs.source, ObservationSource::StageExecution);
    assert_eq!(s1_obs.revision, DecimalU64::new(42));
    assert_eq!(s1_obs.availability, Availability::Available);
    let Some(ObservationData::SolverStatus(s1)) = s1_obs.data else {
        panic!("expected SolverStageSummary");
    };
    assert_eq!(s1.stage_id, "relax-1");
    assert!(!s1.converged);
    assert_eq!(s1.reason, Some(StageStopReasonCode::MaxSteps));
    assert_eq!(s1.step, Some(DecimalU64::new(1000)));
    assert_eq!(s1.time_to_tolerance_seconds, None);
    let m1 = s1.metric.expect("metric present");
    assert_eq!(m1.name, StageMetricName::MaxTorqueApm);
    assert_eq!(m1.unit, "A/m");
    assert!((m1.value.value() - 0.0007).abs() < 1e-12);
    assert!((m1.threshold.unwrap().value() - 0.0001).abs() < 1e-12);

    // 4. Genuine torque convergence -> converged=true + time_to_tolerance_seconds=5.5.
    let s2_obs = get_solver_status(&state, &grants, &read_ctx, &live_ref, Some("relax-2"))
        .await
        .expect("relax-2 summary");
    let Some(ObservationData::SolverStatus(s2)) = s2_obs.data else {
        panic!("expected SolverStageSummary");
    };
    assert!(s2.converged);
    assert_eq!(s2.reason, Some(StageStopReasonCode::Torque));
    assert!((s2.time_to_tolerance_seconds.unwrap().value() - 5.5).abs() < 1e-9);

    // 5. Distinct metrics max_torque_T (T) and max_rhs_norm_per_s (1/s) are NEVER mixed with max_torque_Apm!
    let st_obs = get_solver_status(&state, &grants, &read_ctx, &live_ref, Some("relax-tesla"))
        .await
        .expect("relax-tesla");
    let Some(ObservationData::SolverStatus(st)) = st_obs.data else {
        panic!("expected SolverStageSummary");
    };
    assert_eq!(st.metric.as_ref().unwrap().name, StageMetricName::MaxTorqueT);
    assert_eq!(st.metric.as_ref().unwrap().unit, "T");

    let sr_obs = get_solver_status(&state, &grants, &read_ctx, &live_ref, Some("relax-rhs"))
        .await
        .expect("relax-rhs");
    let Some(ObservationData::SolverStatus(sr)) = sr_obs.data else {
        panic!("expected SolverStageSummary");
    };
    assert_eq!(
        sr.metric.as_ref().unwrap().name,
        StageMetricName::MaxRhsNormPerS
    );
    assert_eq!(sr.metric.as_ref().unwrap().unit, "1/s");

    // 6. Unknown stage_id -> InvalidFilter.
    assert_eq!(
        get_solver_status(&state, &grants, &read_ctx, &live_ref, Some("no-such-stage"))
            .await
            .err(),
        Some(ReadError::InvalidFilter)
    );

    // 7. Contradictory stage record (converged=true on max_steps) -> IntegrityMismatch!
    {
        let mut guard = ctx.current_live_state.write().await;
        guard
            .as_mut()
            .unwrap()
            .stage_execution
            .as_mut()
            .unwrap()
            .stages[0]
            .converged = true;
    }
    assert!(matches!(
        get_solver_status(&state, &grants, &read_ctx, &live_ref, Some("relax-1")).await,
        Err(ReadError::IntegrityMismatch { .. })
    ));

    // 8. Metric kind/name cross-mixing (MaxTorqueApm with metric_name="max_torque_T") -> IntegrityMismatch!
    {
        let mut guard = ctx.current_live_state.write().await;
        let s0 = &mut guard
            .as_mut()
            .unwrap()
            .stage_execution
            .as_mut()
            .unwrap()
            .stages[0];
        s0.converged = false;
        s0.metric_name = Some("max_torque_T".to_string());
    }
    assert!(matches!(
        get_solver_status(&state, &grants, &read_ctx, &live_ref, Some("relax-1")).await,
        Err(ReadError::IntegrityMismatch { .. })
    ));

    // 9. HTTP 204 analog: stage_execution=None -> Unavailable + NoStageExecution; run=None -> Unavailable + NoRun.
    {
        let mut guard = ctx.current_live_state.write().await;
        guard.as_mut().unwrap().stage_execution = None;
    }
    let no_stage = get_solver_status(&state, &grants, &read_ctx, &live_ref, None)
        .await
        .expect("no stage is valid unavailable observation");
    assert_eq!(no_stage.availability, Availability::Unavailable);
    assert!(no_stage.data.is_none());
    assert!(no_stage.warnings.contains(&WarningCode::NoStageExecution));

    {
        let mut guard = ctx.current_live_state.write().await;
        guard.as_mut().unwrap().run = None;
    }
    let mut no_run_ref = live_ref.clone();
    no_run_ref.run_id = None;
    let no_run = get_solver_status(&state, &grants, &read_ctx, &no_run_ref, None)
        .await
        .expect("no run is valid unavailable observation");
    assert_eq!(no_run.availability, Availability::Unavailable);
    assert!(no_run.data.is_none());
    assert!(no_run.warnings.contains(&WarningCode::NoRun));
}

#[tokio::test]
async fn worker_started_is_not_solve() {
    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p06"),
    ));

    // O06 + O07: Worker started & waiting for limit/compute, planner resolved GPU,
    // GPU detected in metadata, but NO Solve proof -> executed MUST be None!
    let mut snap = make_snapshot("sess-worker").await;
    snap.run = Some(make_run("sess-worker", "run-w1", "waiting_for_compute"));
    snap.session.resolved_backend = Some("fem".to_string());
    snap.session.resolved_device = Some("gpu".to_string());
    snap.session.resolved_precision = Some("double".to_string());
    snap.session.resolved_mode = Some("strict".to_string());
    snap.session.resolved_runtime_family = Some("fem_gpu_mfem".to_string());
    snap.session.resolved_engine_id = Some("fem_mfem_cuda_v1".to_string());
    snap.session.resolved_worker = Some("accepted_study_worker".to_string());
    snap.metadata = Some(
        json!({
            "resolved_execution": {
                "backend": "fem",
                "device": "gpu",
                "precision": "double",
                "mode": "strict"
            },
            "execution": {
                "gpu_selection": {
                    "resolved_gpu_uuid": "GPU-1111-2222",
                    "resolved_gpu_name": "NVIDIA RTX 4090"
                }
            }
        })
        .into(),
    );
    snap.latest_scalar_source = Some(CurrentScalarSourceState {
        public_source: None,
        accepted_live_identity: None,
        active_live_identity: Some(make_attempt("run-w1", "att-w1", 1)),
        series: None,
    });
    snap.stage_execution = Some(StageExecutionState {
        total_stages: 1,
        completed_stage_indexes: vec![],
        stages: vec![serde_json::from_value(json!({
            "stage_id": "relax-1",
            "kind": "relax",
            "status": "pending"
        }))
        .unwrap()],
        stage_statuses: vec![StageLifecycleState::Pending],
        active_stage_index: Some(0),
        active_stage_kind: Some("relax".to_string()),
        runtime_state: RuntimeLifecycleState::WaitingForCompute,
    });

    let (ctx, read_ctx, live_ref) = register_and_issue(&state, &grants, "sess-worker", snap).await;

    let obs = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("get_execution on waiting worker");
    assert_eq!(obs.source, ObservationSource::ExecutionIdentity);
    assert_eq!(obs.availability, Availability::Partial);
    let Some(ObservationData::Execution(exec)) = obs.data else {
        panic!("expected ExecutionSummary");
    };
    // Planner resolved FEM GPU, yet executed MUST stay None!
    let resolved = exec.resolved.as_ref().expect("complete planner resolution");
    assert_eq!(resolved.backend, "fem");
    assert_eq!(resolved.discretization, "fem");
    assert_eq!(resolved.device, "gpu");
    assert_eq!(resolved.runtime_family.as_deref(), Some("fem_gpu_mfem"));
    assert_eq!(resolved.engine_id.as_deref(), Some("fem_mfem_cuda_v1"));
    assert_eq!(resolved.worker_kind.as_deref(), Some("accepted_study_worker"));

    assert!(exec.executed.is_none(), "GPU detection/resolution never proves execution");
    assert_eq!(exec.evidence.worker_lifecycle_state, "waiting_for_compute");
    assert!(!exec.evidence.solve_started_proof);
    assert!(!exec.evidence.attempt_bound_proof);
    assert!(exec
        .evidence
        .missing_evidence
        .contains(&WarningCode::WorkerStartedSolveUnconfirmed));
    assert!(exec
        .evidence
        .missing_evidence
        .contains(&WarningCode::ExecutionUnverified));
    assert_eq!(exec.qualification.status, QualificationStatus::Unknown);

    // Even when a physical scalar step arrives for att-w1 WITHOUT an attempt-bound
    // realization proof, solve_started_proof becomes true while executed STILL stays None!
    {
        let mut guard = ctx.current_live_state.write().await;
        let s = guard.as_mut().unwrap();
        s.run.as_mut().unwrap().status = "running".to_string();
        s.stage_execution.as_mut().unwrap().runtime_state = RuntimeLifecycleState::Running;
        s.stage_execution.as_mut().unwrap().stages[0].status = StageLifecycleState::Running;
        s.stage_execution.as_mut().unwrap().stages[0].applied_step = Some(12);
        s.latest_scalar_source
            .as_mut()
            .unwrap()
            .accepted_live_identity = Some(make_attempt("run-w1", "att-w1", 1));
        let row: ScalarRow = serde_json::from_value(json!({
            "kind": "physical_observation",
            "step": 12,
            "time": 1.2e-11,
            "solver_dt": 1e-12,
            "mx": 1.0, "my": 0.0, "mz": 0.0,
            "e_ex": 0.0, "e_demag": 0.0, "e_ext": 0.0, "e_total": 0.0,
            "max_dm_dt": 1e3, "max_h_eff": 1e4, "max_h_demag": 1e3
        }))
        .unwrap();
        s.upsert_scalar_row_with_cache(row);
    }

    let obs_running = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("get_execution after accepted step");
    let Some(ObservationData::Execution(exec_running)) = obs_running.data else {
        panic!("expected ExecutionSummary");
    };
    assert!(exec_running.evidence.solve_started_proof);
    assert!(!exec_running.evidence.attempt_bound_proof);
    assert!(
        exec_running.executed.is_none(),
        "scalar acceptance alone does not prove GPU realization without attempt-bound execution proof"
    );
    assert!(exec_running
        .evidence
        .missing_evidence
        .contains(&WarningCode::ExecutionUnverified));
}

#[tokio::test]
async fn partial_resolution_is_unknown() {
    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p06"),
    ));

    // Case 1: Only backend + device resolved; precision + mode missing -> resolved MUST be None!
    let mut snap = make_snapshot("sess-partial").await;
    snap.run = Some(make_run("sess-partial", "run-p1", "running"));
    snap.session.resolved_backend = Some("fdm".to_string());
    snap.session.resolved_device = Some("gpu".to_string());
    snap.session.resolved_precision = None;
    snap.session.resolved_mode = None;

    let (ctx, read_ctx, live_ref) = register_and_issue(&state, &grants, "sess-partial", snap).await;

    let obs = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("partial resolution returns Partial observation");
    assert_eq!(obs.availability, Availability::Partial);
    let Some(ObservationData::Execution(exec)) = obs.data else {
        panic!("expected ExecutionSummary");
    };
    assert!(exec.resolved.is_none());
    assert!(exec.executed.is_none());
    assert!(exec
        .evidence
        .missing_evidence
        .contains(&WarningCode::ResolutionIncomplete));

    // Case 2: All 4 session fields present, but metadata["resolved_execution"] disagrees -> resolved MUST be None!
    {
        let mut guard = ctx.current_live_state.write().await;
        let s = guard.as_mut().unwrap();
        s.session.resolved_precision = Some("double".to_string());
        s.session.resolved_mode = Some("strict".to_string());
        s.metadata = Some(
            json!({
                "resolved_execution": {
                    "backend": "fdm",
                    "device": "cpu",
                    "precision": "double",
                    "mode": "strict"
                }
            })
            .into(),
        );
    }
    let obs_div = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("divergent metadata returns Partial");
    let Some(ObservationData::Execution(exec_div)) = obs_div.data else {
        panic!("expected ExecutionSummary");
    };
    assert!(exec_div.resolved.is_none());
    assert!(exec_div
        .evidence
        .missing_evidence
        .contains(&WarningCode::ResolutionIncomplete));

    // Case 3: Concrete-looking resolved_device = "auto" or non-canonical mode ("relax")
    // fails closed -> resolved MUST be None!
    {
        let mut guard = ctx.current_live_state.write().await;
        let s = guard.as_mut().unwrap();
        s.session.resolved_device = Some("auto".to_string());
        s.metadata = None;
    }
    let obs_auto = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("auto in resolved_device fails closed");
    let Some(ObservationData::Execution(exec_auto)) = obs_auto.data else {
        panic!("expected ExecutionSummary");
    };
    assert!(exec_auto.resolved.is_none());
    assert!(exec_auto
        .evidence
        .missing_evidence
        .contains(&WarningCode::ResolutionIncomplete));

    {
        let mut guard = ctx.current_live_state.write().await;
        let s = guard.as_mut().unwrap();
        s.session.resolved_device = Some("gpu".to_string());
        s.session.resolved_mode = Some("relax".to_string());
    }
    let obs_bad_mode = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("non-canonical mode 'relax' fails closed");
    let Some(ObservationData::Execution(exec_bad_mode)) = obs_bad_mode.data else {
        panic!("expected ExecutionSummary");
    };
    assert!(exec_bad_mode.resolved.is_none());
    assert!(exec_bad_mode
        .evidence
        .missing_evidence
        .contains(&WarningCode::ResolutionIncomplete));
}

#[tokio::test]
async fn auto_and_launcher_override_survive() {
    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p06"),
    ));

    // R12a: Authored != requested WITHOUT canonical `runtime_device_override` provenance
    // MUST NOT guess `launcher_override = Some(true)` (stays `None`)!
    let mut snap_no_prov = make_snapshot("sess-auto-no-prov").await;
    attach_scene_with_execution(&mut snap_no_prov, 3, "auto", "auto", "double", "strict");
    snap_no_prov.session.authored_requested_device = "auto".to_string();
    snap_no_prov.session.requested_backend = "fem".to_string();
    snap_no_prov.session.requested_device = "gpu".to_string();
    snap_no_prov.session.requested_precision = "double".to_string();
    snap_no_prov.session.requested_mode = "strict".to_string();
    let (_, rc_no_prov, lr_no_prov) =
        register_and_issue(&state, &grants, "sess-auto-no-prov", snap_no_prov).await;
    let obs_no_prov = get_execution(&state, &grants, &rc_no_prov, &lr_no_prov)
        .await
        .expect("get_execution without override provenance");
    let Some(ObservationData::Execution(exec_no_prov)) = obs_no_prov.data else {
        panic!("expected ExecutionSummary");
    };
    assert_eq!(
        exec_no_prov.requested.as_ref().unwrap().launcher_override,
        None,
        "authored != requested alone must NEVER guess launcher_override"
    );

    // R12b: Real ProblemIR from the canonical FEM fixture with canonical
    // `runtime_device_override` (`source == "managed_launcher"`) projected
    // through `launcher_device_override_from_problem` -> `launcher_override = Some(true)`!
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/runtime/accepted-fem-preparation-run-v2.json"
    ))
    .expect("canonical FEM fixture");
    let catalog: fullmag_plan::StudyProblemCatalog =
        serde_json::from_value(fixture["study_problem_catalog"].clone())
            .expect("canonical study problem catalog");
    let plain_problem = catalog.entries()[0].problem().clone();
    let mut overridden_problem = plain_problem.clone();
    overridden_problem
        .problem_meta
        .runtime_metadata
        .insert(
            "runtime_device_override".to_string(),
            json!({ "device": "gpu", "source": "managed_launcher" }),
        );
    let override_prov =
        crate::live_accepted_projection::launcher_device_override_from_problem(&overridden_problem);
    assert!(override_prov.overridden);

    let mut snap = make_snapshot("sess-auto").await;
    attach_scene_with_execution(&mut snap, 3, "auto", "auto", "double", "strict");
    snap.session.authored_requested_device = "auto".to_string();
    snap.session.requested_backend = "fem".to_string();
    snap.session.requested_device = "gpu".to_string();
    snap.session.requested_precision = "double".to_string();
    snap.session.requested_mode = "strict".to_string();
    snap.session.resolved_backend = Some("fem".to_string());
    snap.session.resolved_device = Some("gpu".to_string());
    snap.session.resolved_precision = Some("double".to_string());
    snap.session.resolved_mode = Some("strict".to_string());
    snap.accepted_projection_evidence.launcher_device_override = Some(override_prov);
    snap.session.resolved_fallback = Some(fullmag_runner::ResolvedFallback {
        occurred: true,
        original_engine: "fem_mfem_gpu_v1".to_string(),
        fallback_engine: "fem_mfem_gpu_safe".to_string(),
        reason: "preconditioner_unavailable".to_string(),
        message: "PRIVATE_FALLBACK_FREE_TEXT_MUST_NOT_LEAK".to_string(),
    });

    let (_ctx, read_ctx, live_ref) = register_and_issue(&state, &grants, "sess-auto", snap).await;

    let obs = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("get_execution");
    let Some(ObservationData::Execution(exec)) = obs.data else {
        panic!("expected ExecutionSummary");
    };
    let authored = exec.authored.as_ref().expect("authored tier");
    assert_eq!(authored.backend, "auto");
    assert_eq!(authored.device, "auto");
    assert_eq!(
        authored.intent_source.as_deref(),
        Some("scene.study.requested_execution")
    );

    let requested = exec.requested.as_ref().expect("requested tier");
    assert_eq!(requested.backend, "fem");
    assert_eq!(requested.device, "gpu");
    assert_eq!(requested.launcher_override, Some(true));

    let fb = exec.fallback.as_ref().expect("fallback record");
    assert!(fb.occurred);
    assert_eq!(fb.original_engine, "fem_mfem_gpu_v1");
    assert_eq!(fb.fallback_engine, "fem_mfem_gpu_safe");
    assert_eq!(fb.reason_code, "preconditioner_unavailable");
    let wire = serde_json::to_string(&exec).unwrap();
    assert!(!wire.contains("PRIVATE_FALLBACK_FREE_TEXT_MUST_NOT_LEAK"));

    // Verify all 4 realizations (FDM CPU, FDM GPU, FEM CPU, FEM GPU) stay strictly distinct,
    // carry explicit `launcher_override = Some(false)` from canonical ProblemIR without override,
    // and never promote contract data into scientific qualification.
    let no_override_prov =
        crate::live_accepted_projection::launcher_device_override_from_problem(&plain_problem);
    assert!(!no_override_prov.overridden);

    for (idx, (backend, device)) in [
        ("fdm", "cpu"),
        ("fdm", "gpu"),
        ("fem", "cpu"),
        ("fem", "gpu"),
    ]
    .into_iter()
    .enumerate()
    {
        let sid = format!("lane-{idx}-{backend}-{device}");
        let mut s = make_snapshot(&sid).await;
        attach_scene_with_execution(&mut s, 1, backend, device, "double", "strict");
        s.session.authored_requested_device = device.to_string();
        s.session.requested_backend = backend.to_string();
        s.session.requested_device = device.to_string();
        s.session.resolved_backend = Some(backend.to_string());
        s.session.resolved_device = Some(device.to_string());
        s.session.resolved_precision = Some("double".to_string());
        s.session.resolved_mode = Some("strict".to_string());
        s.accepted_projection_evidence.launcher_device_override = Some(no_override_prov.clone());

        let (_, rc, lr) = register_and_issue(&state, &grants, &sid, s).await;
        let lane_obs = get_execution(&state, &grants, &rc, &lr)
            .await
            .expect("lane execution summary");
        let Some(ObservationData::Execution(le)) = lane_obs.data else {
            panic!("expected ExecutionSummary");
        };
        assert_eq!(le.requested.as_ref().unwrap().launcher_override, Some(false));
        let res = le.resolved.as_ref().expect("resolved lane");
        assert_eq!(res.backend, backend);
        assert_eq!(res.discretization, backend);
        assert_eq!(res.device, device);
        assert!(le.executed.is_none());
        assert_eq!(le.qualification.status, QualificationStatus::Unknown);
    }
}

fn make_real_fdm_gpu_capabilities() -> fullmag_runner::BackendCapabilities {
    fullmag_runner::BackendCapabilities {
        engine_id: fullmag_runner::RuntimeEngineId::FdmCuda,
        capability_profile_version: "test".to_string(),
        supported_terms: Vec::new(),
        term_scopes: std::collections::BTreeMap::new(),
        feature_capabilities: std::collections::BTreeMap::new(),
        supported_demag_realizations: Vec::new(),
        preview_quantities: vec!["m".to_string()],
        snapshot_quantities: Vec::new(),
        scalar_outputs: vec!["E_total".to_string()],
        resolved_quantity_registry: Some(
            fullmag_runner::ResolvedQuantityProviderRegistry::from_resolved_plan(
                "fdm_cuda",
                "double",
                ["m"],
                ["E_total"],
            ),
        ),
        approximate_operators: Vec::new(),
        supports_frequency_response: false,
        supports_coupled_magnetoelastic_quasistatic: false,
        supports_coupled_magnetoelastic_elastodynamic: false,
        supports_frequency_domain_elastodynamics: false,
        supports_coupled_eigenmodes: false,
        supports_lossy_fallback_override: false,
    }
}

#[tokio::test]
async fn wrong_attempt_is_rejected() {
    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p06"),
    ));

    let mut snap = make_snapshot("sess-attempt").await;
    snap.run = Some(make_run("sess-attempt", "run-att-1", "running"));
    snap.session.resolved_backend = Some("fdm".to_string());
    snap.session.resolved_device = Some("gpu".to_string());
    snap.session.resolved_precision = Some("double".to_string());
    snap.session.resolved_mode = Some("strict".to_string());
    snap.latest_scalar_source = Some(CurrentScalarSourceState {
        public_source: None,
        accepted_live_identity: None,
        active_live_identity: Some(make_attempt("run-att-1", "att-2", 5)),
        series: None,
    });
    // R11: Synthetic metadata["execution_proof"] MUST BE IGNORED, AND a stale
    // process-local AcceptedExecutionProof for att-1 / epoch=4 MUST BE REJECTED!
    snap.metadata = Some(
        json!({
            "execution_proof": {
                "run_id": "run-att-1",
                "attempt_id": "att-2",
                "ownership_epoch": 5,
                "solve_started": true,
                "backend": "fdm",
                "device": "gpu",
                "precision": "double",
                "mode": "strict",
                "device_identity": "cuda:0"
            }
        })
        .into(),
    );
    snap.accepted_projection_evidence.execution_proof =
        crate::live_accepted_projection::build_accepted_execution_proof_from_capabilities(
            "run-att-1",
            "task-1",
            "relax-1",
            "att-1",
            4,
            &make_real_fdm_gpu_capabilities(),
            fullmag_ir::ExecutionMode::Strict,
            Some("cuda:0".to_string()),
            "accepted_live_observation",
        );
    snap.stage_execution = Some(StageExecutionState {
        total_stages: 1,
        completed_stage_indexes: vec![],
        stages: vec![serde_json::from_value(json!({
            "stage_id": "relax-1",
            "kind": "relax",
            "status": "running"
        }))
        .unwrap()],
        stage_statuses: vec![StageLifecycleState::Running],
        active_stage_index: Some(0),
        active_stage_kind: Some("relax".to_string()),
        runtime_state: RuntimeLifecycleState::Running,
    });

    let (ctx, read_ctx, live_ref) = register_and_issue(&state, &grants, "sess-attempt", snap).await;

    // 1. Caller presenting wrong expected attempt_id -> AttemptChanged on both execution & solver!
    let mut wrong_ref = live_ref.clone();
    wrong_ref.attempt_id = Some("att-1".to_string());
    assert_eq!(
        get_execution(&state, &grants, &read_ctx, &wrong_ref)
            .await
            .err(),
        Some(ReadError::AttemptChanged)
    );
    assert_eq!(
        get_solver_status(&state, &grants, &read_ctx, &wrong_ref, Some("relax-1"))
            .await
            .err(),
        Some(ReadError::AttemptChanged)
    );

    // 2. Stale process-local proof (att-1) AND forged metadata["execution_proof"] (att-2)
    // BOTH MUST FAIL CLOSED -> executed MUST stay None!
    let stale_proof_obs = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("stale execution_proof yields Partial with executed=None");
    assert_eq!(stale_proof_obs.availability, Availability::Partial);
    let Some(ObservationData::Execution(stale_exec)) = stale_proof_obs.data else {
        panic!("expected ExecutionSummary");
    };
    assert!(stale_exec.executed.is_none());
    assert!(!stale_exec.evidence.attempt_bound_proof);
    assert!(stale_exec
        .evidence
        .missing_evidence
        .contains(&WarningCode::ExecutionUnverified));

    // 3. Matching real process-local proof for (run-att-1, att-2, epoch=5) -> executed=Some(...) + Available!
    {
        let mut guard = ctx.current_live_state.write().await;
        let s = guard.as_mut().unwrap();
        s.metadata = None;
        s.accepted_projection_evidence.execution_proof =
            crate::live_accepted_projection::build_accepted_execution_proof_from_capabilities(
                "run-att-1",
                "task-1",
                "relax-1",
                "att-2",
                5,
                &make_real_fdm_gpu_capabilities(),
                fullmag_ir::ExecutionMode::Strict,
                Some("cuda:0".to_string()),
                "accepted_live_observation",
            );
    }
    let verified_obs = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("matching attempt-bound proof succeeds");
    assert_eq!(verified_obs.availability, Availability::Available);
    assert!(verified_obs.warnings.is_empty());
    let Some(ObservationData::Execution(verified)) = verified_obs.data else {
        panic!("expected ExecutionSummary");
    };
    let executed = verified.executed.as_ref().expect("executed tier proven");
    assert_eq!(executed.backend, "fdm");
    assert_eq!(executed.discretization, "fdm");
    assert_eq!(executed.device, "gpu");
    assert_eq!(executed.precision, "double");
    assert_eq!(executed.mode, ExecutionModeCode::Strict);
    assert_eq!(executed.attempt_id, "att-2");
    assert_eq!(executed.device_identity.as_deref(), Some("cuda:0"));
    assert!(verified.evidence.solve_started_proof);
    assert!(verified.evidence.attempt_bound_proof);
    assert_eq!(
        verified.evidence.proof_source.as_deref(),
        Some("accepted_live_observation")
    );
    assert!(verified.evidence.missing_evidence.is_empty());
}

#[tokio::test]
async fn completed_terminal_run_preserves_solve_started_proof() {
    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p06-r11"),
    ));

    // Exact terminal transition state produced by `live_accepted_projection.rs:6367`:
    // `accepted_live_identity` and `active_live_identity` are cleared to `None`,
    // while `public_source` and `series` remain pinned to the final terminal attempt.
    let mut snap = make_snapshot("sess-r11-terminal").await;
    snap.run = Some(make_run("sess-r11-terminal", "run-r11", "completed"));
    snap.session.resolved_backend = Some("fdm".to_string());
    snap.session.resolved_device = Some("gpu".to_string());
    snap.session.resolved_precision = Some("double".to_string());
    snap.session.resolved_mode = Some("strict".to_string());
    snap.stage_execution = Some(StageExecutionState {
        total_stages: 1,
        completed_stage_indexes: vec![0],
        stages: vec![serde_json::from_value(json!({
            "stage_id": "relax-1",
            "kind": "relax",
            "status": "completed",
            "completed_step": 42,
            "reason": "torque",
            "converged": true
        }))
        .unwrap()],
        stage_statuses: vec![StageLifecycleState::Completed],
        active_stage_index: None,
        active_stage_kind: None,
        runtime_state: RuntimeLifecycleState::Completed,
    });
    let row: ScalarRow = serde_json::from_value(json!({
        "kind": "physical_observation",
        "step": 42,
        "time": 4.2e-11,
        "solver_dt": 1.0e-12,
        "mx": 1.0, "my": 0.0, "mz": 0.0,
        "e_ex": 0.0, "e_demag": 0.0, "e_ext": 0.0, "e_total": 0.0,
        "max_dm_dt": 1e2, "max_h_eff": 1e4, "max_h_demag": 1e3
    }))
    .unwrap();
    snap.upsert_scalar_row_with_cache(row);
    snap.scalar_revision = 3;

    let (ctx, read_ctx, _) = register_and_issue(&state, &grants, "sess-r11-terminal", snap).await;
    {
        let mut guard = ctx.current_live_state.write().await;
        let s = guard.as_mut().unwrap();
        let id = make_attempt("run-r11", "att-r11", 2);
        s.latest_scalar_source = Some(CurrentScalarSourceState {
            public_source: Some(crate::schemas::scalars::ScalarObservationSource {
                session_id: "sess-r11-terminal".to_string(),
                run_id: "run-r11".to_string(),
                request_scope_epoch: read_ctx.session_pin.request_scope_epoch.clone(),
                source_step: 42,
                scalar_revision: 3,
            }),
            accepted_live_identity: None,
            active_live_identity: None,
            series: Some(crate::types::CurrentScalarSeries {
                identity: id,
                row_revisions: vec![3],
            }),
        });
    }
    let live_ref = resolve_bound(&state, &grants, &read_ctx, None)
        .await
        .expect("bind terminal")
        .live_ref;
    assert_eq!(live_ref.attempt_id.as_deref(), Some("att-r11"));

    // 1. Even with only terminal scalar series (no full executed lane proof yet),
    // `solve_started_proof` MUST stay `true` (never regress to WorkerStartedSolveUnconfirmed).
    let obs = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("terminal execution observation");
    let Some(ObservationData::Execution(exec)) = obs.data else {
        panic!("expected ExecutionSummary");
    };
    assert!(exec.evidence.solve_started_proof);
    assert_eq!(
        exec.evidence.proof_source.as_deref(),
        Some("accepted_terminal_scalar")
    );
    assert!(!exec
        .evidence
        .missing_evidence
        .contains(&WarningCode::WorkerStartedSolveUnconfirmed));
    assert!(exec.executed.is_none());

    // 2. With terminal state provenance proof attached via real projection helper,
    // `executed` is populated and `Availability::Available` is reached.
    {
        let mut guard = ctx.current_live_state.write().await;
        guard
            .as_mut()
            .unwrap()
            .accepted_projection_evidence
            .execution_proof =
            crate::live_accepted_projection::build_accepted_execution_proof_from_capabilities(
                "run-r11",
                "task-1",
                "relax-1",
                "att-r11",
                2,
                &make_real_fdm_gpu_capabilities(),
                fullmag_ir::ExecutionMode::Strict,
                None,
                "accepted_terminal_state_provenance",
            );
    }
    let obs_proven = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("terminal proven execution observation");
    assert_eq!(obs_proven.availability, Availability::Available);
    let Some(ObservationData::Execution(exec_proven)) = obs_proven.data else {
        panic!("expected ExecutionSummary");
    };
    assert!(exec_proven.executed.is_some());
    assert!(exec_proven.evidence.solve_started_proof);
    assert!(exec_proven.evidence.attempt_bound_proof);
    assert_eq!(
        exec_proven.evidence.proof_source.as_deref(),
        Some("accepted_terminal_state_provenance")
    );
}

#[tokio::test]
async fn preflight_limit_approval_projects_awaiting_limit_confirmation() {
    use crate::resource_limit_approval::{
        decide_limit_approval, find_active_preflight_limit_approval_at,
        record_or_reuse_limit_approval, LimitApprovalBinding, LimitApprovalPhase,
        LimitApprovalRequest, LimitApprovalStatus, LimitDecisionAction,
    };
    use crate::resource_limits::{LimitEnforcement, LimitId, LimitUnit, LimitWarning, LimitsPolicy};

    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p06-r13"),
    ));

    let temp_dir = tempfile::tempdir().expect("tempdir for workspace limit db");
    let db_path = temp_dir.path().join("workspace.db");
    let policy = LimitsPolicy::load(&db_path).expect("load default limits policy");

    let run_id = fullmag_application::RunId::parse("run-limit-gate").unwrap();
    let task_id = fullmag_application::TaskId::parse("task-limit-gate").unwrap();
    let attempt_id = fullmag_application::AttemptId::parse("att-limit-gate").unwrap();
    let ownership_epoch = fullmag_application::OwnershipEpoch::new(3).unwrap();
    let claim_id = fullmag_application::ClaimIdentity {
        run_id: run_id.clone(),
        task_id: task_id.clone(),
        attempt_id: attempt_id.clone(),
        ownership_epoch,
        lease_token: fullmag_application::LeaseToken::parse("lease-limit-gate-token").unwrap(),
    };

    // 1. Real worker preflight producer writes AwaitingLimitConfirmation to workspace SQLite.
    let recorded = record_or_reuse_limit_approval(
        &db_path,
        LimitApprovalRequest {
            session_id: "sess-r13-limit".to_string(),
            claim: claim_id.clone(),
            phase: LimitApprovalPhase::Preflight,
            generation_id: None,
            policy_revision: policy.revision,
            warnings: vec![LimitWarning {
                limit_id: LimitId::SourceCaptureBytes,
                label: "Source capture bytes".to_string(),
                unit: LimitUnit::Bytes,
                enforcement_mode: LimitEnforcement::WarnAndAsk,
                required_value: 200_000_000,
                threshold_value: 100_000_000,
                available_value: None,
                setting_value: Some(250_000_000),
            }],
            result_preserved: None,
        },
    )
    .expect("record real preflight limit approval");
    assert_eq!(recorded.status, LimitApprovalStatus::AwaitingLimitConfirmation);

    // 2. Real background-projector helper reads workspace SQLite into process-local memory.
    let projected = find_active_preflight_limit_approval_at(
        &db_path,
        "sess-r13-limit",
        &run_id,
        task_id.as_str(),
        attempt_id.as_str(),
        ownership_epoch.value(),
    )
    .expect("project active preflight approval")
    .expect("active preflight approval must be found");
    assert_eq!(projected.approval_id, recorded.id);
    assert_eq!(projected.status, LimitApprovalStatus::AwaitingLimitConfirmation);

    let mut snap = make_snapshot("sess-r13-limit").await;
    snap.run = Some(make_run("sess-r13-limit", "run-limit-gate", "running"));
    snap.session.resolved_backend = Some("fem".to_string());
    snap.session.resolved_device = Some("gpu".to_string());
    snap.session.resolved_precision = Some("double".to_string());
    snap.session.resolved_mode = Some("strict".to_string());
    snap.stage_execution = Some(StageExecutionState {
        total_stages: 1,
        completed_stage_indexes: vec![],
        stages: vec![serde_json::from_value(json!({
            "stage_id": "relax-1",
            "kind": "relax",
            "status": "running"
        }))
        .unwrap()],
        stage_statuses: vec![StageLifecycleState::Running],
        active_stage_index: Some(0),
        active_stage_kind: Some("relax".to_string()),
        runtime_state: RuntimeLifecycleState::Running,
    });
    snap.accepted_projection_evidence.active_limit_approval = Some(projected);

    let (ctx, read_ctx, live_ref) = register_and_issue(&state, &grants, "sess-r13-limit", snap).await;

    // 3. fm_get_execution reads ONLY in-memory projected state -> reports
    // "awaiting_limit_confirmation" with solve_started_proof=false, distinct from waiting_for_compute!
    let obs = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("get_execution while awaiting limit confirmation");
    let Some(ObservationData::Execution(exec)) = obs.data else {
        panic!("expected ExecutionSummary");
    };
    assert_eq!(
        exec.evidence.worker_lifecycle_state,
        "awaiting_limit_confirmation"
    );
    assert!(!exec.evidence.solve_started_proof);
    assert!(exec.executed.is_none());
    assert!(exec
        .evidence
        .missing_evidence
        .contains(&WarningCode::WorkerStartedSolveUnconfirmed));

    // 4. Real user approval (`decide_limit_approval` ContinueOnce) clears the projected gate.
    let binding = LimitApprovalBinding {
        session_id: "sess-r13-limit".to_string(),
        claim: claim_id,
        phase: LimitApprovalPhase::Preflight,
        generation_id: None,
    };
    let decided = decide_limit_approval(
        &db_path,
        &binding,
        &recorded.id,
        recorded.revision,
        LimitDecisionAction::ContinueOnce,
    )
    .expect("approve limit gate");
    assert_eq!(decided.resource.status, LimitApprovalStatus::Approved);

    let after_decision = find_active_preflight_limit_approval_at(
        &db_path,
        "sess-r13-limit",
        &run_id,
        task_id.as_str(),
        attempt_id.as_str(),
        ownership_epoch.value(),
    )
    .expect("re-project after approval");
    assert!(after_decision.is_none());

    {
        let mut guard = ctx.current_live_state.write().await;
        guard
            .as_mut()
            .unwrap()
            .accepted_projection_evidence
            .active_limit_approval = after_decision;
    }
    let obs_after = get_execution(&state, &grants, &read_ctx, &live_ref)
        .await
        .expect("get_execution after approval");
    let Some(ObservationData::Execution(exec_after)) = obs_after.data else {
        panic!("expected ExecutionSummary");
    };
    assert_eq!(exec_after.evidence.worker_lifecycle_state, "running");
}
