//! TDD tests for P04: session, epoch, and revision pin enforcement + inert `fm_get_session`.

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use fullmag_application::agent_control::{
    Availability, DecimalU64, LiveRef, ObservationData, ObservationSource, ObserverPermission,
    PrincipalId, ReadContext, ReadError, RevisionSet, SessionPin, WarningCode, MAX_STAGE_IDS,
    OBSERVER_AUDIENCE,
};
use sha2::{Digest, Sha256};
use tokio::sync::Barrier;

use crate::agent_control::auth::{ApprovedBinding, GrantStore, Secret};
use crate::agent_control::context::{extract_live_ref, resolve_bound};
use crate::agent_control::session::{get_session, summarize_session, OBSERVER_CATALOG_VERSION};
use crate::router_v2::middleware::version;
use crate::schemas::status::SessionConnectivity;
use crate::types::{
    AcceptedLiveScalarIdentity, AppState, AppliedScriptSnapshot, CurrentScalarSeries,
    CurrentScalarSourceState, EngineLogEntry, LiveSessionContext, LiveState, RunManifest,
    RuntimeLifecycleState, ScalarRow, SessionStateResponse, StageExecutionRecord,
    StageExecutionState, StageLifecycleState, StepUpdateView,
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
fn attach_sample_scene(snap: &mut SessionStateResponse, revision: u64) {
    let mut scene = crate::router_v2::tests::sample_scene_document();
    scene.revision = revision;
    snap.scene_document = Some(scene);
}

#[inline(never)]
fn store_snapshot_box(slot: &mut Option<SessionStateResponse>, snapshot: Box<SessionStateResponse>) {
    *slot = Some(*snapshot);
}

async fn make_snapshot(
    session_id: &str,
    problem_name: &str,
    started_at_unix_ms: u128,
) -> Box<SessionStateResponse> {
    let template = crate::router_v2::tests::test_app_state_with_live_session().await;
    let mut snap = {
        let guard = template.bound_session.current_live_state.read().await;
        clone_snapshot_box(guard.as_ref().expect("template live snapshot"))
    };
    snap.session.session_id = session_id.to_string();
    snap.session.problem_name = problem_name.to_string();
    snap.session.started_at_unix_ms = started_at_unix_ms;
    snap.session.finished_at_unix_ms = 0;
    snap.session.status = "running".to_string();
    snap.session.script_path = "/secret/user/path/private_script.py".to_string();
    snap.session.session_dir = "/secret/user/path/session_dir".to_string();
    snap.session.artifact_dir = "/secret/user/path/artifacts".to_string();
    snap.scene_document = None;
    snap.applied_script = None;
    snap.script_revision = 0;
    snap.run = None;
    snap.live_state = None;
    snap.stage_execution = None;
    snap.latest_scalar_source = None;
    snap.clear_scalar_rows_with_cache();
    snap.engine_log.clear();
    snap.solver_profile = Default::default();
    snap.state_version = 10;
    snap
}

fn make_stage_record(stage_id: Option<&str>, status: StageLifecycleState) -> StageExecutionRecord {
    serde_json::from_value(serde_json::json!({
        "stage_id": stage_id,
        "kind": "relax",
        "status": status.as_str(),
    }))
    .expect("valid stage record")
}

async fn register_live_session(
    state: &Arc<AppState>,
    session_id: &str,
    snapshot: Box<SessionStateResponse>,
    make_current: bool,
) -> (Arc<LiveSessionContext>, SessionPin) {
    let ctx = state.new_live_session_context(64, 1_700_000_000_000);
    let epoch_counter = state
        .allocate_live_session_epoch_at_least(1)
        .expect("allocate live session epoch");
    ctx.current_live_session_epoch
        .store(epoch_counter, Ordering::Release);
    let session_epoch =
        crate::router_v2::handlers::sessions::current_live_session_epoch(&snapshot);
    let request_scope_epoch = format!("{}:{epoch_counter}", state.request_scope_instance_id);
    {
        let mut guard = ctx.current_live_state.write().await;
        store_snapshot_box(&mut guard, snapshot);
    }
    state.register_or_rekey_live_session(None, session_id.to_string(), ctx.clone(), make_current);
    let pin = SessionPin {
        api_instance_id: version::instance_id().to_string(),
        session_id: session_id.to_string(),
        session_epoch,
        request_scope_epoch,
    };
    (ctx, pin)
}

fn issue_context(grants: &GrantStore, pin: SessionPin) -> ReadContext {
    let issued = grants
        .issue(ApprovedBinding {
            principal_id: PrincipalId::parse("codex-observer").unwrap(),
            audience: OBSERVER_AUDIENCE.to_string(),
            session_pin: pin,
            permissions: all_observer_permissions(),
            ttl: Duration::from_secs(900),
        })
        .expect("issue observer grant");
    let raw = issued.bearer_token.expose_str().unwrap().as_bytes().to_vec();
    grants
        .authorize(&Secret::new(raw), "req-p04".to_string(), Instant::now())
        .expect("authorize freshly issued grant")
}

fn is_safe_operation_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 || !bytes[0].is_ascii_lowercase() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-'))
}

#[tokio::test]
async fn explicit_target_survives_tab_switch() {
    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p04"),
    ));

    // Register similarly named sessions + non-ASCII/special-char session.
    let mut snap_a = make_snapshot("sim-relax", "TOP_SECRET_ALPHA_NAME", 1_700_000_001_000).await;
    attach_sample_scene(&mut snap_a, 7);
    snap_a.stage_execution = Some(StageExecutionState {
        total_stages: 2,
        completed_stage_indexes: vec![0],
        stages: vec![
            make_stage_record(Some("relax-a0"), StageLifecycleState::Completed),
            make_stage_record(Some("relax-a1"), StageLifecycleState::Running),
        ],
        stage_statuses: vec![StageLifecycleState::Completed, StageLifecycleState::Running],
        active_stage_index: Some(1),
        active_stage_kind: Some("relax".to_string()),
        runtime_state: RuntimeLifecycleState::Running,
    });

    let mut snap_b = make_snapshot("sim-relax-2", "OTHER_TAB_BETA_NAME", 1_700_000_002_000).await;
    snap_b.stage_execution = Some(StageExecutionState {
        total_stages: 1,
        completed_stage_indexes: vec![],
        stages: vec![make_stage_record(
            Some("beta-stage-only"),
            StageLifecycleState::Running,
        )],
        stage_statuses: vec![StageLifecycleState::Running],
        active_stage_index: Some(0),
        active_stage_kind: Some("dynamic".to_string()),
        runtime_state: RuntimeLifecycleState::Running,
    });

    let non_ascii_id = "badanie/żółć:v1@α";
    let snap_unicode = make_snapshot(non_ascii_id, "UNICODE_PRIVATE_NAME", 1_700_000_003_000).await;

    let (ctx_a, pin_a) = register_live_session(&state, "sim-relax", snap_a, true).await;
    let (_ctx_b, _pin_b) = register_live_session(&state, "sim-relax-2", snap_b, false).await;
    let (_ctx_u, pin_u) = register_live_session(&state, non_ascii_id, snap_unicode, false).await;

    let read_ctx_a = issue_context(&grants, pin_a.clone());

    // Real async barrier: pause mid-read AFTER resolve_bound, switch active tab to sim-relax-2,
    // mutate sim-relax-2, then revalidate and project sim-relax.
    let barrier_entered = Arc::new(Barrier::new(2));
    let barrier_release = Arc::new(Barrier::new(2));

    let state_switch = state.clone();
    let entered_clone = barrier_entered.clone();
    let release_clone = barrier_release.clone();
    let switcher = tokio::spawn(async move {
        entered_clone.wait().await;
        // Switch default/current tab in AppState to similarly-named session B.
        *state_switch
            .current_session_id
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some("sim-relax-2".to_string());
        if let Some(ctx_b) = state_switch.get_live_session("sim-relax-2") {
            let mut guard = ctx_b.current_live_state.write().await;
            if let Some(s) = guard.as_mut() {
                s.state_version += 99;
            }
        }
        release_clone.wait().await;
    });

    let bound = resolve_bound(&state, &grants, &read_ctx_a, None)
        .await
        .expect("resolve explicit target sim-relax");
    barrier_entered.wait().await;
    barrier_release.wait().await;
    switcher.await.expect("tab switcher task completed");

    assert_eq!(state.current_session_id().as_deref(), Some("sim-relax-2"));

    // Mid-read tab switch to B MUST NOT invalidate A's read or leak B's state!
    let obs = bound
        .with_snapshot(&bound.revision_set_for_scene(), |snapshot| {
            Ok(summarize_session(&bound, snapshot))
        })
        .await
        .expect("tab switch to unrelated session must not invalidate pinned target");
    assert_eq!(obs.ref_pin.session_id, "sim-relax");
    assert_eq!(obs.ref_pin.session_epoch, pin_a.session_epoch);
    assert_eq!(obs.ref_pin.request_scope_epoch, pin_a.request_scope_epoch);
    assert_eq!(obs.ref_pin.scene_revision, Some(DecimalU64::new(7)));
    assert_eq!(obs.ref_pin.script_revision, None);
    assert_eq!(obs.source, ObservationSource::LiveSession);
    assert_eq!(obs.availability, Availability::Available);

    let Some(ObservationData::Session(summary)) = obs.data else {
        panic!("expected SessionSummary data");
    };
    assert_eq!(summary.active_stage_id.as_deref(), Some("relax-a1"));
    assert_eq!(summary.stage_ids, vec!["relax-a0", "relax-a1"]);
    assert!(!summary.stage_ids_truncated);
    assert!(summary.sources.scene_loaded);
    assert!(!summary.sources.script_applied);
    assert_eq!(summary.api_version, version::CONTRACT_VERSION);
    assert_eq!(summary.catalog_version, OBSERVER_CATALOG_VERSION);
    assert!(!summary.active_lane.operations.is_empty());
    for key in summary.active_lane.operations.keys() {
        assert!(
            is_safe_operation_key(key),
            "operation key violates safe schema pattern: {key}"
        );
    }

    // Serialized summary must never leak private problem names or host paths.
    let serialized = serde_json::to_string(&summary).expect("serialize session summary");
    assert!(!serialized.contains("TOP_SECRET_ALPHA_NAME"));
    assert!(!serialized.contains("OTHER_TAB_BETA_NAME"));
    assert!(!serialized.contains("/secret/user/path"));
    assert!(!serialized.contains("beta-stage-only"));

    // Calling full `get_session` while current tab is STILL sim-relax-2 still returns sim-relax
    // and never changes `current_session_id` or triggers thumbnail/connectivity mutations.
    *ctx_a.current_live_connectivity.write().await = SessionConnectivity::Degraded;
    let obs2 = get_session(&state, &grants, &read_ctx_a)
        .await
        .expect("get_session on pinned sim-relax while sim-relax-2 is current");
    assert_eq!(obs2.ref_pin.session_id, "sim-relax");
    assert_eq!(state.current_session_id().as_deref(), Some("sim-relax-2"));
    assert!(ctx_a.session_thumbnail.read().await.is_none());
    let Some(ObservationData::Session(summary2)) = obs2.data else {
        panic!("expected SessionSummary");
    };
    assert_eq!(summary2.connectivity_status, "degraded");

    // Non-ASCII & special-character session ID round-trips cleanly through canonical session_scope.
    let read_ctx_u = issue_context(&grants, pin_u);
    let obs_u = get_session(&state, &grants, &read_ctx_u)
        .await
        .expect("non-ASCII session ID must resolve via canonical session_scope");
    assert_eq!(obs_u.ref_pin.session_id, non_ascii_id);
}

#[tokio::test]
async fn replaced_epoch_invalidates_ref() {
    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p04"),
    ));

    let snap_v1 = make_snapshot("session-a", "run-v1", 1_700_000_010_000).await;
    let (ctx_v1, pin_v1) = register_live_session(&state, "session-a", snap_v1, true).await;
    let read_ctx_v1 = issue_context(&grants, pin_v1.clone());

    let initial = get_session(&state, &grants, &read_ctx_v1)
        .await
        .expect("initial read succeeds");
    let ref_v1 = initial.ref_pin.clone();

    // 1. Foreign api_instance_id in expected ref -> InstanceChanged.
    let mut foreign_ref = ref_v1.clone();
    foreign_ref.api_instance_id = "99999999-9999-4999-8999-999999999999".to_string();
    assert_eq!(
        resolve_bound(&state, &grants, &read_ctx_v1, Some(&foreign_ref))
            .await
            .err(),
        Some(ReadError::InstanceChanged)
    );

    // 2. Closing (tombstoning) the live session changes session_epoch -> ScopeStale.
    {
        let mut guard = ctx_v1.current_live_state.write().await;
        let snap = guard.as_mut().unwrap();
        snap.session.status = "closed".to_string();
        snap.session.finished_at_unix_ms = 1_700_000_019_000;
    }
    assert_eq!(
        get_session(&state, &grants, &read_ctx_v1).await.err(),
        Some(ReadError::ScopeStale)
    );
    assert_eq!(
        resolve_bound(&state, &grants, &read_ctx_v1, Some(&ref_v1))
            .await
            .err(),
        Some(ReadError::ScopeStale)
    );

    // 3. Removing and recreating the exact same session_id with a fresh context & epoch
    //    MUST NOT resurrect the old grant or old LiveRef.
    let _ = state.remove_live_session("session-a");
    let snap_v2 = make_snapshot("session-a", "run-v2-recreated", 1_700_000_020_000).await;
    let (_ctx_v2, pin_v2) = register_live_session(&state, "session-a", snap_v2, true).await;
    assert_ne!(pin_v1.session_epoch, pin_v2.session_epoch);
    assert_ne!(pin_v1.request_scope_epoch, pin_v2.request_scope_epoch);

    assert_eq!(
        get_session(&state, &grants, &read_ctx_v1).await.err(),
        Some(ReadError::ScopeStale)
    );
    assert_eq!(
        resolve_bound(&state, &grants, &read_ctx_v1, Some(&ref_v1))
            .await
            .err(),
        Some(ReadError::ScopeStale)
    );

    // A fresh grant bound to the recreated epoch succeeds cleanly.
    let read_ctx_v2 = issue_context(&grants, pin_v2.clone());
    let fresh = get_session(&state, &grants, &read_ctx_v2)
        .await
        .expect("fresh grant on recreated session succeeds");
    assert_eq!(fresh.ref_pin.session_epoch, pin_v2.session_epoch);
    assert_eq!(fresh.ref_pin.request_scope_epoch, pin_v2.request_scope_epoch);
}

#[tokio::test]
async fn absent_session_never_falls_back() {
    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p04"),
    ));

    // Populate a valid current session AND bound_session so any accidental fallback would succeed!
    let snap_current = make_snapshot("current-tab", "active-sim", 1_700_000_030_000).await;
    let snap_bound_copy = clone_snapshot_box(&snap_current);
    let (_ctx_curr, _pin_curr) =
        register_live_session(&state, "current-tab", snap_current, true).await;
    {
        let mut guard = state.bound_session.current_live_state.write().await;
        store_snapshot_box(&mut guard, snap_bound_copy);
    }

    // Case 1: Grant targets a session that does not exist in live_sessions.
    let missing_pin = SessionPin {
        api_instance_id: version::instance_id().to_string(),
        session_id: "absent-session".to_string(),
        session_epoch: "absent-session@1700000000000".to_string(),
        request_scope_epoch: format!("{}:99", state.request_scope_instance_id),
    };
    let read_ctx_missing = issue_context(&grants, missing_pin.clone());
    assert_eq!(
        get_session(&state, &grants, &read_ctx_missing).await.err(),
        Some(ReadError::ScopeStale)
    );

    // Case 2: Previously valid session is deleted while `current-tab` remains active.
    let snap_victim = make_snapshot("victim-session", "victim", 1_700_000_031_000).await;
    let (_ctx_v, pin_v) = register_live_session(&state, "victim-session", snap_victim, false).await;
    let read_ctx_v = issue_context(&grants, pin_v);
    let before_delete = get_session(&state, &grants, &read_ctx_v)
        .await
        .expect("victim readable before deletion");
    assert_eq!(before_delete.ref_pin.session_id, "victim-session");

    let _ = state.remove_live_session("victim-session");
    assert_eq!(state.current_session_id().as_deref(), Some("current-tab"));
    assert_eq!(
        get_session(&state, &grants, &read_ctx_v).await.err(),
        Some(ReadError::ScopeStale)
    );
    assert_eq!(
        resolve_bound(&state, &grants, &read_ctx_v, Some(&before_delete.ref_pin))
            .await
            .err(),
        Some(ReadError::ScopeStale)
    );
}

#[tokio::test]
async fn stale_after_await() {
    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p04"),
    ));

    let mut snap = make_snapshot("sess-stale", "stale-test", 1_700_000_040_000).await;
    attach_sample_scene(&mut snap, 5);
    snap.applied_script = Some(AppliedScriptSnapshot {
        source: "# inert".to_string(),
        source_sha256: "a".repeat(64),
        disk_sha256_at_apply: None,
        scene_revision: 5,
        bindings: Vec::new(),
        runtime_trace: Vec::new(),
        unpatched_scene_drift: false,
        dependency_fingerprints: Default::default(),
        generated_canonical: true,
        generated_scene_sha256: Some("b".repeat(64)),
    });
    snap.script_revision = 2;
    snap.run = Some(RunManifest {
        run_id: "run-1".to_string(),
        session_id: "sess-stale".to_string(),
        status: "running".to_string(),
        total_steps: 10,
        final_time: Some(1e-11),
        final_e_ex: None,
        final_e_demag: None,
        final_e_ext: None,
        final_e_ani: None,
        final_e_dmi: None,
        final_e_rotated_dmi: None,
        final_e_total: None,
        artifact_dir: "/secret/artifacts".to_string(),
    });
    snap.latest_scalar_source = Some(CurrentScalarSourceState {
        public_source: None,
        accepted_live_identity: None,
        active_live_identity: Some(AcceptedLiveScalarIdentity {
            run_id: "run-1".to_string(),
            task_id: "task-1".to_string(),
            step_id: "relax-1".to_string(),
            case_id: "case-0".to_string(),
            attempt_id: "att-1".to_string(),
            ownership_epoch: 3,
        }),
        series: None,
    });
    snap.stage_execution = Some(StageExecutionState {
        total_stages: 2,
        completed_stage_indexes: vec![],
        stages: vec![
            make_stage_record(Some("relax-1"), StageLifecycleState::Running),
            make_stage_record(Some("dyn-2"), StageLifecycleState::Pending),
        ],
        stage_statuses: vec![StageLifecycleState::Running, StageLifecycleState::Pending],
        active_stage_index: Some(0),
        active_stage_kind: Some("relax".to_string()),
        runtime_state: RuntimeLifecycleState::Running,
    });

    let (ctx, pin) = register_live_session(&state, "sess-stale", snap, true).await;
    let read_ctx = issue_context(&grants, pin);

    let initial = resolve_bound(&state, &grants, &read_ctx, None)
        .await
        .expect("initial resolve");
    let ref_pin = initial.live_ref.clone();
    assert_eq!(ref_pin.scene_revision, Some(DecimalU64::new(5)));
    assert_eq!(ref_pin.script_revision, Some(DecimalU64::new(2)));
    assert_eq!(ref_pin.run_id.as_deref(), Some("run-1"));
    assert_eq!(ref_pin.attempt_id.as_deref(), Some("att-1"));
    assert_eq!(ref_pin.ownership_epoch, Some(DecimalU64::new(3)));

    // 1. Mid-read scene revision bump -> RevisionConflict on scene dependency.
    let bound = resolve_bound(&state, &grants, &read_ctx, Some(&ref_pin))
        .await
        .expect("resolve with matching expected ref");
    {
        let mut guard = ctx.current_live_state.write().await;
        guard.as_mut().unwrap().scene_document.as_mut().unwrap().revision = 6;
    }
    assert_eq!(
        bound.revalidate(&bound.revision_set_for_scene()).await,
        Err(ReadError::RevisionConflict)
    );
    // Upfront resolve with stale scene_revision also fails with RevisionConflict.
    assert_eq!(
        resolve_bound(&state, &grants, &read_ctx, Some(&ref_pin))
            .await
            .err(),
        Some(ReadError::RevisionConflict)
    );

    // Refresh ref after scene revision 6.
    let ref_v6 = extract_live_ref(
        &state,
        &ctx,
        ctx.current_live_state.read().await.as_ref().unwrap(),
    );

    // 2. Mid-read script revision bump -> RevisionConflict on script dependency, OK on scene-only.
    let bound = resolve_bound(&state, &grants, &read_ctx, Some(&ref_v6))
        .await
        .expect("resolve at scene v6");
    {
        let mut guard = ctx.current_live_state.write().await;
        guard.as_mut().unwrap().script_revision = 3;
    }
    assert_eq!(bound.revalidate(&bound.revision_set_for_scene()).await, Ok(()));
    assert_eq!(
        bound.revalidate(&bound.revision_set_for_script()).await,
        Err(ReadError::RevisionConflict)
    );

    let ref_s3 = extract_live_ref(
        &state,
        &ctx,
        ctx.current_live_state.read().await.as_ref().unwrap(),
    );

    // 3. Mid-read active stage change -> RevisionConflict when stage_id is pinned.
    let bound = resolve_bound(&state, &grants, &read_ctx, Some(&ref_s3))
        .await
        .expect("resolve before stage switch");
    {
        let mut guard = ctx.current_live_state.write().await;
        guard
            .as_mut()
            .unwrap()
            .stage_execution
            .as_mut()
            .unwrap()
            .active_stage_index = Some(1);
    }
    assert_eq!(
        bound
            .revalidate(&RevisionSet {
                expected_stage_id: Some("relax-1".to_string()),
                ..RevisionSet::default()
            })
            .await,
        Err(ReadError::RevisionConflict)
    );

    // 4. Mid-read attempt_id / ownership_epoch change -> AttemptChanged.
    // Restore active_stage_index back to 0 ("relax-1") so step_id matches active stage.
    {
        let mut guard = ctx.current_live_state.write().await;
        guard
            .as_mut()
            .unwrap()
            .stage_execution
            .as_mut()
            .unwrap()
            .active_stage_index = Some(0);
    }
    let bound = resolve_bound(&state, &grants, &read_ctx, Some(&ref_s3))
        .await
        .expect("resolve before attempt change");
    {
        let mut guard = ctx.current_live_state.write().await;
        let id = guard
            .as_mut()
            .unwrap()
            .latest_scalar_source
            .as_mut()
            .unwrap()
            .active_live_identity
            .as_mut()
            .unwrap();
        id.attempt_id = "att-2".to_string();
        id.ownership_epoch = 4;
    }
    assert_eq!(
        bound.revalidate(&bound.revision_set_for_run_attempt()).await,
        Err(ReadError::AttemptChanged)
    );
    assert_eq!(
        resolve_bound(&state, &grants, &read_ctx, Some(&ref_s3))
            .await
            .err(),
        Some(ReadError::AttemptChanged)
    );

    // 5. Mid-read run_id change -> RunChanged.
    let ref_att2 = extract_live_ref(
        &state,
        &ctx,
        ctx.current_live_state.read().await.as_ref().unwrap(),
    );
    let bound = resolve_bound(&state, &grants, &read_ctx, Some(&ref_att2))
        .await
        .expect("resolve at att-2");
    {
        let mut guard = ctx.current_live_state.write().await;
        guard.as_mut().unwrap().run.as_mut().unwrap().run_id = "run-2".to_string();
    }
    assert_eq!(
        bound.revalidate(&bound.revision_set_for_run_attempt()).await,
        Err(ReadError::RunChanged)
    );
    assert_eq!(
        resolve_bound(&state, &grants, &read_ctx, Some(&ref_att2))
            .await
            .err(),
        Some(ReadError::RunChanged)
    );

    // 6. Mid-read domain generation change -> RevisionConflict when generation_id is pinned.
    let ref_run2 = extract_live_ref(
        &state,
        &ctx,
        ctx.current_live_state.read().await.as_ref().unwrap(),
    );
    {
        let mut guard = ctx.current_live_state.write().await;
        guard.as_mut().unwrap().metadata = Some(
            serde_json::json!({
                "execution_plan": {
                    "backend_plan": {
                        "kind": "fdm",
                        "grid_certificate": { "grid_fingerprint": "grid-fp-v1" }
                    }
                }
            })
            .into(),
        );
    }
    let bound = resolve_bound(&state, &grants, &read_ctx, Some(&ref_run2))
        .await
        .expect("resolve at run-2 with grid-fp-v1");
    assert_eq!(bound.domain_generation_id, "grid-fp-v1");
    {
        let mut guard = ctx.current_live_state.write().await;
        guard.as_mut().unwrap().metadata = Some(
            serde_json::json!({
                "execution_plan": {
                    "backend_plan": {
                        "kind": "fdm",
                        "grid_certificate": { "grid_fingerprint": "grid-fp-v2" }
                    }
                }
            })
            .into(),
        );
    }
    assert_eq!(
        bound
            .revalidate(&RevisionSet {
                expected_generation_id: Some("grid-fp-v1".to_string()),
                ..RevisionSet::default()
            })
            .await,
        Err(ReadError::RevisionConflict)
    );

    // 7. P04-T: Real async Barrier mid-await grant revocation AND mid-await expiration -> GrantRevoked!
    {
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let grants_rev = grants.clone();
        let gid_rev = read_ctx.grant_id.clone();
        let entered_c = entered.clone();
        let release_c = release.clone();
        let revoker = tokio::spawn(async move {
            entered_c.wait().await;
            grants_rev.revoke(&gid_rev).expect("revoke grant mid-await");
            release_c.wait().await;
        });

        entered.wait().await;
        release.wait().await;
        revoker.await.expect("revoker completed");

        assert_eq!(
            bound.revalidate(&RevisionSet::for_session_only()).await,
            Err(ReadError::GrantRevoked)
        );
        assert_eq!(
            bound
                .with_snapshot(&RevisionSet::for_session_only(), |s| Ok(s.state_version))
                .await,
            Err(ReadError::GrantRevoked)
        );
    }

    // Mid-await grant expiration on a fresh grant across an async Barrier -> GrantRevoked!
    {
        let fresh_ctx = issue_context(&grants, read_ctx.session_pin.clone());
        let bound_exp = resolve_bound(&state, &grants, &fresh_ctx, None)
            .await
            .expect("resolve before mid-await expiration");
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let grants_exp = grants.clone();
        let gid_exp = fresh_ctx.grant_id.clone();
        let entered_c = entered.clone();
        let release_c = release.clone();
        let expirer = tokio::spawn(async move {
            entered_c.wait().await;
            grants_exp.expire_grant_for_test(&gid_exp);
            release_c.wait().await;
        });

        entered.wait().await;
        release.wait().await;
        expirer.await.expect("expirer completed");

        assert_eq!(
            bound_exp.revalidate(&RevisionSet::for_session_only()).await,
            Err(ReadError::GrantRevoked)
        );
        assert_eq!(
            bound_exp
                .with_snapshot(&RevisionSet::for_session_only(), |s| Ok(s.state_version))
                .await,
            Err(ReadError::GrantRevoked)
        );
    }

    // Expired grant also maps to GrantRevoked on upfront resolve (never downgrades to 200 ScopeStale).
    let mut expired_ctx = read_ctx.clone();
    if let Some(past) = Instant::now().checked_sub(Duration::from_secs(120)) {
        let expired_issued = grants
            .issue_at(
                ApprovedBinding {
                    principal_id: PrincipalId::parse("codex-expired").unwrap(),
                    audience: OBSERVER_AUDIENCE.to_string(),
                    session_pin: read_ctx.session_pin.clone(),
                    permissions: all_observer_permissions(),
                    ttl: Duration::from_secs(30),
                },
                past,
                1_700_000_000_000,
            )
            .expect("issue backdated grant");
        expired_ctx.grant_id = expired_issued.metadata.grant_id;
        assert_eq!(
            resolve_bound(&state, &grants, &expired_ctx, None).await.err(),
            Some(ReadError::GrantRevoked)
        );
    }
}

#[tokio::test]
async fn stage_transition_does_not_leak_previous_attempt_identity_and_scalars_are_o1() {
    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p04-b04"),
    ));

    let make_phys_row = |step: u64| -> ScalarRow {
        serde_json::from_value(serde_json::json!({
            "kind": "physical_observation",
            "step": step,
            "time": step as f64 * 1e-12,
            "solver_dt": 1e-12,
            "mx": 1.0, "my": 0.0, "mz": 0.0,
            "e_ex": 0.0, "e_demag": 0.0, "e_ext": 0.0, "e_total": 0.0,
            "max_dm_dt": 1e3, "max_h_eff": 1e4, "max_h_demag": 1e3
        }))
        .expect("physical scalar row")
    };
    let make_unclassified_row = |step: u64| -> ScalarRow {
        serde_json::from_value(serde_json::json!({
            "step": step,
            "time": 0.0,
            "solver_dt": 1e-12,
            "mx": 0.0, "my": 0.0, "mz": 1.0,
            "e_ex": 0.0, "e_demag": 0.0, "e_ext": 0.0, "e_total": 0.0,
            "max_dm_dt": 0.0, "max_h_eff": 0.0, "max_h_demag": 0.0
        }))
        .expect("legacy unclassified row")
    };

    let stage_a_id = AcceptedLiveScalarIdentity {
        run_id: "run-ab".to_string(),
        task_id: "task-a".to_string(),
        step_id: "stage-a".to_string(),
        case_id: "case-0".to_string(),
        attempt_id: "att-a".to_string(),
        ownership_epoch: 1,
    };
    let stage_b_id = AcceptedLiveScalarIdentity {
        run_id: "run-ab".to_string(),
        task_id: "task-b".to_string(),
        step_id: "stage-b".to_string(),
        case_id: "case-0".to_string(),
        attempt_id: "att-b".to_string(),
        ownership_epoch: 2,
    };

    // 1. Stage A running with verified active/accepted identity and physical scalar row.
    let mut snap = make_snapshot("sess-ab", "multi-stage-run", 1_700_000_060_000).await;
    snap.run = Some(RunManifest {
        run_id: "run-ab".to_string(),
        session_id: "sess-ab".to_string(),
        status: "running".to_string(),
        total_steps: 10,
        final_time: Some(1e-11),
        final_e_ex: None,
        final_e_demag: None,
        final_e_ext: None,
        final_e_ani: None,
        final_e_dmi: None,
        final_e_rotated_dmi: None,
        final_e_total: None,
        artifact_dir: "/secret/artifacts".to_string(),
    });
    snap.stage_execution = Some(StageExecutionState {
        total_stages: 2,
        completed_stage_indexes: vec![],
        stages: vec![
            make_stage_record(Some("stage-a"), StageLifecycleState::Running),
            make_stage_record(Some("stage-b"), StageLifecycleState::Pending),
        ],
        stage_statuses: vec![StageLifecycleState::Running, StageLifecycleState::Pending],
        active_stage_index: Some(0),
        active_stage_kind: Some("relax".to_string()),
        runtime_state: RuntimeLifecycleState::Running,
    });
    snap.latest_scalar_source = Some(CurrentScalarSourceState {
        public_source: None,
        accepted_live_identity: Some(stage_a_id.clone()),
        active_live_identity: Some(stage_a_id.clone()),
        series: Some(CurrentScalarSeries {
            identity: stage_a_id.clone(),
            row_revisions: vec![1],
        }),
    });
    snap.scalar_rows.push(make_phys_row(1));
    snap.sync_physical_scalar_cache();

    let (ctx, pin) = register_live_session(&state, "sess-ab", snap, true).await;
    let read_ctx = issue_context(&grants, pin.clone());

    let obs_a = get_session(&state, &grants, &read_ctx)
        .await
        .expect("stage A session");
    assert_eq!(obs_a.ref_pin.run_id.as_deref(), Some("run-ab"));
    assert_eq!(obs_a.ref_pin.attempt_id.as_deref(), Some("att-a"));
    assert_eq!(obs_a.ref_pin.ownership_epoch, Some(DecimalU64::new(1)));
    let Some(ObservationData::Session(sum_a)) = obs_a.data else {
        panic!("expected SessionSummary");
    };
    assert!(sum_a.sources.scalars_present);

    // 2. B04 + R10: Stage transition A -> B under the SAME run_id:
    //    Stage A's `series` and chart `scalar_rows` are retained (session.rs:3793),
    //    while `public_source`, `accepted_live_identity`, and `active_live_identity`
    //    are cleared and Stage B has no scalar yet -> attempt_id & ownership_epoch
    //    MUST be None and scalars_present MUST be false!
    {
        let mut guard = ctx.current_live_state.write().await;
        let s = guard.as_mut().unwrap();
        let se = s.stage_execution.as_mut().unwrap();
        se.stages[0].status = StageLifecycleState::Completed;
        se.stages[1].status = StageLifecycleState::Running;
        se.completed_stage_indexes = vec![0];
        se.active_stage_index = Some(1);
        let src = s.latest_scalar_source.as_mut().unwrap();
        src.public_source = None;
        src.accepted_live_identity = None;
        src.active_live_identity = None;
        // Retain Stage A's `series` & `scalar_rows` exactly as session.rs:3793 does!
    }

    let obs_transition = get_session(&state, &grants, &read_ctx)
        .await
        .expect("stage A->B transition session");
    assert_eq!(obs_transition.ref_pin.run_id.as_deref(), Some("run-ab"));
    assert_eq!(
        obs_transition.ref_pin.attempt_id, None,
        "retained Stage A series must NEVER leak att-a onto Stage B"
    );
    assert_eq!(obs_transition.ref_pin.ownership_epoch, None);
    let Some(ObservationData::Session(sum_t)) = obs_transition.data else {
        panic!("expected SessionSummary");
    };
    assert_eq!(sum_t.active_stage_id.as_deref(), Some("stage-b"));
    assert!(
        !sum_t.sources.scalars_present,
        "preserved previous-stage chart history must not report current scalars_present"
    );

    // Even if a stale Stage A `active_live_identity` lingered while Stage B is active,
    // step_id mismatch MUST prevent att-a from leaking onto Stage B!
    {
        let mut guard = ctx.current_live_state.write().await;
        guard
            .as_mut()
            .unwrap()
            .latest_scalar_source
            .as_mut()
            .unwrap()
            .active_live_identity = Some(stage_a_id.clone());
    }
    let obs_stale_stage = get_session(&state, &grants, &read_ctx)
        .await
        .expect("stale Stage A identity during Stage B");
    assert_eq!(obs_stale_stage.ref_pin.attempt_id, None);
    assert_eq!(obs_stale_stage.ref_pin.ownership_epoch, None);

    // 3. First valid Stage B sample arrives through real session publish helpers ->
    //    Stage B identity & O(1) scalars_present appear cleanly!
    {
        let mut guard = ctx.current_live_state.write().await;
        let s = guard.as_mut().unwrap();
        crate::session::select_current_accepted_scalar_series(s, "run-ab", Some(&stage_b_id));
        crate::session::apply_current_live_accepted_scalar_row(s, &stage_b_id, make_phys_row(1))
            .expect("apply stage B scalar row");
        let src = s.latest_scalar_source.as_mut().unwrap();
        src.public_source = Some(crate::schemas::scalars::ScalarObservationSource {
            session_id: "sess-ab".to_string(),
            run_id: "run-ab".to_string(),
            request_scope_epoch: pin.request_scope_epoch.clone(),
            source_step: 1,
            scalar_revision: s.scalar_revision,
        });
        src.accepted_live_identity = Some(stage_b_id.clone());
        src.active_live_identity = Some(stage_b_id.clone());
    }

    let obs_b = get_session(&state, &grants, &read_ctx)
        .await
        .expect("stage B first sample");
    assert_eq!(obs_b.ref_pin.attempt_id.as_deref(), Some("att-b"));
    assert_eq!(obs_b.ref_pin.ownership_epoch, Some(DecimalU64::new(2)));
    let Some(ObservationData::Session(sum_b)) = obs_b.data else {
        panic!("expected SessionSummary");
    };
    assert!(sum_b.sources.scalars_present);

    // 4. Confirmed terminal run: live identities cleared, public_source proves
    //    (session_id, run_id, request_scope_epoch) -> explicitly exposes confirmed terminal attempt!
    {
        let mut guard = ctx.current_live_state.write().await;
        let s = guard.as_mut().unwrap();
        s.run.as_mut().unwrap().status = "completed".to_string();
        let se = s.stage_execution.as_mut().unwrap();
        se.stages[1].status = StageLifecycleState::Completed;
        se.runtime_state = RuntimeLifecycleState::Completed;
        let src = s.latest_scalar_source.as_mut().unwrap();
        src.active_live_identity = None;
        src.accepted_live_identity = None;
    }
    let obs_term = get_session(&state, &grants, &read_ctx)
        .await
        .expect("confirmed terminal run");
    assert_eq!(obs_term.ref_pin.attempt_id.as_deref(), Some("att-b"));
    assert_eq!(obs_term.ref_pin.ownership_epoch, Some(DecimalU64::new(2)));
    let Some(ObservationData::Session(sum_term)) = obs_term.data else {
        panic!("expected SessionSummary");
    };
    assert!(sum_term.sources.scalars_present);

    // 5. R10 O(1) cache verification: 1 physical row buried under 5,000 LegacyUnclassified rows
    //    returns true in O(1), 5,000 LegacyUnclassified rows alone returns false in O(1),
    //    and clear_scalar_rows_with_cache resets to false in O(1).
    let mut big_snap = make_snapshot("sess-o1", "o1-test", 1_700_000_070_000).await;
    big_snap.scalar_rows.push(make_phys_row(1));
    for step in 2..=5_001 {
        big_snap.scalar_rows.push(make_unclassified_row(step));
    }
    big_snap.sync_physical_scalar_cache();
    assert!(big_snap.has_physical_scalar_observation_o1());

    big_snap.clear_scalar_rows_with_cache();
    assert!(!big_snap.has_physical_scalar_observation_o1());
    for step in 1..=5_000 {
        big_snap.scalar_rows.push(make_unclassified_row(step));
    }
    big_snap.sync_physical_scalar_cache();
    assert!(!big_snap.has_physical_scalar_observation_o1());

    // 6. R10 regression: `apply_current_live_snapshot` keeps `physical_scalar_cache`
    //    synced in O(1) when a PhysicalObservation row is followed by a LegacyUnclassified row,
    //    and a follow-up `apply_current_live_scalar_frame` replacing step 2 updates count to 2.
    let mut live_snap = make_snapshot("sess-live-upd", "live-upd-test", 1_700_000_080_000).await;
    let req_step1: crate::types::CurrentLiveSnapshotRequest = serde_json::from_value(
        serde_json::json!({
            "session_id": "sess-live-upd",
            "latest_scalar_row": serde_json::to_value(make_phys_row(1)).unwrap()
        }),
    )
    .expect("step 1 snapshot request");
    crate::session::apply_current_live_snapshot(&mut live_snap, req_step1)
        .expect("apply step 1 physical row");
    assert_eq!(
        live_snap.physical_scalar_cache,
        Some(crate::types::PhysicalScalarAvailabilityCache {
            observed_len: 1,
            observed_revision: live_snap.scalar_revision,
            physical_count: 1,
        })
    );
    assert!(live_snap.has_physical_scalar_observation_o1());

    let req_step2: crate::types::CurrentLiveSnapshotRequest = serde_json::from_value(
        serde_json::json!({
            "session_id": "sess-live-upd",
            "latest_scalar_row": serde_json::to_value(make_unclassified_row(2)).unwrap()
        }),
    )
    .expect("step 2 unclassified snapshot request");
    crate::session::apply_current_live_snapshot(&mut live_snap, req_step2)
        .expect("apply step 2 unclassified row");
    // Tail is LegacyUnclassified, yet O(1) cache still knows physical_count == 1!
    assert!(!live_snap.scalar_rows.last().unwrap().is_physical_observation());
    assert_eq!(
        live_snap.physical_scalar_cache,
        Some(crate::types::PhysicalScalarAvailabilityCache {
            observed_len: 2,
            observed_revision: live_snap.scalar_revision,
            physical_count: 1,
        })
    );
    assert!(live_snap.has_physical_scalar_observation_o1());

    // Replacing step 2 with a PhysicalObservation via `apply_current_live_scalar_frame` increments count to 2.
    crate::session::apply_current_live_scalar_frame(
        &mut live_snap,
        crate::types::CurrentLiveScalarFrameRequest {
            session_id: "sess-live-upd".to_string(),
            latest_scalar_row: Some(make_phys_row(2)),
        },
    )
    .expect("replace step 2 with physical row");
    assert_eq!(
        live_snap.physical_scalar_cache,
        Some(crate::types::PhysicalScalarAvailabilityCache {
            observed_len: 2,
            observed_revision: live_snap.scalar_revision,
            physical_count: 2,
        })
    );
    assert!(live_snap.has_physical_scalar_observation_o1());
}

#[tokio::test]
async fn telemetry_tick_does_not_invalidate_scene() {
    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p04"),
    ));

    let mut snap = make_snapshot("sess-telemetry", "telemetry-sim", 1_700_000_050_000).await;
    attach_sample_scene(&mut snap, 12);
    snap.run = Some(RunManifest {
        run_id: "run-tel-1".to_string(),
        session_id: "sess-telemetry".to_string(),
        status: "running".to_string(),
        total_steps: 5,
        final_time: Some(5e-12),
        final_e_ex: None,
        final_e_demag: None,
        final_e_ext: None,
        final_e_ani: None,
        final_e_dmi: None,
        final_e_rotated_dmi: None,
        final_e_total: None,
        artifact_dir: "/secret/artifacts".to_string(),
    });
    snap.latest_scalar_source = Some(CurrentScalarSourceState {
        public_source: None,
        accepted_live_identity: Some(AcceptedLiveScalarIdentity {
            run_id: "run-tel-1".to_string(),
            task_id: "task-1".to_string(),
            step_id: "stage-000".to_string(),
            case_id: "case-0".to_string(),
            attempt_id: "att-tel-1".to_string(),
            ownership_epoch: 7,
        }),
        active_live_identity: Some(AcceptedLiveScalarIdentity {
            run_id: "run-tel-1".to_string(),
            task_id: "task-1".to_string(),
            step_id: "stage-000".to_string(),
            case_id: "case-0".to_string(),
            attempt_id: "att-tel-1".to_string(),
            ownership_epoch: 7,
        }),
        series: Some(CurrentScalarSeries {
            identity: AcceptedLiveScalarIdentity {
                run_id: "run-tel-1".to_string(),
                task_id: "task-1".to_string(),
                step_id: "stage-000".to_string(),
                case_id: "case-0".to_string(),
                attempt_id: "att-tel-1".to_string(),
                ownership_epoch: 7,
            },
            row_revisions: vec![1],
        }),
    });
    // Populate > MAX_STAGE_IDS (30) stages to also verify bounded stage_ids truncation in fm_get_session.
    let stages: Vec<StageExecutionRecord> = (0..30)
        .map(|i| make_stage_record(Some(&format!("stage-{i:03}")), StageLifecycleState::Pending))
        .collect();
    snap.stage_execution = Some(StageExecutionState {
        total_stages: stages.len(),
        completed_stage_indexes: vec![],
        stages,
        stage_statuses: vec![StageLifecycleState::Pending; 30],
        active_stage_index: Some(0),
        active_stage_kind: Some("relax".to_string()),
        runtime_state: RuntimeLifecycleState::Running,
    });

    let (ctx, pin) = register_live_session(&state, "sess-telemetry", snap, true).await;
    let read_ctx = issue_context(&grants, pin);

    let session_obs = get_session(&state, &grants, &read_ctx)
        .await
        .expect("get_session before telemetry tick");
    assert!(session_obs.truncated);
    assert!(session_obs.warnings.contains(&WarningCode::StageListTruncated));
    let Some(ObservationData::Session(summary)) = session_obs.data else {
        panic!("expected SessionSummary");
    };
    assert_eq!(summary.stage_ids.len(), MAX_STAGE_IDS);
    assert!(summary.stage_ids_truncated);
    assert_eq!(summary.active_stage_id.as_deref(), Some("stage-000"));
    assert!(!summary.sources.solver_profile_present);

    // Resolve bound read, then simulate live telemetry tick while awaiting!
    let bound = resolve_bound(&state, &grants, &read_ctx, Some(&session_obs.ref_pin))
        .await
        .expect("resolve bound before telemetry tick");

    let barrier = Arc::new(Barrier::new(2));
    let ctx_tick = ctx.clone();
    let barrier_tick = barrier.clone();
    let ticker = tokio::spawn(async move {
        {
            let mut guard = ctx_tick.current_live_state.write().await;
            let s = guard.as_mut().unwrap();
            s.state_version += 15;
            s.scalar_revision += 5;
            s.solver_profile.revision += 3;
            s.engine_log.push(EngineLogEntry {
                timestamp_unix_ms: 1_700_000_055_000,
                level: "info".to_string(),
                message: "step tick".to_string(),
                source: Some("solver".to_string()),
                phase_id: None,
                command_id: None,
            });
            let row: ScalarRow = serde_json::from_value(serde_json::json!({
                "kind": "physical_observation",
                "step": 25,
                "time": 2.5e-11,
                "solver_dt": 1e-12,
                "mx": 1.0,
                "my": 0.0,
                "mz": 0.0,
                "e_ex": 0.0,
                "e_demag": 0.0,
                "e_ext": 0.0,
                "e_total": 0.0,
                "max_dm_dt": 1e3,
                "max_h_eff": 1e4,
                "max_h_demag": 1e3
            }))
            .expect("scalar row");
            s.scalar_rows.push(row);
            let step: StepUpdateView = serde_json::from_value(serde_json::json!({
                "kind": "physical_observation",
                "step": 25,
                "time": 2.5e-11,
                "dt": 1e-12,
                "e_ex": 0.0,
                "e_demag": 0.0,
                "e_ext": 0.0,
                "e_total": 0.0,
                "max_dm_dt": 1e3,
                "max_h_eff": 1e4,
                "wall_time_ns": 1_000_000,
                "grid": [8, 8, 1],
                "finished": false
            }))
            .expect("step update");
            s.live_state = Some(LiveState {
                status: "running".to_string(),
                updated_at_unix_ms: 1_700_000_055_000,
                latest_step: step,
            });
        }
        barrier_tick.wait().await;
    });

    barrier.wait().await;
    ticker.await.expect("ticker completed");

    // Unrelated telemetry ticks MUST NOT invalidate scene OR run/attempt pins!
    assert_eq!(bound.revalidate(&bound.revision_set_for_scene()).await, Ok(()));
    assert_eq!(bound.revalidate(&bound.revision_set_for_run_attempt()).await, Ok(()));
    // Subsequent resolve using the original LiveRef STILL succeeds because none of the 9 LiveRef keys changed!
    let (ref_after, ver_after) =
        crate::agent_control::context::resolve_bound_and_project(
            &state,
            &grants,
            &read_ctx,
            Some(&session_obs.ref_pin),
            |bound, snapshot| Ok((bound.live_ref.clone(), snapshot.state_version)),
        )
        .await
        .expect("original LiveRef remains valid across telemetry ticks");
    assert_eq!(ref_after, session_obs.ref_pin);
    assert!(ver_after > session_obs.revision.value());
}

#[tokio::test]
async fn stage_transition_stale_series_reports_scalars_absent_matching_results() {
    let state = crate::router_v2::tests::test_app_state();
    let grants = Arc::new(GrantStore::new_observer(
        version::instance_id(),
        sha256_bytes("gw-p04-r18"),
    ));

    let mut snap = make_snapshot("sess-r18-trans", "R18_STAGE_TRANSITION", 1_700_000_099_000).await;
    snap.run = Some(RunManifest {
        run_id: "run-r18".to_string(),
        session_id: "sess-r18-trans".to_string(),
        status: "running".to_string(),
        total_steps: 10,
        final_time: None,
        final_e_ex: None,
        final_e_demag: None,
        final_e_ext: None,
        final_e_ani: None,
        final_e_dmi: None,
        final_e_rotated_dmi: None,
        final_e_total: None,
        artifact_dir: "/secret/r18".to_string(),
    });
    snap.stage_execution = Some(StageExecutionState {
        total_stages: 2,
        completed_stage_indexes: vec![0],
        stages: vec![
            make_stage_record(Some("stage-a"), StageLifecycleState::Completed),
            make_stage_record(Some("stage-b"), StageLifecycleState::Running),
        ],
        stage_statuses: vec![StageLifecycleState::Completed, StageLifecycleState::Running],
        active_stage_index: Some(1),
        active_stage_kind: Some("dynamic".to_string()),
        runtime_state: RuntimeLifecycleState::Running,
    });
    let row_a: ScalarRow = serde_json::from_value(serde_json::json!({
        "kind": "physical_observation",
        "step": 10,
        "time": 1.0e-11,
        "solver_dt": 1.0e-12,
        "mx": 1.0, "my": 0.0, "mz": 0.0,
        "e_ex": 0.0, "e_demag": 0.0, "e_ext": 0.0, "e_total": 0.0,
        "max_dm_dt": 1e3, "max_h_eff": 1e4, "max_h_demag": 1e3
    }))
    .unwrap();
    snap.upsert_scalar_row_with_cache(row_a);
    snap.scalar_revision = 1;

    let (ctx, pin) = register_live_session(&state, "sess-r18-trans", snap, true).await;
    let stage_a_id = AcceptedLiveScalarIdentity {
        run_id: "run-r18".to_string(),
        task_id: "task-a".to_string(),
        step_id: "stage-a".to_string(),
        case_id: "default".to_string(),
        attempt_id: "att-a".to_string(),
        ownership_epoch: 1,
    };
    let stage_b_id = AcceptedLiveScalarIdentity {
        run_id: "run-r18".to_string(),
        task_id: "task-b".to_string(),
        step_id: "stage-b".to_string(),
        case_id: "default".to_string(),
        attempt_id: "att-b".to_string(),
        ownership_epoch: 2,
    };

    // Case 1: Stage B is active (`active_live_identity = stage-b`), `series` still retains Stage A.
    {
        let mut guard = ctx.current_live_state.write().await;
        let s = guard.as_mut().unwrap();
        s.latest_scalar_source = Some(CurrentScalarSourceState {
            public_source: Some(crate::schemas::scalars::ScalarObservationSource {
                session_id: "sess-r18-trans".to_string(),
                run_id: "run-r18".to_string(),
                request_scope_epoch: pin.request_scope_epoch.clone(),
                source_step: 10,
                scalar_revision: 1,
            }),
            accepted_live_identity: None,
            active_live_identity: Some(stage_b_id.clone()),
            series: Some(CurrentScalarSeries {
                identity: stage_a_id.clone(),
                row_revisions: vec![1],
            }),
        });
    }
    let read_ctx = issue_context(&grants, pin.clone());
    let sess_obs = get_session(&state, &grants, &read_ctx)
        .await
        .expect("get_session during A->B transition");
    let Some(ObservationData::Session(summary)) = sess_obs.data else {
        panic!("expected SessionSummary");
    };
    assert!(
        !summary.sources.scalars_present,
        "scalars_present MUST be false during A->B transition when series retains stale stage-a"
    );
    let results_obs = crate::agent_control::results::get_results(
        &state,
        &grants,
        &read_ctx,
        &fullmag_application::agent_control::ResultsQuery {
            expected: sess_obs.ref_pin.clone(),
            stage_id: None,
            quantity_ids: Some(vec!["mx_mean".to_string()]),
        },
    )
    .await
    .expect("get_results during A->B transition");
    assert!(results_obs.data.is_none());

    // Case 2: Stage B publishes its first accepted scalar row -> scalars_present becomes true AND results match!
    {
        let mut guard = ctx.current_live_state.write().await;
        let s = guard.as_mut().unwrap();
        s.clear_scalar_rows_with_cache();
        let row_b: ScalarRow = serde_json::from_value(serde_json::json!({
            "kind": "physical_observation",
            "step": 1,
            "time": 1.0e-12,
            "solver_dt": 1.0e-12,
            "mx": 0.5, "my": 0.5, "mz": 0.7,
            "e_ex": 0.0, "e_demag": 0.0, "e_ext": 0.0, "e_total": 0.0,
            "max_dm_dt": 1e3, "max_h_eff": 1e4, "max_h_demag": 1e3
        }))
        .unwrap();
        s.upsert_scalar_row_with_cache(row_b);
        s.scalar_revision = 2;
        s.latest_scalar_source = Some(CurrentScalarSourceState {
            public_source: Some(crate::schemas::scalars::ScalarObservationSource {
                session_id: "sess-r18-trans".to_string(),
                run_id: "run-r18".to_string(),
                request_scope_epoch: pin.request_scope_epoch.clone(),
                source_step: 1,
                scalar_revision: 2,
            }),
            accepted_live_identity: Some(stage_b_id.clone()),
            active_live_identity: Some(stage_b_id.clone()),
            series: Some(CurrentScalarSeries {
                identity: stage_b_id,
                row_revisions: vec![2],
            }),
        });
    }
    let sess_obs_b = get_session(&state, &grants, &read_ctx)
        .await
        .expect("get_session after stage-b publishes");
    let Some(ObservationData::Session(summary_b)) = sess_obs_b.data else {
        panic!("expected SessionSummary");
    };
    assert!(summary_b.sources.scalars_present);
    let results_obs_b = crate::agent_control::results::get_results(
        &state,
        &grants,
        &read_ctx,
        &fullmag_application::agent_control::ResultsQuery {
            expected: sess_obs_b.ref_pin,
            stage_id: None,
            quantity_ids: Some(vec!["mx_mean".to_string()]),
        },
    )
    .await
    .expect("get_results after stage-b publishes");
    assert_eq!(results_obs_b.availability, Availability::Available);
}
