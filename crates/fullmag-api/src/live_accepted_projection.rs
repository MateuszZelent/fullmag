//! Project durable accepted Study output into the one current live workspace.
//!
//! Accepted workers own RunIntent, task leases, CAS publication, and the
//! immutable artifact catalogs.  This module is only a bounded read-model
//! projector for the Docker API-only lane: it never claims a task, starts a
//! solver, allocates a device, or writes a durable catalog.

mod preparation_failure;

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::error::ApiError;
use crate::types::{
    AppState, CurrentLiveFieldFrameRequest, CurrentLiveFieldGeneration, SessionStateResponse,
};
use fullmag_authoring::SceneExecutionInputIdentity;

const POLL_INTERVAL: Duration = Duration::from_millis(500);
const MODAL_FREQUENCY_DOMAIN_MANIFEST_PATH: &str = "frequency_domain/manifest.v1.json";
const LIVE_PUBLICATION_FENCE_WAIT: Duration = Duration::from_secs(3);
/// Ceiling for retrying one unchanged deferral. Each retry reloads the run's
/// durable outputs, which on a multi-million-cell grid kept a core busy and
/// the API's memory high for as long as the deferral lasted.
const MAX_DEFERRAL_BACKOFF: Duration = Duration::from_secs(30);
/// One slow run used to repeat the same few warnings every poll, all night.
const REPEATED_WARNING_INTERVAL: Duration = Duration::from_secs(300);

/// Admits one warning per key and interval and counts the suppressed repeats.
#[derive(Default)]
struct WarningThrottle {
    admitted: std::collections::BTreeMap<String, (Instant, u64)>,
}

impl WarningThrottle {
    /// `Some(suppressed)` admits a warning and reports how many repeats of it
    /// were withheld since the previous one; `None` withholds this one.
    fn admit(&mut self, key: &str, now: Instant) -> Option<u64> {
        if let Some((last, suppressed)) = self.admitted.get_mut(key) {
            if now.saturating_duration_since(*last) < REPEATED_WARNING_INTERVAL {
                *suppressed = suppressed.saturating_add(1);
                return None;
            }
        }
        let suppressed = self.admitted.remove(key).map_or(0, |(_, count)| count);
        // Keys may contain error text; keep only those still being withheld.
        self.admitted.retain(|_, (last, _)| {
            now.saturating_duration_since(*last) < REPEATED_WARNING_INTERVAL
        });
        self.admitted.insert(key.to_owned(), (now, 0));
        Some(suppressed)
    }
}

/// Shared by every projector: the phases describe one store, not one session.
fn admit_phase_warning(key: &str) -> Option<u64> {
    static THROTTLE: OnceLock<std::sync::Mutex<WarningThrottle>> = OnceLock::new();
    THROTTLE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .admit(key, Instant::now())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RetryProjectionWake {
    session_id: String,
    context_id: u64,
    session_epoch: u64,
    run_id: String,
    execution_input_sha256: String,
    catalog_revision: u64,
}

struct RegisteredRetryProjectionWake {
    registration_id: u64,
    cancel_tx: tokio::sync::watch::Sender<bool>,
    pending: Option<RetryProjectionWake>,
}

static NEXT_RETRY_PROJECTOR_REGISTRATION: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);
static RETRY_PROJECTION_WAKERS: OnceLock<
    std::sync::Mutex<std::collections::HashMap<(String, u64), RegisteredRetryProjectionWake>>,
> = OnceLock::new();

fn retry_projection_wakers(
) -> &'static std::sync::Mutex<
    std::collections::HashMap<(String, u64), RegisteredRetryProjectionWake>,
> {
    RETRY_PROJECTION_WAKERS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

struct RetryProjectionWakerRegistration {
    session_id: String,
    context_id: u64,
    registration_id: u64,
}

impl Drop for RetryProjectionWakerRegistration {
    fn drop(&mut self) {
        let mut wakers = retry_projection_wakers()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let key = (self.session_id.clone(), self.context_id);
        if wakers
            .get(&key)
            .is_some_and(|waker| waker.registration_id == self.registration_id)
        {
            wakers.remove(&key);
        }
    }
}

fn register_retry_projection_waker(
    session_id: String,
    context_id: u64,
    cancel_tx: tokio::sync::watch::Sender<bool>,
) -> RetryProjectionWakerRegistration {
    let registration_id = NEXT_RETRY_PROJECTOR_REGISTRATION
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    retry_projection_wakers()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(
            (session_id.clone(), context_id),
            RegisteredRetryProjectionWake {
                registration_id,
                cancel_tx,
                pending: None,
            },
        );
    RetryProjectionWakerRegistration {
        session_id,
        context_id,
        registration_id,
    }
}

fn projection_deferral_backoff(error: &ApiError, repeated: u32) -> Duration {
    // Recording a heartbeat or committing a worker checkpoint can briefly
    // own the store writer. Retry at the normal poll cadence so identical
    // contention does not stall live samples or performance invalidations.
    if error.code.as_deref() == Some("accepted_projection_store_pending") {
        return Duration::ZERO;
    }
    POLL_INTERVAL
        .saturating_mul(1_u32 << repeated.min(6))
        .min(MAX_DEFERRAL_BACKOFF)
}

/// Diagnostics only: observe the original future without cancelling or replaying it.
/// Box before constructing the returned future: an async function argument would
/// retain the entire operation inline, even before its first poll. Nested large
/// projection futures must not inflate the Tokio task's stack footprint.
pub(crate) fn observe_projection_phase<T>(
    phase: &'static str,
    operation: impl std::future::Future<Output = T>,
) -> impl std::future::Future<Output = T> {
    let mut operation = Box::pin(operation);
    async move {
        let elapsed = ProjectionPhaseTimer::new(phase);
        let result = tokio::select! {
            result = &mut operation => result,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {
                match admit_phase_warning(&format!("pending:{phase}")) {
                    Some(suppressed) => tracing::warn!(phase, suppressed,
                        "accepted projection phase still pending after one second"),
                    None => tracing::debug!(phase,
                        "accepted projection phase still pending after one second"),
                }
                operation.await
            }
        };
        drop(elapsed);
        result
    }
}

pub(crate) struct ProjectionPhaseTimer {
    phase: &'static str,
    started: Instant,
}

impl ProjectionPhaseTimer {
    pub(crate) fn new(phase: &'static str) -> Self {
        Self { phase, started: Instant::now() }
    }
}

impl Drop for ProjectionPhaseTimer {
    fn drop(&mut self) {
        let elapsed = self.started.elapsed();
        if elapsed >= Duration::from_secs(1) {
            let elapsed_ms = elapsed.as_millis() as u64;
            match admit_phase_warning(&format!("slow:{}", self.phase)) {
                Some(suppressed) => tracing::warn!(phase = self.phase, elapsed_ms, suppressed,
                    "accepted projection phase finished slowly"),
                None => tracing::debug!(phase = self.phase, elapsed_ms,
                    "accepted projection phase finished slowly"),
            }
        }
    }
}

#[derive(Debug, Clone)]
struct ProjectionContext {
    session_id: String,
    run_id: String,
    session_epoch: u64,
    scene_revision: u64,
    execution_input: Option<SceneExecutionInputIdentity>,
    api_instance_id: String,
    allow_api_instance_rebind: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectionPublicationFence {
    session_id: String,
    session_status: String,
    run_id: String,
    run_status: String,
    scene_revision: u64,
    state_version: u64,
    scalar_revision: u64,
    solver_profile_revision: u64,
    mesh_revision: u64,
    mesh_build_revision: u64,
    field_catalog_revision: u64,
    field_samples_revision: u64,
    field_quantity_revisions: std::collections::BTreeMap<String, u64>,
    stage_execution_revision: u64,
    simulation_preparation_revision: u64,
    preparation_id: Option<String>,
    accepted_run_id: Option<String>,
    accepted_step_id: Option<String>,
}

impl ProjectionPublicationFence {
    pub(crate) fn capture(snapshot: &SessionStateResponse) -> Result<Self, ApiError> {
        let run = snapshot.run.as_ref().ok_or_else(|| {
            ApiError::conflict_with_code(
                "accepted_projection_current_run_changed",
                "current live run disappeared during accepted projection",
            )
        })?;
        let scene_revision = snapshot
            .scene_document
            .as_ref()
            .map(|scene| scene.revision)
            .ok_or_else(|| {
                ApiError::conflict_with_code(
                    "accepted_projection_current_session_changed",
                    "current live scene disappeared during accepted projection",
                )
            })?;
        Ok(Self {
            session_id: snapshot.session.session_id.clone(),
            session_status: snapshot.session.status.clone(),
            run_id: run.run_id.clone(),
            run_status: run.status.clone(),
            scene_revision,
            state_version: snapshot.state_version,
            scalar_revision: snapshot.scalar_revision,
            solver_profile_revision: snapshot.solver_profile.revision,
            mesh_revision: snapshot.mesh_revision,
            mesh_build_revision: snapshot.mesh_build_revision,
            field_catalog_revision: snapshot.field_catalog_revision,
            field_samples_revision: snapshot.field_samples_revision,
            field_quantity_revisions: snapshot.field_quantity_revisions.clone(),
            stage_execution_revision: snapshot.stage_execution_revision,
            simulation_preparation_revision: snapshot.simulation_preparation_revision,
            preparation_id: snapshot
                .simulation_preparation
                .as_ref()
                .map(|preparation| preparation.preparation_id.clone()),
            accepted_run_id: snapshot
                .mesh_workspace
                .as_ref()
                .and_then(|workspace| workspace.get("accepted_run_id"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            accepted_step_id: snapshot
                .mesh_workspace
                .as_ref()
                .and_then(|workspace| workspace.get("accepted_step_id"))
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct StageJournalDetails {
    reason: Option<String>,
    started_at_unix_ms: Option<u64>,
    completed_at_unix_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CachedStageJournalDetails {
    run_id: String,
    resource_id: Option<String>,
    genesis_digest: Option<String>,
    input_fingerprint: String,
    attempt_id: Option<String>,
    ownership_epoch: Option<u64>,
    lifecycle: fullmag_session::FmsTaskLifecycle,
    watermark: Option<fullmag_session::FmsCoordinatorWatermark>,
    details: StageJournalDetails,
}

impl CachedStageJournalDetails {
    fn matches(&self, run_id: &str, task: &fullmag_session::FmsTaskCatalogEntry) -> bool {
        self.run_id == run_id
            && self.resource_id == task.resource_id
            && self.genesis_digest.as_ref() == task.coordinator_genesis.as_ref().map(|g| &g.checkpoint_sha256)
            && self.input_fingerprint == task.input_fingerprint
            && self.attempt_id == task.attempt_id
            && self.ownership_epoch == task.ownership_epoch
            && self.lifecycle == task.lifecycle
            && self.watermark == task.coordinator_watermark
    }
}

type StageJournalDetailsCache = std::collections::BTreeMap<String, CachedStageJournalDetails>;

#[derive(Debug, Clone, Default)]
struct StageJournalCapture {
    details: StageJournalDetailsCache,
    pending: bool,
}

fn matching_journal_cache(
    catalog: &fullmag_session::FmsRunCatalog, previous: Option<&StageJournalDetailsCache>,
) -> StageJournalDetailsCache {
    catalog.tasks.iter().filter_map(|task| previous.and_then(|cache| cache.get(&task.task_id))
        .filter(|entry| entry.matches(&catalog.run_id, task))
        .map(|entry| (task.task_id.clone(), entry.clone()))).collect()
}

fn journal_identity(catalog: &fullmag_session::FmsRunCatalog) -> String {
    fullmag_session::canonical_json_sha256(&json!({"run": catalog.run_id,
        "tasks": catalog.tasks.iter().map(|task| json!([task.task_id, task.input_fingerprint,
            task.attempt_id, task.ownership_epoch, task.lifecycle, task.coordinator_watermark,
            task.resource_id, task.coordinator_genesis.as_ref().map(|g| &g.checkpoint_sha256)]))
            .collect::<Vec<_>>() }))
}

fn journal_retry_due(cursor: &ProjectionCursor, identity: &str, now: Instant) -> bool {
    !cursor.stage_journal_pending || cursor.stage_journal_identity != identity
        || cursor.stage_journal_retry_after.is_none_or(|deadline| now >= deadline)
}

fn journal_retry_schedule(
    previous: Option<&ProjectionCursor>, identity: &str, pending: bool, attempted: bool, now: Instant,
) -> (Option<Instant>, Duration) {
    if !pending { return (None, Duration::ZERO); }
    let previous = previous.filter(|cursor| cursor.stage_journal_pending && cursor.stage_journal_identity == identity);
    if let Some(cursor) = previous.filter(|_| !attempted) {
        return (cursor.stage_journal_retry_after, cursor.stage_journal_retry_delay);
    }
    let delay = previous.map_or(Duration::from_secs(1), |cursor|
        cursor.stage_journal_retry_delay.saturating_mul(2).min(MAX_DEFERRAL_BACKOFF));
    (Some(now + delay), delay)
}

#[derive(Debug, Clone, PartialEq)]
struct ProjectionCursor {
    preparation_key: Option<preparation_failure::FailureKey>,
    api_instance_id: String,
    session_id: String,
    session_epoch: u64,
    scene_revision: u64,
    /// Computational input digest; when present it binds the cursor instead of
    /// the raw scene revision, so metadata-only edits keep the cursor.
    execution_input_sha256: Option<String>,
    run_id: String,
    run_revision: u64,
    artifact_revision: Option<u64>,
    status: &'static str,
    solver_profile_identity: Option<String>,
    solver_profile_provenance_key: Option<(String, String, u64, u64)>,
    active_limit_approval: Option<crate::types::ActiveLimitApprovalState>,
    latest_output_identity: Option<String>,
    latest_state_order: Option<usize>,
    live_observation_identity: Option<String>,
    live_observation_sequence: Option<u64>,
    live_magnetization_sequence: Option<u64>,
    live_field_sequence: Option<u64>,
    live_modal_progress_identity: Option<String>,
    live_modal_progress_sequence: Option<u64>,
    stage_execution: crate::types::StageExecutionState,
    stage_journal_details: StageJournalDetailsCache,
    stage_journal_pending: bool,
    stage_journal_identity: String,
    stage_journal_retry_after: Option<Instant>,
    stage_journal_retry_delay: Duration,
    recovered_modal_solution_set_id: Option<String>,
    solutions_commit_revision: Option<String>,
}

#[derive(Debug, Clone)]
struct VerifiedOutput {
    task_id: String,
    attempt_id: String,
    ownership_epoch: u64,
    task_order: usize,
    step_id: String,
    case_id: String,
    object_ref: String,
    data_kind: String,
    accepted_state_ref: Option<fullmag_quantities::AcceptedStateRef>,
    decoded: fullmag_application::DecodedStudyArtifact,
    completion: Option<fullmag_ir::StageCompletionIR>,
}

#[derive(Debug, Clone)]
struct CompletedModalEigenProjection {
    source: crate::modal_artifact_source::ModalArtifactSource,
    step_id: String,
    is_recovered: bool,
    recovery_solution_set_id: Option<String>,
}

impl CompletedModalEigenProjection {
    fn analysis_root(&self) -> Option<&std::path::Path> {
        self.source.local_root()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AcceptedSolverProfileMeta {
    run_id: String,
    task_id: String,
    step_id: String,
    stage_sequence: u64,
    attempt_id: String,
    ownership_epoch: u64,
}

#[derive(Debug, Clone)]
struct DurableProjection {
    preparation_key: Option<preparation_failure::FailureKey>,
    previous_preparation_key: Option<preparation_failure::FailureKey>,
    failed_preparation: Option<crate::types::SimulationPreparationSnapshot>,
    // Retain the catalog lifecycle separately while a preparation failure
    // overlays one pending stage. A retry can reuse the verified outputs.
    pending_stages: Option<crate::types::StageExecutionState>,
    requested_device: String,
    run_catalog_revision: u64,
    artifact_catalog_revision: Option<u64>,
    terminal_without_outputs: bool,
    status: &'static str,
    modal_eigen_root: Option<CompletedModalEigenProjection>,
    recovered_modal_solution_set_id: Option<String>,
    solutions_commit_revision: Option<String>,
    frequency_response_root: Option<std::path::PathBuf>,
    transport_fields_root: Option<std::path::PathBuf>,
    hysteresis_root: Option<std::path::PathBuf>,
    accepted_runtime_capabilities: Option<fullmag_runner::BackendCapabilities>,
    accepted_runtime_mode: Option<fullmag_ir::ExecutionMode>,
    accepted_execution_proof: Option<crate::types::AcceptedExecutionProof>,
    launcher_device_override: Option<crate::types::LauncherDeviceOverrideProvenance>,
    active_limit_approval: Option<crate::types::ActiveLimitApprovalState>,
    command_id: Option<String>,
    recovered_compute: Option<crate::types::TrackedCommandRecord>,
    pending_failure: Option<(String, String)>,
    preclaim_cancellations: Vec<(String, String)>,
    /// Runtime capabilities of the finished step, including the resolved
    /// quantity registry that admits its published fields for reading.
    resolved_capabilities: Option<fullmag_runner::BackendCapabilities>,
    latest_state: Option<VerifiedOutput>,
    latest_total_energy: Option<fullmag_application::StudyScalarArtifact>,
    terminal_stats: Option<(fullmag_runner::StepStats, crate::types::AcceptedLiveScalarIdentity)>,
    active_scalar_series: Option<crate::types::AcceptedLiveScalarIdentity>,
    latest_output_identity: Option<String>,
    latest_state_order: Option<usize>,
    live_observation: Option<(usize, crate::accepted_study_worker::AcceptedLiveObservation)>,
    retained_live_fields: Option<crate::accepted_study_worker::AcceptedLiveObservation>,
    live_observation_identity: Option<String>,
    live_observation_sequence: Option<u64>,
    live_magnetization_sequence: Option<u64>,
    live_field_sequence: Option<u64>,
    live_modal_progress_identity: Option<String>,
    live_modal_progress_sequence: Option<u64>,
    solver_profile: Option<crate::schemas::diagnostics::SolverProfileResource>,
    solver_profile_meta: Option<AcceptedSolverProfileMeta>,
    stage_execution: crate::types::StageExecutionState,
    stage_journal_details: StageJournalDetailsCache,
    stage_journal_pending: bool,
    stage_journal_identity: String,
    stage_journal_attempted: bool,
}

/// Start the read-only accepted-output projector for the Docker API-only
/// Spawn a per-session read-model projector that runs independently for `state`'s
/// bound `LiveSessionContext` and exits cleanly when cancelled on session close.
pub(crate) fn spawn_for_session(state: Arc<AppState>, session_id: String) {
    #[cfg(test)]
    let enabled =
        crate::live_accepted_execution::docker_api_only_runtime() || state.force_session_projector_for_test;
    #[cfg(not(test))]
    let enabled = crate::live_accepted_execution::docker_api_only_runtime();
    if !enabled {
        return;
    }
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let context_id = state.bound_session.context_id;
    state.register_session_projector(session_id.clone(), context_id, cancel_tx.clone());
    let wake_registration =
        register_retry_projection_waker(session_id, context_id, cancel_tx);
    tokio::spawn(run_projector_loop(
        state,
        Some(cancel_rx),
        Some(wake_registration),
    ));
}

/// Legacy single-slot projector entrypoint retained only for compatibility in tests.
#[allow(dead_code)]
pub(crate) fn spawn(state: Arc<AppState>) {
    if !crate::live_accepted_execution::docker_api_only_runtime() {
        return;
    }
    tokio::spawn(run_projector_loop(state, None, None));
}

/// Wake the one existing session projector after a durable, exact task retry.
/// The store write has already verified the task/attempt and returned the new
/// catalog revision. Stage execution and mesh workspace are mutable projections
/// and may still describe a predecessor or lag behind the committed retry.
pub(crate) async fn wake_after_exact_retry(
    state: &AppState,
    run_id: &str,
    task_id: &str,
    catalog_revision: u64,
) -> bool {
    if catalog_revision == 0 {
        return false;
    }
    let mut matching_targets = Vec::new();
    for (session_id, context) in state.all_live_sessions() {
        let session_epoch = context
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire);
        let snapshot = context.current_live_state.read().await.clone();
        let Some(snapshot) = snapshot else { continue; };
        if let Some(target) = retry_projection_wake_for_snapshot(
            &snapshot,
            &session_id,
            context.context_id,
            session_epoch,
            run_id,
            task_id,
            catalog_revision,
        ) {
            matching_targets.push(target);
        }
    }
    // Run IDs are globally unique, but require one exact live match anyway so
    // a duplicate or stale session can never wake more than one owner.
    let [target] = matching_targets.as_slice() else { return false; };

    // Preserve the established lock order: the per-session owner map is
    // checked before the private wake slot, and neither lock crosses an await.
    let projectors = state
        .live_session_projectors
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some((context_id, cancel_tx)) = projectors.get(&target.session_id) else {
        return false;
    };
    if *context_id != target.context_id || *cancel_tx.borrow() {
        return false;
    }
    let mut wakers = retry_projection_wakers()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(waker) = wakers.get_mut(&(target.session_id.clone(), target.context_id)) else {
        return false;
    };
    if !waker.cancel_tx.same_channel(cancel_tx) {
        return false;
    }
    waker.pending = Some(match waker.pending.take() {
        Some(previous) if retry_projection_wake_has_same_identity(&previous, &target) => {
            if previous.catalog_revision >= target.catalog_revision {
                previous
            } else {
                target.clone()
            }
        }
        _ => target.clone(),
    });
    if cancel_tx.send(false).is_ok() {
        true
    } else {
        waker.pending = None;
        false
    }
}

fn retry_projection_wake_for_snapshot(
    snapshot: &SessionStateResponse,
    session_id: &str,
    context_id: u64,
    session_epoch: u64,
    run_id: &str,
    _task_id: &str,
    catalog_revision: u64,
) -> Option<RetryProjectionWake> {
    if catalog_revision == 0
        || snapshot.session.session_id != session_id
        || snapshot.run.as_ref().is_none_or(|run| {
            run.run_id != run_id || run.session_id != session_id
        })
    {
        return None;
    }
    // The durable writer checked the exact task, failed attempt, exit receipt,
    // released lease, and committed this revision. The live stage list can be
    // absent or stale while that commit is being projected, so use the exact
    // registered session/run and the revision fence instead of mutable display
    // carriers or command IDs.
    let task_stage_is_projected = snapshot
        .stage_execution
        .as_ref()
        .is_some_and(|execution| {
            execution.stages.iter().any(|stage| {
                stage.stage_id.as_deref().is_some_and(|stage_id| {
                    fullmag_session::task_id_for_study_step(run_id, stage_id)
                        .is_ok_and(|projected_task| projected_task.as_str() == _task_id)
                })
            })
        });
    if !task_stage_is_projected {
        tracing::debug!(
            session_id,
            run_id,
            task_id = _task_id,
            "accepted retry targets a run whose live stage list is not current yet"
        );
    }
    let scene = snapshot.scene_document.as_ref()?;
    let execution_input_sha256 = crate::live_execution_binding::input_identity(scene)
        .ok()?
        .sha256;
    Some(RetryProjectionWake {
        session_id: session_id.into(),
        context_id,
        session_epoch,
        run_id: run_id.into(),
        execution_input_sha256,
        catalog_revision,
    })
}

fn retry_projection_wake_has_same_run(
    left: &RetryProjectionWake,
    right: &RetryProjectionWake,
) -> bool {
    left.session_id == right.session_id
        && left.context_id == right.context_id
        && left.session_epoch == right.session_epoch
        && left.run_id == right.run_id
}

fn retry_projection_wake_has_same_identity(
    left: &RetryProjectionWake,
    right: &RetryProjectionWake,
) -> bool {
    retry_projection_wake_has_same_run(left, right)
        && left.execution_input_sha256 == right.execution_input_sha256
}

fn pending_retry_projection_wake(
    registration: &RetryProjectionWakerRegistration,
) -> Option<RetryProjectionWake> {
    let mut wakers = retry_projection_wakers()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let waker = wakers.get_mut(&(registration.session_id.clone(), registration.context_id))?;
    (waker.registration_id == registration.registration_id)
        .then(|| waker.pending.clone())
        .flatten()
}

fn clear_observed_retry_projection_wake(
    registration: &RetryProjectionWakerRegistration,
    observed: &RetryProjectionWake,
    observed_revision: u64,
) {
    let mut wakers = retry_projection_wakers()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(waker) = wakers.get_mut(&(registration.session_id.clone(), registration.context_id)) else {
        return;
    };
    if waker.registration_id != registration.registration_id {
        return;
    }
    if waker.pending.as_ref().is_some_and(|pending| {
        retry_projection_wake_has_same_identity(pending, observed)
            && pending.catalog_revision <= observed_revision
    }) {
        waker.pending = None;
    }
}

fn clear_stale_retry_projection_wake(
    registration: &RetryProjectionWakerRegistration,
    stale: &RetryProjectionWake,
) {
    let mut wakers = retry_projection_wakers()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(waker) = wakers.get_mut(&(registration.session_id.clone(), registration.context_id)) else {
        return;
    };
    if waker.registration_id == registration.registration_id
        && waker.pending.as_ref().is_some_and(|pending| {
            retry_projection_wake_has_same_identity(pending, stale)
        })
    {
        waker.pending = None;
    }
}

async fn run_projector_loop(
    state: Arc<AppState>,
    mut cancel_rx: Option<tokio::sync::watch::Receiver<bool>>,
    wake_registration: Option<RetryProjectionWakerRegistration>,
) {
    let mut interval = tokio::time::interval(POLL_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut cursor: Option<ProjectionCursor> = None;
    let mut study_cache: Option<Arc<fullmag_runtime_control::AcceptedStudySnapshot>> = None;
    // Last live quantity demand published beside a run (run id, quantities).
    let mut published_demand: Option<(String, Vec<String>)> = None;
    let mut performance = crate::accepted_run_performance::InvalidationCursor::default();
    // The poll repeats every interval; report each distinct deferral once.
    let mut last_deferral: Option<String> = None;
    let mut repeated_deferrals: u32 = 0;
    // A success between two deferrals resets `last_deferral`, so alternating
    // contention also needs a bound that survives it.
    let mut deferral_warnings = WarningThrottle::default();
    let wake_registration = wake_registration;
    loop {
        if let Some(rx) = cancel_rx.as_mut() {
            if *rx.borrow() {
                break;
            }
            tokio::select! {
                changed = rx.changed() => {
                    if changed.is_err() || *rx.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {}
            }
        } else {
            interval.tick().await;
        }
        // The recorder advances independently of solver callbacks. Reuse
        // this bounded tick without rebuilding physics/read-model state.
        if let Err(error) = crate::accepted_run_performance::publish_if_changed(&state, &mut performance).await {
            tracing::debug!(error = %error, "automatic performance invalidation deferred");
        }
        let mut retry_wake = wake_registration
            .as_ref()
            .and_then(pending_retry_projection_wake);
        if let (Some(registration), Some(wake)) = (wake_registration.as_ref(), retry_wake.as_ref()) {
            if retry_projection_wake_is_stale(&state, wake).await {
                clear_stale_retry_projection_wake(registration, wake);
                retry_wake = None;
            }
        }
        let poll_result = observe_projection_phase("poll", poll_once(
            &state, &mut cursor, &mut study_cache, &mut published_demand, retry_wake.as_ref(),
        )).await;
        if let (Some(registration), Some(wake)) = (wake_registration.as_ref(), retry_wake.as_ref()) {
            if retry_projection_wake_is_stale(&state, wake).await {
                clear_stale_retry_projection_wake(registration, wake);
            } else if poll_result.is_ok() {
                if let Ok(Some(context)) = capture_context(&state).await {
                    if retry_projection_wake_targets_context(&state, &context, wake)
                        && cursor.as_ref().is_some_and(|observed| {
                            cursor_matches_context(observed, &context)
                                && observed.run_revision >= wake.catalog_revision
                        })
                    {
                        let observed_revision = cursor
                            .as_ref()
                            .map(|observed| observed.run_revision)
                            .unwrap_or_default();
                        clear_observed_retry_projection_wake(
                            registration,
                            wake,
                            observed_revision,
                        );
                    }
                }
            }
        }
        match poll_result {
            Ok(()) => {
                last_deferral = None;
                repeated_deferrals = 0;
                // This poller is the Docker runtime's publication path. A
                // finished run publishes nothing more, yet the path stays
                // live; without this the session turned `disconnected`
                // 45 s after a run and rejected every further command.
                crate::router_v2::handlers::sessions::status::record_current_live_heartbeat(
                    &state,
                )
                .await;
            }
            Err(error) => {
                let detail = error.to_string();
                if last_deferral.as_deref() != Some(detail.as_str()) {
                    match deferral_warnings.admit(&detail, Instant::now()) {
                        Some(suppressed) => tracing::warn!(
                            code = ?error.code,
                            error = %error,
                            suppressed,
                            "accepted live read-model projection deferred"
                        ),
                        None => tracing::debug!(
                            code = ?error.code,
                            error = %error,
                            "accepted live read-model projection deferred"
                        ),
                    }
                    last_deferral = Some(detail);
                    repeated_deferrals = 0;
                } else {
                    // Back off an unchanged deferral; a new run, session
                    // or error still retries on the next interval.
                    repeated_deferrals = repeated_deferrals.saturating_add(1);
                    let backoff = projection_deferral_backoff(&error, repeated_deferrals);
                    if !backoff.is_zero() {
                        if let Some(rx) = cancel_rx.as_mut() {
                            tokio::select! {
                                changed = rx.changed() => {
                                    if changed.is_err() || *rx.borrow() {
                                        break;
                                    }
                                }
                                _ = tokio::time::sleep(backoff) => {}
                            }
                        } else {
                            tokio::time::sleep(backoff).await;
                        }
                    }
                }
            }
        }
    }
}

async fn retry_projection_wake_is_stale(state: &AppState, wake: &RetryProjectionWake) -> bool {
    if wake.context_id != state.bound_session.context_id
        || state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire)
            != wake.session_epoch
    {
        return true;
    }
    let current = state.current_live_state.read().await;
    let Some(snapshot) = current.as_ref() else {
        return true;
    };
    if snapshot.session.session_id != wake.session_id
        || snapshot.run.as_ref().is_none_or(|run| {
            run.run_id != wake.run_id || run.session_id != wake.session_id
        })
    {
        return true;
    }
    let Some(scene) = snapshot.scene_document.as_ref() else {
        return true;
    };
    let Ok(identity) = crate::live_execution_binding::input_identity(scene) else {
        return true;
    };
    identity.sha256 != wake.execution_input_sha256
}

impl DurableProjection {
    /// Read the field and its domain from the same stage, even when a later
    /// independent task finishes while an earlier one is still publishing.
    fn preferred_live_observation(&self) -> Option<&crate::accepted_study_worker::AcceptedLiveObservation> {
        // Closed-loop inspections retain their last progress header after
        // completion. It belongs to stage diagnostics, not a physical frame.
        self.live_observation.as_ref()
            .filter(|(_, observation)| observation.header.operation_progress.is_none())
            .and_then(|(order, observation)| {
                self.latest_state_order.is_none_or(|output_order| *order >= output_order)
                    .then_some(observation)
            })
    }
}

/// Computes a lightweight post-commit revision fingerprint from committed
/// `solutions/<id>/manifest.json` files only (ignoring uncommitted `mkdir`
/// subdirectories created before `publish_locked` writes `manifest.json`).
async fn solutions_commit_revision_async(store_root: &std::path::Path) -> Option<String> {
    let solutions_dir = store_root.join("solutions");
    let mut entries = tokio::fs::read_dir(&solutions_dir).await.ok()?;
    let mut committed = Vec::<(String, u64, u128, u64)>::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name().to_string_lossy().into_owned();
        let manifest_path = entry.path().join("manifest.json");
        let Ok(meta) = tokio::fs::metadata(&manifest_path).await else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        #[cfg(unix)]
        let inode = std::os::unix::fs::MetadataExt::ino(&meta);
        #[cfg(not(unix))]
        let inode = 0_u64;
        committed.push((name, meta.len(), mtime_nanos, inode));
    }
    committed.sort_by(|a, b| a.0.cmp(&b.0));
    Some(fullmag_session::hex_sha256(
        &serde_json::to_vec(&committed).unwrap_or_default(),
    ))
}

fn solutions_commit_revision_sync(store_root: &std::path::Path) -> Option<String> {
    let solutions_dir = store_root.join("solutions");
    let entries = std::fs::read_dir(&solutions_dir).ok()?;
    let mut committed = Vec::<(String, u64, u128, u64)>::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let manifest_path = entry.path().join("manifest.json");
        let Ok(meta) = std::fs::metadata(&manifest_path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        #[cfg(unix)]
        let inode = std::os::unix::fs::MetadataExt::ino(&meta);
        #[cfg(not(unix))]
        let inode = 0_u64;
        committed.push((name, meta.len(), mtime_nanos, inode));
    }
    committed.sort_by(|a, b| a.0.cmp(&b.0));
    Some(fullmag_session::hex_sha256(
        &serde_json::to_vec(&committed).unwrap_or_default(),
    ))
}

async fn poll_once(
    state: &Arc<AppState>,
    cursor: &mut Option<ProjectionCursor>,
    study_cache: &mut Option<Arc<fullmag_runtime_control::AcceptedStudySnapshot>>,
    published_demand: &mut Option<(String, Vec<String>)>,
    retry_wake: Option<&RetryProjectionWake>,
) -> Result<(), ApiError> {
    let Some(context) = capture_context(state).await? else {
        return Ok(());
    };
    let matching_retry_wake = if let Some(wake) = retry_wake {
        retry_projection_wake_matches_context(state, &context, cursor, wake)
    } else {
        false
    };
    // A terminal run whose final state is already projected has nothing left
    // to publish. Editing the model after it (the normal live workflow between
    // commands) changes the input identity and must not retry it forever.
    let should_skip_terminal = if matching_retry_wake {
        false
    } else if let Some(previous) = cursor.as_ref().filter(|previous| {
        previous.run_id == context.run_id
            && previous.session_id == context.session_id
            && previous.session_epoch == context.session_epoch
            && matches!(previous.status, "completed" | "failed" | "cancelled")
            && (!previous.stage_journal_pending || !cursor_matches_context(previous, &context))
    }) {
        if previous.status == "failed"
            && previous.recovered_modal_solution_set_id.is_none()
            && previous
                .stage_execution
                .stages
                .iter()
                .any(|stage| stage.kind.as_deref() == Some("eigenmodes"))
        {
            let current_solutions_rev = match state.submit_store_root.as_deref() {
                Some(store_root) => solutions_commit_revision_async(store_root).await,
                None => None,
            };
            current_solutions_rev == previous.solutions_commit_revision
        } else {
            true
        }
    } else {
        false
    };
    if should_skip_terminal {
        // Release the projected run's Study; a next run has its own intent.
        *study_cache = None;
        return Ok(());
    }
    let Some(store_root) = state.submit_store_root.clone() else {
        return Ok(());
    };
    // The displayed and recently read quantities bound the worker's live
    // field capture; publish them before reading this tick's observation.
    crate::live_field_demand::publish_live_demand(
        state,
        &store_root,
        &context.run_id,
        published_demand,
    )
    .await;
    let expected = context.clone();
    let previous_cursor = cursor.clone();
    let workspace_db_override = state.workspace_db_path_override.clone();
    let mut cached_study = study_cache.take();
    let (load_result, cached_study) = observe_projection_phase("durable_load", tokio::task::spawn_blocking(move || {
        let projection = load_durable_projection_for_poll(
            &store_root,
            &expected,
            previous_cursor.as_ref(),
            &mut cached_study,
            workspace_db_override.as_deref(),
        );
        (projection, cached_study)
    }))
    .await
    .map_err(|error| ApiError::internal(format!("accepted projection task failed: {error}")))?;
    *study_cache = cached_study;
    let (projection, observed_solutions_rev) = load_result?;
    let Some(mut projection) = projection else {
        if let (Some(previous), Some(observed_rev)) = (
            cursor.as_mut().filter(|previous| {
                previous.run_id == context.run_id && cursor_matches_context(previous, &context)
            }),
            observed_solutions_rev,
        ) {
            previous.solutions_commit_revision = observed_rev;
        }
        return Ok(());
    };
    let (stage_journal_retry_after, stage_journal_retry_delay) = journal_retry_schedule(
        cursor.as_ref().filter(|cursor| cursor_matches_context(cursor, &context)),
        &projection.stage_journal_identity, projection.stage_journal_pending,
        projection.stage_journal_attempted, Instant::now(),
    );
    let next_cursor = ProjectionCursor {
        preparation_key: projection.preparation_key.clone(),
        api_instance_id: context.api_instance_id.clone(),
        session_id: context.session_id.clone(),
        session_epoch: context.session_epoch,
        scene_revision: context.scene_revision,
        execution_input_sha256: context
            .execution_input
            .as_ref()
            .map(|identity| identity.sha256.clone()),
        run_id: context.run_id.clone(),
        run_revision: projection.run_catalog_revision,
        artifact_revision: projection.artifact_catalog_revision,
        status: projection.status,
        solver_profile_identity: projection.solver_profile.as_ref().map(profile_content_identity).transpose()?,
        solver_profile_provenance_key: projection.solver_profile_meta.as_ref().map(|meta| {
            (
                meta.task_id.clone(),
                meta.attempt_id.clone(),
                meta.ownership_epoch,
                meta.stage_sequence,
            )
        }),
        active_limit_approval: projection.active_limit_approval.clone(),
        latest_state_order: projection.latest_state_order,
        latest_output_identity: projection.latest_output_identity.clone(),
        live_observation_identity: projection.live_observation_identity.clone(),
        live_observation_sequence: projection.live_observation_sequence,
        live_magnetization_sequence: projection.live_magnetization_sequence,
        live_field_sequence: projection.live_field_sequence,
        live_modal_progress_identity: projection.live_modal_progress_identity.clone(),
        live_modal_progress_sequence: projection.live_modal_progress_sequence,
        stage_execution: projection.pending_stages.as_ref().unwrap_or(&projection.stage_execution).clone(),
        stage_journal_details: projection.stage_journal_details.clone(),
        stage_journal_pending: projection.stage_journal_pending,
        stage_journal_identity: projection.stage_journal_identity.clone(),
        stage_journal_retry_after,
        stage_journal_retry_delay,
        recovered_modal_solution_set_id: projection.recovered_modal_solution_set_id.clone(),
        solutions_commit_revision: projection.solutions_commit_revision.clone(),
    };
    if cursor.as_ref() == Some(&next_cursor) {
        return Ok(());
    }
    // Publish a stage-specific pinned domain before admitting the output.
    // Preparation performs catalog/plan validation outside the transition
    // fence and uses its own exact final CAS.
    let mut running_capabilities = None;
    let stage_preparation = observe_projection_phase("stage_preparation", async {
        if projection.terminal_without_outputs {
            // A terminal catalog without outputs still carries authoritative
            // lifecycle state. Do not require preparation/materialization or clear
            // existing live fields before publishing that terminal state.
            Ok(None)
        } else if let Some(observation) = projection.preferred_live_observation() {
            ensure_stage_preparation_for_step(state, &context, ProjectionStageSource::Live(&observation.header))
                .await
            .and_then(|prepared| {
                if observation.magnetization_values.is_some() {
                    validate_live_magnetization_domain(observation, &prepared.execution_plan)?;
                }
                if let Some(retained) = projection.retained_live_fields.as_ref() {
                    validate_live_magnetization_domain(retained, &prepared.execution_plan)?;
                }
                if !matches!(projection.status, "completed" | "failed" | "cancelled") {
                    running_capabilities = accepted_runtime_problem(
                        study_cache.as_deref(),
                        &context.run_id,
                        &observation.header.step_id,
                    )
                        .and_then(|problem| {
                            running_runtime_capabilities(
                                problem,
                                &prepared.execution_plan,
                                &observation.header.realization,
                            )
                        })
                        .map(|capabilities| (capabilities, prepared.execution_plan.common.execution_mode));
                }
                Ok(None)
            })
        } else {
            ensure_stage_preparation(state, &context, &projection).await
        }
    }).await;
    let prepared_state_domain = match stage_preparation {
        Ok(prepared) => prepared,
        Err(error) => {
            if let Err(clear_error) = invalidate_rejected_preparation(state, &context, &error).await {
                tracing::error!(
                    error = %clear_error,
                    "failed to clear stale accepted magnetization after domain admission failure"
                );
            }
            return Err(error);
        }
    };
    if let Some((capabilities, mode)) = running_capabilities {
        if let Some(observation) = projection.preferred_live_observation() {
            if observation
                .header
                .stats
                .as_ref()
                .is_some_and(|stats| stats.kind.is_physical_observation())
            {
                projection.accepted_execution_proof =
                    build_accepted_execution_proof_from_capabilities(
                        &context.run_id,
                        &observation.header.task_id,
                        &observation.header.step_id,
                        &observation.header.attempt_id,
                        observation.header.ownership_epoch,
                        &capabilities,
                        mode,
                        None,
                        "accepted_live_observation",
                    );
            }
        }
        projection.accepted_runtime_capabilities = Some(capabilities);
        projection.accepted_runtime_mode = Some(mode);
    }
    if matches!(projection.status, "completed" | "failed" | "cancelled") {
        if let Some(output) = projection.latest_state.as_ref() {
            if let fullmag_application::DecodedStudyArtifact::MagnetizationState(state_output) =
                &output.decoded
            {
                let prepared = if let Some(prepared) = prepared_state_domain {
                    prepared
                } else {
                    let prepared = ensure_stage_preparation_for_step(
                        state,
                        &context,
                        ProjectionStageSource::Output(output, projection.artifact_catalog_revision),
                    )
                    .await?;
                    validate_accepted_state_domain(
                        state_output,
                        &prepared.execution_plan,
                        &prepared.plan_fingerprint,
                        context.run_id.as_str(),
                        output.step_id.as_str(),
                        output.accepted_state_ref.as_ref(),
                    ).map_err(rejected_output_layout)?;
                    prepared
                };
                projection.accepted_runtime_capabilities = accepted_runtime_problem(
                    study_cache.as_deref(),
                    &context.run_id,
                    &output.step_id,
                )
                    .and_then(|problem| {
                        accepted_runtime_capabilities_for_state(
                            problem,
                            &prepared.execution_plan,
                            &prepared.plan_fingerprint,
                            context.run_id.as_str(),
                            output,
                        )
                    });
                if let Some(capabilities) = projection.accepted_runtime_capabilities.as_ref() {
                    let mode = prepared.execution_plan.common.execution_mode;
                    projection.accepted_runtime_mode = Some(mode);
                    projection.accepted_execution_proof =
                        build_accepted_execution_proof_from_capabilities(
                            &context.run_id,
                            &output.task_id,
                            &output.step_id,
                            &output.attempt_id,
                            output.ownership_epoch,
                            capabilities,
                            mode,
                            extract_device_identity_from_provenance(&state_output.provenance),
                            "accepted_terminal_state_provenance",
                        );
                }
            }
        }
        if projection.accepted_execution_proof.is_none() {
            if let Some((stats, identity)) = projection.terminal_stats.as_ref() {
                if stats.kind.is_physical_observation() {
                    projection.accepted_execution_proof =
                        Some(crate::types::AcceptedExecutionProof {
                            run_id: identity.run_id.clone(),
                            task_id: identity.task_id.clone(),
                            step_id: identity.step_id.clone(),
                            attempt_id: identity.attempt_id.clone(),
                            ownership_epoch: identity.ownership_epoch,
                            solve_started: true,
                            executed_lane: None,
                            proof_source: "accepted_terminal_scalar".to_string(),
                        });
                }
            }
        }
    }
    // Register the exact attempt only after its projection passes the publication fence.
    let texture_stream = projection.preferred_live_observation().map(|o| o.header.clone());
    observe_projection_phase("apply", apply_projection(state, &context, projection)).await?;
    if let (Some(root), Some(header)) = (state.submit_store_root.as_deref(), texture_stream) {
        state.live_textures.register_accepted_stream(&context.session_id, context.session_epoch, root, header);
    }
    *cursor = Some(next_cursor);
    Ok(())
}

fn retry_projection_wake_matches_context(
    state: &AppState,
    context: &ProjectionContext,
    cursor: &Option<ProjectionCursor>,
    wake: &RetryProjectionWake,
) -> bool {
    if !retry_projection_wake_targets_context(state, context, wake) {
        return false;
    }
    cursor.as_ref().is_none_or(|previous| {
        !cursor_matches_context(previous, context)
            || previous.run_revision < wake.catalog_revision
    })
}

fn retry_projection_wake_targets_context(
    state: &AppState,
    context: &ProjectionContext,
    wake: &RetryProjectionWake,
) -> bool {
    wake.context_id == state.bound_session.context_id
        && wake.session_id == context.session_id
        && wake.session_epoch == context.session_epoch
        && wake.run_id == context.run_id
        && context
            .execution_input
            .as_ref()
            .is_some_and(|identity| identity.sha256 == wake.execution_input_sha256)
}

async fn capture_context(state: &AppState) -> Result<Option<ProjectionContext>, ApiError> {
    let (session_id, run_id, scene_revision, execution_input) = {
        let current = state.current_live_state.read().await;
        let Some(snapshot) = current.as_ref() else {
            return Ok(None);
        };
        if !snapshot_accepts_live_projection(snapshot) {
            return Ok(None);
        }
        let Some(run) = snapshot.run.as_ref() else {
            return Ok(None);
        };
        let Some(scene) = snapshot.scene_document.as_ref() else {
            return Ok(None);
        };
        if run.run_id.trim().is_empty() || snapshot.session.session_id.trim().is_empty() {
            return Ok(None);
        }
        (
            snapshot.session.session_id.clone(),
            run.run_id.clone(),
            scene.revision,
            crate::live_execution_binding::input_identity(scene)?,
        )
    };
    let reattach = state.accepted_run_reattach_identity.read().await;
    let session_epoch = state
        .current_live_session_epoch
        .load(std::sync::atomic::Ordering::Acquire);
    let allow_api_instance_rebind = reattach.as_ref().is_some_and(|identity| {
        identity.matches(&run_id, &session_id, session_epoch, scene_revision)
    });
    Ok(Some(ProjectionContext {
        session_id,
        run_id,
        session_epoch,
        scene_revision,
        execution_input: Some(execution_input),
        api_instance_id: state.request_scope_instance_id.clone(),
        allow_api_instance_rebind,
    }))
}

fn load_durable_projection_for_poll(
    store_root: &std::path::Path,
    context: &ProjectionContext,
    previous_cursor: Option<&ProjectionCursor>,
    study_cache: &mut Option<Arc<fullmag_runtime_control::AcceptedStudySnapshot>>,
    workspace_db_override: Option<&std::path::Path>,
) -> Result<(Option<DurableProjection>, Option<Option<String>>), ApiError> {
    let mut observed_solutions_rev = None;
    let projection = load_durable_projection_with_journal_and_revision(
        store_root,
        context,
        previous_cursor,
        study_cache,
        &mut load_stage_journal_details,
        Some(&mut observed_solutions_rev),
        workspace_db_override,
    )?;
    Ok((projection, observed_solutions_rev))
}

#[cfg_attr(not(test), allow(dead_code))]
fn load_durable_projection(
    store_root: &std::path::Path,
    context: &ProjectionContext,
    previous_cursor: Option<&ProjectionCursor>,
    study_cache: &mut Option<Arc<fullmag_runtime_control::AcceptedStudySnapshot>>,
) -> Result<Option<DurableProjection>, ApiError> {
    load_durable_projection_with_journal(store_root, context, previous_cursor, study_cache,
        &mut load_stage_journal_details)
}

fn retained_live_fields_are_admitted(
    latest: &crate::accepted_study_worker::AcceptedLiveObservation,
    retained: &crate::accepted_study_worker::AcceptedLiveObservation,
    latest_magnetization_sequence: Option<u64>,
) -> bool {
    let latest_header = &latest.header;
    let retained_header = &retained.header;
    if latest_header.run_id != retained_header.run_id
        || latest_header.task_id != retained_header.task_id
        || latest_header.step_id != retained_header.step_id
        || latest_header.attempt_id != retained_header.attempt_id
        || latest_header.ownership_epoch != retained_header.ownership_epoch
        || latest_header.realization != retained_header.realization
        || retained_header.sequence > latest_header.sequence
    {
        return false;
    }
    let Some(reference) = retained_header.magnetization.as_ref() else {
        return false;
    };
    if reference.sequence > retained_header.sequence {
        return false;
    }

    latest_header.magnetization.is_none()
        || latest_magnetization_sequence
            .is_some_and(|latest_sequence| reference.sequence <= latest_sequence)
}

type StageJournalLoader<'a> = dyn FnMut(&fullmag_session::SessionStore, &fullmag_session::FmsRunCatalog,
    Option<&StageJournalDetailsCache>) -> Result<StageJournalCapture, ApiError> + 'a;

fn load_durable_projection_with_journal(
    store_root: &std::path::Path,
    context: &ProjectionContext,
    previous_cursor: Option<&ProjectionCursor>,
    study_cache: &mut Option<Arc<fullmag_runtime_control::AcceptedStudySnapshot>>,
    journal_loader: &mut StageJournalLoader<'_>,
) -> Result<Option<DurableProjection>, ApiError> {
    load_durable_projection_with_journal_and_revision(
        store_root,
        context,
        previous_cursor,
        study_cache,
        journal_loader,
        None,
        None,
    )
}

fn load_durable_projection_with_journal_and_revision(
    store_root: &std::path::Path,
    context: &ProjectionContext,
    previous_cursor: Option<&ProjectionCursor>,
    study_cache: &mut Option<Arc<fullmag_runtime_control::AcceptedStudySnapshot>>,
    journal_loader: &mut StageJournalLoader<'_>,
    mut observed_solutions_rev: Option<&mut Option<Option<String>>>,
    workspace_db_override: Option<&std::path::Path>,
) -> Result<Option<DurableProjection>, ApiError> {
    let store = Arc::new(fullmag_session::SessionStore::open_existing(store_root).map_err(|error| {
        ApiError::with_status_and_code(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "accepted_projection_store_unavailable",
            format!("failed to open accepted projection store: {error}"),
        )
    })?);
    // Mandatory authority snapshot. Release this short shared fence before
    // planning, CAS decoding, journal scanning, or any live publication work.
    let core_elapsed = ProjectionPhaseTimer::new("core_snapshot");
    // The stage writer and the scheduler can leave very short read windows.
    // Wait for the shared fence on this blocking thread before backing off.
    let core_transaction = fullmag_runtime_control::acquire_store_read_transaction(
        &store,
        Duration::from_secs(4),
    )
    .map_err(|error| {
        let message = format!("read accepted projection core fence: {error:#}");
        if error.chain().any(|cause| matches!(
            cause.downcast_ref::<std::fs::TryLockError>(),
            Some(std::fs::TryLockError::WouldBlock)
        )) {
            ApiError::with_status_and_code(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "accepted_projection_store_pending",
                message,
            )
        } else {
            ApiError::conflict(message)
        }
    })?;
    let Some(intent) = store
        .read_run_intent(&context.run_id)
        .map_err(|error| ApiError::internal(format!("read accepted RunIntent: {error}")))?
    else {
        return Ok(None);
    };
    intent
        .validate()
        .map_err(|error| ApiError::conflict(format!("accepted RunIntent is invalid: {error}")))?;
    validate_live_intent(context, &intent.specification)?;

    let Some(run_catalog) = store
        .read_run_catalog(&context.run_id)
        .map_err(|error| ApiError::internal(format!("read accepted run catalog: {error}")))?
    else {
        return Ok(None);
    };
    run_catalog
        .validate()
        .map_err(|error| ApiError::conflict(format!("accepted run catalog is invalid: {error}")))?;
    if run_catalog.run_id != context.run_id {
        return Err(ApiError::conflict_with_code(
            "accepted_projection_run_identity_mismatch",
            "accepted run catalog identity differs from the current live run",
        ));
    }

    let catalog_lifecycle_status = catalog_status(&run_catalog.tasks);
    let artifact_catalog = store
        .read_artifact_catalog(&context.run_id)
        .map_err(|error| ApiError::internal(format!("read accepted artifact catalog: {error}")))?;
    if artifact_catalog.is_none()
        && previous_cursor.is_some_and(|cursor| {
            cursor_matches_context(cursor, context) && cursor.artifact_revision.is_some()
        })
    {
        return Err(ApiError::conflict_with_code(
            "accepted_projection_artifact_catalog_disappeared",
            "a previously observed accepted artifact catalog is now missing",
        ));
    }
    let mut terminal_without_outputs = artifact_catalog.is_none()
        && matches!(catalog_lifecycle_status, "failed" | "cancelled")
        && terminal_catalog_without_outputs(&run_catalog.tasks);
    let first_failure_candidate = artifact_catalog.is_none()
        && catalog_lifecycle_status == "failed"
        && failed_first_task_with_unstarted_dependents(&run_catalog.tasks);
    let terminal_status = matches!(
        catalog_lifecycle_status,
        "completed" | "failed" | "cancelled"
    );
    if artifact_catalog.is_none()
        && terminal_status
        && !terminal_without_outputs
        && !first_failure_candidate
    {
        return Err(ApiError::conflict_with_code(
            "accepted_projection_artifact_catalog_required",
            "terminal accepted run has outputs or task state that requires an artifact catalog",
        ));
    }
    // Accepted work has no artifacts yet. Project its durable lifecycle and
    // live sidecars without waiting for the first output; otherwise the UI
    // remains at its initial state throughout preparation/solver startup.
    let outputless_nonterminal_catalog = artifact_catalog.is_none()
        && !terminal_status
        && !run_catalog.tasks.is_empty()
        && run_catalog.tasks.iter().all(|task| {
            matches!(
                task.lifecycle,
                fullmag_session::FmsTaskLifecycle::Accepted
                    | fullmag_session::FmsTaskLifecycle::Queued
                    | fullmag_session::FmsTaskLifecycle::Preparing
                    | fullmag_session::FmsTaskLifecycle::Running
                    | fullmag_session::FmsTaskLifecycle::Stopping
            ) && task.artifact_ids.is_empty()
        });
    if artifact_catalog.is_none()
        && !terminal_without_outputs
        && !first_failure_candidate
        && !outputless_nonterminal_catalog
    {
        return Ok(None);
    }
    if let Some(artifact_catalog) = artifact_catalog.as_ref() {
        artifact_catalog.validate().map_err(|error| {
            ApiError::conflict(format!("accepted artifact catalog is invalid: {error}"))
        })?;
        if artifact_catalog.run_id != context.run_id {
            return Err(ApiError::conflict_with_code(
                "accepted_projection_run_identity_mismatch",
                "accepted artifact catalog identity differs from the current live run",
            ));
        }
    }
    // The start gate only remaps waiting_for_compute. When this is a valid
    // terminal no-output run, the RunCatalog lifecycle is the exact status.
    let status = if terminal_without_outputs || first_failure_candidate {
        catalog_lifecycle_status
    } else {
        accepted_projection_status(&store, &context.run_id, &run_catalog.tasks)?
    };
    // A native preparation may finish without changing either catalog.
    // Leave manual Solve gates and their startup observer untouched.
    let preparation_key = if status == "waiting_for_compute" {
        preparation_failure::candidate(&store, &run_catalog)
            .map_err(|error| ApiError::conflict(format!("read preparation exit: {error:#}")))?
    } else {
        None
    };
    let exit_summaries = if status == "failed" {
        failed_exit_summaries(&store, &run_catalog)
    } else {
        Default::default()
    };
    drop(core_transaction);
    drop(core_elapsed);
    let stage_journal_identity = journal_identity(&run_catalog);
    let previous_journal_pending = previous_cursor.is_some_and(|cursor|
        cursor_matches_context(cursor, context) && cursor.stage_journal_pending);
    let stage_journal_attempted = previous_cursor.filter(|cursor| cursor_matches_context(cursor, context))
        .is_none_or(|cursor| journal_retry_due(cursor, &stage_journal_identity, Instant::now()));
    let artifact_catalog_revision = artifact_catalog
        .as_ref()
        .map(|artifact_catalog| artifact_catalog.revision);
    let current_solutions_rev = solutions_commit_revision_sync(store_root);
    if let Some(slot) = observed_solutions_rev.as_deref_mut() {
        *slot = Some(current_solutions_rev.clone());
    }
    let current_recovery_id =
        crate::modal_artifact_source::latest_recovered_modal_solution_set_id(&store, &context.run_id)?;
    let previous_preparation_key = previous_cursor
        .filter(|cursor| cursor_matches_context(cursor, context))
        .and_then(|cursor| cursor.preparation_key.clone());
    let preparation_changed = previous_preparation_key != preparation_key;
    let durable_unchanged = previous_cursor.is_some_and(|cursor| {
        cursor_matches_context(cursor, context)
            && cursor.run_revision == run_catalog.revision
            && cursor.artifact_revision == artifact_catalog_revision
            && cursor.status == status
            && cursor.recovered_modal_solution_set_id == current_recovery_id
    });
    let modal_output_identity_changed = previous_cursor.is_none_or(|cursor| {
        !cursor_matches_context(cursor, context)
            || cursor.run_revision != run_catalog.revision
            || cursor.artifact_revision != artifact_catalog_revision
            || cursor.recovered_modal_solution_set_id != current_recovery_id
    });
    let has_active_task = run_catalog.tasks.iter().any(|task| {
        matches!(
            task.lifecycle,
            fullmag_session::FmsTaskLifecycle::Running
                | fullmag_session::FmsTaskLifecycle::Stopping
        )
    });
    let previous_live_observation_is_empty = previous_cursor.is_some_and(|cursor| {
        cursor_matches_context(cursor, context)
            && cursor.live_observation_identity.is_none()
            && cursor.live_observation_sequence.is_none()
            && cursor.live_magnetization_sequence.is_none()
            && cursor.live_field_sequence.is_none()
            && cursor.live_modal_progress_identity.is_none()
            && cursor.live_modal_progress_sequence.is_none()
    });
    let active_limit_approval = if !terminal_status {
        match fullmag_application::RunId::parse(context.run_id.clone()) {
            Ok(parsed_run_id) => run_catalog
                .tasks
                .iter()
                .filter(|task| {
                    matches!(
                        task.lifecycle,
                        fullmag_session::FmsTaskLifecycle::Preparing
                            | fullmag_session::FmsTaskLifecycle::Running
                            | fullmag_session::FmsTaskLifecycle::Stopping
                    )
                })
                .find_map(|task| {
                    let (Some(attempt_id), Some(ownership_epoch)) =
                        (task.attempt_id.as_deref(), task.ownership_epoch)
                    else {
                        return None;
                    };
                    crate::resource_limit_approval::find_active_preflight_limit_approval_for_store(
                        &store,
                        workspace_db_override,
                        &context.session_id,
                        &parsed_run_id,
                        &task.task_id,
                        attempt_id,
                        ownership_epoch,
                    )
                    .ok()
                    .flatten()
                }),
            Err(_) => None,
        }
    } else {
        None
    };
    let limit_approval_changed = previous_cursor
        .filter(|cursor| cursor_matches_context(cursor, context))
        .is_some_and(|cursor| cursor.active_limit_approval != active_limit_approval);
    if !first_failure_candidate
        && durable_unchanged && !preparation_changed && !limit_approval_changed
        && previous_journal_pending && !stage_journal_attempted
        && !has_active_task && previous_live_observation_is_empty {
        return Ok(None);
    }
    if !first_failure_candidate && durable_unchanged && !preparation_changed
        && !limit_approval_changed && !previous_journal_pending
        && !has_active_task && previous_live_observation_is_empty {
        // RunIntent, catalog identities, lifecycle, start gate, and current
        // session binding were freshly checked above. With no active attempt
        // there can be no new live sidecar sequence, so avoid reloading and
        // re-lowering the immutable accepted Study on an unchanged poll.
        return Ok(None);
    }
    // A due metadata retry revalidates the same immutable outputs and rebuilds
    // stages; equality of catalog revisions cannot suppress its enrichment.
    let durable_changed = !durable_unchanged || (previous_journal_pending && stage_journal_attempted);
    let specification: fullmag_application::RunSpecification =
        serde_json::from_value(intent.specification.clone()).map_err(|error| {
            ApiError::conflict(format!(
                "accepted RunIntent specification is not typed: {error}"
            ))
        })?;
    if specification.run_id.as_str() != context.run_id {
        return Err(ApiError::conflict_with_code(
            "accepted_projection_specification_run_mismatch",
            "accepted RunIntent specification differs from the current live run",
        ));
    }
    let accepted = cached_accepted_study_snapshot(&store, &intent, &specification, study_cache)?;
    let task_order = accepted
        .lowered
        .steps
        .iter()
        .enumerate()
        .map(|(order, step)| {
            fullmag_session::task_id_for_study_step(&context.run_id, &step.step_id)
                .map(|task_id| (task_id, order))
                .map_err(|error| {
                    ApiError::conflict(format!(
                        "accepted Study step identity cannot be projected: {error}"
                    ))
                })
        })
        .collect::<Result<std::collections::BTreeMap<_, _>, _>>()?;
    if first_failure_candidate {
        let plan_matches = failed_first_task_matches_accepted_study(
            &specification,
            &accepted,
            &run_catalog,
        )?;
        let first_task = run_catalog.tasks.first().expect("candidate has a failed task");
        let applied_start_matches = plan_matches && (
            crate::accepted_study_worker::prelaunch_failure_proves_applied_start(
                &store, &run_catalog, first_task,
            ).map_err(|error| {
                ApiError::conflict(format!("validate accepted prelaunch failure proof: {error:#}"))
            })? || crate::released_native_failure_matches_catalog(&store, &run_catalog, first_task)
                .map_err(|error| {
                    ApiError::conflict(format!("validate released native worker failure: {error:#}"))
                })?
        );
        if !applied_start_matches {
            return Err(ApiError::conflict_with_code(
                "accepted_projection_artifact_catalog_required",
                "terminal accepted run has outputs or task state that requires an artifact catalog",
            ));
        }
        terminal_without_outputs = true;
    }
    if artifact_catalog.is_none() && preclaim_cancelled_without_artifacts(&store, &run_catalog)? {
        let planned_count = accepted.lowered.steps.iter()
            .filter(|step| matches!(step.status, fullmag_plan::StudyStepLoweringStatus::Planned))
            .count();
        if run_catalog.tasks.len() != planned_count {
            return Err(ApiError::conflict("cancelled run catalog does not cover every planned Study step"));
        }
        for task in &run_catalog.tasks {
            let order = task_order.get(&task.task_id).ok_or_else(|| {
                ApiError::conflict("cancelled task is not present in the canonical Study execution order")
            })?;
            let step = &accepted.lowered.steps[*order];
            let fingerprint = fullmag_application::study_task_input_fingerprint(&specification, step)
                .map_err(|error| ApiError::conflict(format!("cancelled Study input is invalid: {error}")))?;
            if !matches!(step.status, fullmag_plan::StudyStepLoweringStatus::Planned)
                || task.input_fingerprint != fingerprint
            {
                return Err(ApiError::conflict("cancelled task input differs from its canonical Study step"));
            }
        }
    }
    let active_task = run_catalog
        .tasks
        .iter()
        .filter(|task| {
            matches!(
                task.lifecycle,
                fullmag_session::FmsTaskLifecycle::Running
                    | fullmag_session::FmsTaskLifecycle::Stopping
            ) || (matches!(task.lifecycle,
                    fullmag_session::FmsTaskLifecycle::Succeeded
                    | fullmag_session::FmsTaskLifecycle::Failed
                    | fullmag_session::FmsTaskLifecycle::Interrupted
                    | fullmag_session::FmsTaskLifecycle::Cancelled)
                && task_order.get(&task.task_id).is_some_and(|order| matches!(
                    accepted.lowered.steps[*order].kind,
                    fullmag_authoring::StudyStepKind::ClosedLoopInspection { .. })))
        })
        .filter_map(|task| task_order.get(&task.task_id).map(|order| (*order, task)))
        .max_by_key(|(order, task)| observation_priority(task.lifecycle, *order));
    let active_scalar_series = active_task.and_then(|(order, task)| {
        let step = &accepted.lowered.steps[order];
        use fullmag_authoring::{StudyPrimitiveStageKind, StudyStepKind};
        if !matches!(&step.kind, StudyStepKind::Primitive {
            stage_kind: StudyPrimitiveStageKind::Run | StudyPrimitiveStageKind::Relax,
        }) || !matches!(task.lifecycle,
            fullmag_session::FmsTaskLifecycle::Running | fullmag_session::FmsTaskLifecycle::Stopping)
        {
            return None;
        }
        Some(crate::types::AcceptedLiveScalarIdentity {
            run_id: context.run_id.clone(),
            task_id: task.task_id.clone(),
            step_id: step.step_id.clone(),
            case_id: crate::accepted_study_worker::DEFAULT_ACCEPTED_CASE_ID.into(),
            attempt_id: task.attempt_id.clone()?,
            ownership_epoch: task.ownership_epoch?,
        })
    });
    let mut live_observation_identity = None;
    let mut live_observation_sequence = None;
    let mut live_magnetization_sequence = None;
    let mut live_field_sequence = None;
    let mut retained_live_fields = None;
    let live_observation = if let Some((order, task)) = active_task {
        let step_id = accepted.lowered.steps.iter().find_map(|step| {
            let task_id = fullmag_session::task_id_for_study_step(&context.run_id, &step.step_id)
                .ok()?;
            (task_id == task.task_id).then(|| step.step_id.clone())
        });
        if let (Some(step_id), Some(attempt_id), Some(ownership_epoch)) =
            (step_id, task.attempt_id.as_deref(), task.ownership_epoch)
        {
            let identity = format!("{}:{attempt_id}:{ownership_epoch}", task.task_id);
            let known_cursor = previous_cursor.filter(|cursor| {
                cursor_matches_context(cursor, context)
                    && cursor.live_observation_identity.as_deref() == Some(identity.as_str())
            });
            let known_magnetization_sequence =
                known_cursor.and_then(|cursor| cursor.live_magnetization_sequence);
            live_field_sequence = known_cursor.and_then(|cursor| cursor.live_field_sequence);
            let observation_result = (|| {
            if matches!(accepted.lowered.steps[order].kind,
                fullmag_authoring::StudyStepKind::RetainedCurrentFieldInspection { .. }) {
                return Err(ApiError::conflict("retained-current H-only requires its own operation progress binding; magnetic or closed-loop observations cannot be reused"));
            }
            let observation = crate::accepted_study_worker::read_accepted_live_observation(
                store_root,
                &context.run_id,
                &task.task_id,
                &step_id,
                attempt_id,
                ownership_epoch,
                known_magnetization_sequence,
            )
            .map_err(|error| {
                ApiError::conflict(format!("read accepted live observation: {error:#}"))
            })?;
            if previous_cursor.filter(|cursor| cursor_matches_context(cursor, context)
                && cursor.live_observation_identity.as_deref() == Some(identity.as_str()))
                .and_then(|cursor| cursor.live_observation_sequence)
                .zip(observation.as_ref().map(|value| value.header.sequence))
                .is_some_and(|(previous, next)| next < previous)
            {
                return Err(ApiError::conflict("accepted live observation sequence regressed"));
            }
            if let Some((cursor, next)) = previous_cursor
                .filter(|cursor| cursor_matches_context(cursor, context)
                    && cursor.live_observation_identity.as_deref() == Some(identity.as_str()))
                .zip(observation.as_ref())
            {
                if let Some(previous) = cursor.stage_execution.stages.iter()
                    .find(|stage| stage.stage_id.as_deref() == Some(step_id.as_str()))
                    .and_then(|stage| stage.antenna_progress.as_ref())
                {
                    let Some(progress) = next.header.operation_progress.as_ref() else {
                        return Err(ApiError::conflict("antenna observation changed its payload kind"));
                    };
                    if !crate::accepted_study_worker::accepted_antenna_progress::follows(previous, progress)
                        || (cursor.live_observation_sequence == Some(next.header.sequence) && previous != progress)
                    {
                        return Err(ApiError::conflict("antenna observation progress regressed or changed without a revision"));
                    }
                }
            }
            if observation.as_ref().is_some_and(|observation| {
                let is_antenna = matches!(accepted.lowered.steps[order].kind,
                    fullmag_authoring::StudyStepKind::ClosedLoopInspection { .. });
                is_antenna != observation.header.operation_progress.is_some()
            }) {
                return Err(ApiError::conflict("accepted live observation kind differs from its study step"));
            }
                Ok(observation)
            })();
            let observation = observation_diagnostic_result(
                observation_priority(task.lifecycle, order).0, observation_result)?;
            live_observation_identity = Some(identity);
            live_observation_sequence = observation
                .as_ref()
                .map(|observation| observation.header.sequence);
            live_magnetization_sequence = observation.as_ref().and_then(|observation| {
                observation
                    .header
                    .magnetization
                    .as_ref()
                    .and_then(|reference| {
                        (observation.magnetization_values.is_some()
                            || known_magnetization_sequence == Some(reference.sequence))
                        .then_some(reference.sequence)
                    })
                    .or(known_magnetization_sequence)
            });
            if let Some(latest) = observation.as_ref().filter(|latest| {
                !terminal_status && latest.header.operation_progress.is_none()
            }) {
                if !latest.fields.is_empty() {
                    live_field_sequence = live_magnetization_sequence;
                } else {
                    match crate::accepted_study_worker::read_retained_accepted_live_fields(
                        store_root, &context.run_id, &task.task_id, &step_id,
                        attempt_id, ownership_epoch, live_field_sequence,
                    ) {
                        Ok(retained) => {
                            // The companion is a separate atomic read. Fence it to
                            // this attempt and the ordinary header sequence; when
                            // the ordinary header carries M, also keep the exact M
                            // sequence fence. Scalar-only headers have no M sequence.
                            retained_live_fields = retained.filter(|observation| {
                                retained_live_fields_are_admitted(
                                    latest, observation, live_magnetization_sequence,
                                )
                            });
                            if let Some(reference) = retained_live_fields.as_ref()
                                .and_then(|observation| observation.header.magnetization.as_ref())
                            {
                                live_field_sequence = Some(reference.sequence);
                            }
                        }
                        Err(error) => tracing::debug!(%error, "read retained accepted live fields"),
                    }
                }
            }
            observation.map(|observation| (order, observation))
        } else {
            None
        }
    } else {
        None
    };
    let (live_modal_progress, live_modal_progress_identity, live_modal_progress_sequence) =
        load_live_modal_progress(
            store_root,
            context,
            previous_cursor,
            &accepted,
            active_task,
        );
    let live_changed = previous_cursor.is_none_or(|cursor| {
        !cursor_matches_context(cursor, context)
            || cursor.live_observation_identity != live_observation_identity
            || cursor.live_observation_sequence != live_observation_sequence
            || cursor.live_magnetization_sequence != live_magnetization_sequence
            || cursor.live_field_sequence != live_field_sequence
            || cursor.live_modal_progress_identity != live_modal_progress_identity
            || cursor.live_modal_progress_sequence != live_modal_progress_sequence
    });
    if !durable_changed && !preparation_changed && !live_changed && !limit_approval_changed {
        // Keep the bounded sidecar header fresh, but do not decode CAS outputs
        // or rebuild the read model until a durable, live, or limit-approval
        // sequence changes.
        return Ok(None);
    }
    let modal_eigen_root = if modal_output_identity_changed && matches!(status, "completed" | "failed") {
        completed_modal_eigen_root(
            &store,
            &accepted,
            context,
            &run_catalog,
            artifact_catalog.as_ref(),
            specification.requested_execution.minimum_resources.as_ref().map(|reserve| reserve.memory_bytes),
        )?
    } else {
        None
    };
    let frequency_response_root = if durable_changed && terminal_status {
        artifact_catalog.as_ref().map(|catalog|
            completed_frequency_response_root(&store, context, &run_catalog, catalog,
                specification.requested_execution.minimum_resources.as_ref().map(|reserve| reserve.memory_bytes))
        ).transpose()?.flatten()
    } else {
        None
    };
    let transport_fields_root = durable_changed.then(|| {
        completed_transport_fields_root(&store, &accepted, &run_catalog, &task_order)
    }).flatten();
    let hysteresis_root = active_or_completed_hysteresis_root(
        &store,
        &accepted,
        &run_catalog,
        &task_order,
    );
    let verified = {
        let _elapsed = ProjectionPhaseTimer::new("verified_outputs");
        if durable_changed {
            if let Some(artifact_catalog) = artifact_catalog.as_ref() {
                load_verified_outputs(&store, &run_catalog, artifact_catalog, &task_order)?
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        }
    };
    let previous_stage_details = previous_cursor
        .filter(|cursor| cursor_matches_context(cursor, context))
        .map(|cursor| &cursor.stage_journal_details);
    // Heartbeats change catalog revisions, not attempt lifecycle. Reuse their
    // immutable journal details; sidecar-only updates never read the journal.
    let stage_journal = if durable_changed && stage_journal_attempted {
        journal_loader(&store, &run_catalog, previous_stage_details)?
    } else {
        StageJournalCapture { details: matching_journal_cache(&run_catalog, previous_stage_details),
            pending: previous_journal_pending }
    };
    let stage_journal_details = stage_journal.details;
    let latest_state = verified
        .iter()
        .filter(|output| output.data_kind == "state")
        .max_by(|left, right| compare_magnetization_outputs(left, right))
        .cloned();
    // A fast worker can finish between projector ticks, before its final live
    // sidecar can be adopted. Recover terminal scalars only from the immutable
    // quantity bundle pinned to the exact final state and task attempt. Older
    // runs without this artifact remain unknown; prepared rows are never relabeled.
    let terminal_stats = if terminal_status {
        latest_state.as_ref().and_then(|output| {
            let fullmag_application::DecodedStudyArtifact::MagnetizationState(final_state) =
                &output.decoded else { return None; };
            let catalog = artifact_catalog.as_ref()?;
            terminal_stats_from_pinned_artifact(
                &store,
                &run_catalog,
                catalog,
                &task_order,
                output,
                final_state,
            )
        })
    } else { None };
    let latest_total_energy = verified
        .iter()
        .filter_map(|output| match &output.decoded {
            fullmag_application::DecodedStudyArtifact::Scalar(scalar)
                if scalar.quantity_id == "E_total" =>
            {
                Some(output)
            }
            _ => None,
        })
        .max_by(|left, right| compare_scalar_outputs(left, right))
        .and_then(|output| match &output.decoded {
            fullmag_application::DecodedStudyArtifact::Scalar(scalar) => Some(scalar.clone()),
            _ => None,
        });
    // Unchanged catalog polls intentionally skip decoding previously accepted
    // artifacts. Preserve the winning field's stage order across those polls.
    let latest_state_order = latest_state.as_ref().map(|output| output.task_order).or_else(|| {
        previous_cursor.filter(|cursor| !durable_changed && cursor_matches_context(cursor, context))
            .and_then(|cursor| cursor.latest_state_order)
    });
    let latest_output_identity = latest_state
        .as_ref()
        .map(|output| output.object_ref.clone())
        .or_else(|| latest_total_energy.as_ref().map(scalar_identity))
        .or_else(|| {
            artifact_catalog.as_ref().and_then(|_| {
                previous_cursor
                    .filter(|cursor| cursor_matches_context(cursor, context))
                    .and_then(|cursor| cursor.latest_output_identity.clone())
            })
        });
    let mut stage_execution = if !durable_changed {
        if let Some(cursor) = previous_cursor.filter(|cursor| cursor_matches_context(cursor, context)) {
            let mut stage_execution = cursor.stage_execution.clone();
            refresh_live_stage_progress(&mut stage_execution, live_observation.as_ref());
            stage_execution
        } else {
            build_stage_execution(
                &accepted,
                &run_catalog.tasks,
                live_observation.as_ref(),
                &verified,
                &stage_journal_details,
                status,
            )?
        }
    } else {
        build_stage_execution(
            &accepted,
            &run_catalog.tasks,
            live_observation.as_ref(),
            &verified,
            &stage_journal_details,
            status,
        )?
    };
    if let Some(frame) = live_modal_progress.as_ref() {
        apply_live_modal_progress_to_stage_execution(&mut stage_execution, frame);
    }
    if let Some(modal) = modal_eigen_root.as_ref() {
        associate_completed_modal_manifest_ref(&mut stage_execution, modal)?;
    } else if !modal_output_identity_changed {
        if let Some(cursor) = previous_cursor.filter(|cursor| cursor_matches_context(cursor, context)) {
            preserve_verified_modal_manifest_refs(&mut stage_execution, &cursor.stage_execution);
        }
    }
    // Command completion is durable and one-shot. An optional journal scan
    // can still be pending when the catalog first publishes the failure.
    if stage_journal.pending && !exit_summaries.is_empty() {
        for stage in &mut stage_execution.stages {
            if stage.status != crate::types::StageLifecycleState::Failed
                || stage.state_transition_reason.is_some()
            {
                continue;
            }
            let Some(step_id) = stage.stage_id.as_deref() else { continue };
            let task_id = fullmag_session::task_id_for_study_step(&run_catalog.run_id, step_id)
                .map_err(|_| ApiError::conflict("invalid failed Study step identity"))?;
            stage.state_transition_reason = exit_summaries.get(&task_id).cloned();
        }
    }
    let pending_stages = preparation_key.as_ref().map(|_| stage_execution.clone());
    let failed_preparation = preparation_key.as_ref().map(|key| {
        preparation_failure::project(&store, &run_catalog, &accepted, key, &mut stage_execution)
            .map_err(|error| ApiError::conflict(format!("validate preparation failure: {error:#}")))
    }).transpose()?;
    let command_id = intent
        .specification
        .pointer("/parameters/live_workspace/command_id")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let mut preclaim_cancellations = Vec::new();
    if status == "cancelled" && preclaim_cancelled_without_artifacts(&store, &run_catalog)? {
        for task in &run_catalog.tasks {
            let cancellation = store.read_task_cancellation_intent(&context.run_id, &task.task_id)
                .map_err(|error| ApiError::conflict(format!("read command cancellation proof: {error}")))?
                .ok_or_else(|| ApiError::conflict("command cancellation proof disappeared"))?;
            cancellation.validate_task_scope(&store, task, run_catalog.revision)
                .map_err(|error| ApiError::conflict(format!("invalid command cancellation proof: {error}")))?;
            preclaim_cancellations.push((task.task_id.clone(), cancellation.cancellation_id));
        }
    }
    // Provider truth belongs to the resolved plan, not to the run lifecycle.
    // A prepared session waiting for Compute installs it too, so the catalog
    // offers every active quantity instead of only the prepared m. A running
    // stage is left to the worker-lane check on the live observation. Before
    // a terminal state only a plan that provides m is installed: modal and
    // frequency studies provide no magnetization, and the prepared m must
    // stay readable there. A run's plan is immutable, so it is re-resolved
    // only when durable state changes, never on each live observation.
    let terminal_status = matches!(status, "completed" | "failed" | "cancelled");
    let resolved_capabilities = if durable_changed && (terminal_status || active_task.is_none()) {
        accepted_step_capabilities(&accepted, &intent.specification).filter(|capabilities| {
            terminal_status
                || capabilities
                    .resolved_quantity_registry
                    .as_ref()
                    .is_some_and(|registry| registry.field_quantities.iter().any(|id| id == "m"))
        })
    } else {
        None
    };
    let launcher_device_override = launcher_device_override_from_catalog(&accepted.catalog);
    let (solver_profile, solver_profile_meta) = if intent.specification.pointer("/parameters/solver_profile").is_some() {
        let profile_specification: fullmag_application::RunSpecification = serde_json::from_value(intent.specification.clone())
            .map_err(|error| ApiError::conflict(format!("invalid accepted profile RunSpec: {error}")))?;
        match crate::accepted_solver_profile::load_verified_projection(
            &store,
            &profile_specification,
            &run_catalog.tasks,
        )
        .and_then(|verified| {
            verified
                .map(|verified| {
                    let mut resource: crate::schemas::diagnostics::SolverProfileResource =
                        serde_json::from_value(serde_json::to_value(verified.profile)?)?;
                    for sample in &mut resource.operation_samples {
                        sample.execution_config = Some(resource.config.clone());
                    }
                    let meta = AcceptedSolverProfileMeta {
                        run_id: verified.run_id,
                        task_id: verified.task_id,
                        step_id: verified.step_id,
                        stage_sequence: verified.stage_sequence,
                        attempt_id: verified.attempt_id,
                        ownership_epoch: verified.ownership_epoch,
                    };
                    Ok::<_, anyhow::Error>((resource, meta))
                })
                .transpose()
        })
        .map_err(|error| ApiError::conflict(format!("invalid accepted solver diagnostics: {error:#}")))?
        {
            Some((resource, meta)) => (Some(resource), Some(meta)),
            None => (None, None),
        }
    } else {
        (None, None)
    };
    let recovered_modal_solution_set_id = modal_eigen_root
        .as_ref()
        .and_then(|modal| modal.recovery_solution_set_id.clone())
        .or(current_recovery_id);
    let recovered_compute = crate::live_compute_request::accepted_command_readback(&store, &intent, status)?;
    // The catalog can publish Failed just before the supervisor releases its
    // lease. An unavailable journal then leaves a placeholder on the exact
    // Compute. Never carry it to another attempt, command or live session.
    let pending_failure = previous_cursor.filter(|cursor| {
        status == "failed" && cursor.status == "failed" && cursor.stage_journal_pending
            && cursor_matches_context(cursor, context)
            && cursor.stage_journal_identity == stage_journal_identity
    }).and_then(|cursor| {
        let failed = cursor.stage_execution.stages.iter().find(|stage|
            stage.status == crate::types::StageLifecycleState::Failed)?;
        if failed.state_transition_reason.is_some() {
            return None;
        }
        let id = recovered_compute.as_ref().map(|record| &record.command.command_id)
            .or(command_id.as_ref())?;
        Some((id.clone(), accepted_command_failure_message(Some(&cursor.stage_execution))))
    });
    Ok(Some(DurableProjection {
        preparation_key,
        previous_preparation_key,
        failed_preparation,
        pending_stages,
        requested_device: specification.requested_execution.device.clone(),
        solver_profile,
        solver_profile_meta,
        run_catalog_revision: run_catalog.revision,
        artifact_catalog_revision,
        terminal_without_outputs,
        status,
        modal_eigen_root,
        recovered_modal_solution_set_id,
        solutions_commit_revision: current_solutions_rev,
        frequency_response_root,
        transport_fields_root,
        hysteresis_root,
        accepted_runtime_capabilities: None,
        accepted_runtime_mode: None,
        accepted_execution_proof: None,
        launcher_device_override,
        active_limit_approval,
        command_id,
        recovered_compute,
        pending_failure,
        preclaim_cancellations,
        resolved_capabilities,
        latest_state,
        latest_total_energy,
        terminal_stats,
        active_scalar_series,
        latest_output_identity,
        latest_state_order,
        live_observation,
        retained_live_fields,
        live_observation_identity,
        live_observation_sequence,
        live_magnetization_sequence,
        live_field_sequence,
        live_modal_progress_identity,
        live_modal_progress_sequence,
        stage_execution,
        stage_journal_details,
        stage_journal_pending: stage_journal.pending,
        stage_journal_identity,
        stage_journal_attempted,
    }))
}

fn preclaim_cancelled_without_artifacts(
    store: &fullmag_session::SessionStore,
    catalog: &fullmag_session::FmsRunCatalog,
) -> Result<bool, ApiError> {
    if catalog.tasks.is_empty() || catalog.tasks.iter().any(|task| {
        task.lifecycle != fullmag_session::FmsTaskLifecycle::Cancelled
            || task.attempt_id.is_some()
            || task.ownership_epoch.is_some()
            || task.resource_id.is_some()
            || task.resolved_input_fingerprint.is_some()
            || task.observation.is_some()
            || !task.artifact_ids.is_empty()
            || task.coordinator_watermark.is_some()
            || task.coordinator_genesis.is_some()
    }) {
        return Ok(false);
    }
    for task in &catalog.tasks {
        let Some(intent) = store.read_task_cancellation_intent(&catalog.run_id, &task.task_id)
            .map_err(|error| ApiError::conflict(format!("read pre-claim cancellation intent: {error}")))?
        else {
            return Ok(false);
        };
        intent.validate_task_scope(store, task, catalog.revision).map_err(|error| {
            ApiError::conflict(format!("pre-claim cancellation scope is invalid: {error}"))
        })?;
    }
    Ok(true)
}

/// The accepted Study is a pure function of the immutable RunIntent and the
/// content-addressed objects it names. Loading it reads, re-hashes, decodes
/// and lowers the whole per-step ProblemIR catalog (tens of MB for a large
/// grid or mesh), so a running task reuses the snapshot validated for the
/// identical intent instead of rebuilding it on every poll.
fn cached_accepted_study_snapshot(
    store: &fullmag_session::SessionStore,
    intent: &fullmag_session::FmsRunIntent,
    specification: &fullmag_application::RunSpecification,
    cache: &mut Option<Arc<fullmag_runtime_control::AcceptedStudySnapshot>>,
) -> Result<Arc<fullmag_runtime_control::AcceptedStudySnapshot>, ApiError> {
    if let Some(cached) = cache.as_ref().filter(|cached| cached.run.intent == *intent) {
        return Ok(Arc::clone(cached));
    }
    let snapshot = fullmag_runtime_control::load_accepted_study_snapshot(
        store,
        &specification.run_id,
        &specification.snapshot.project_id,
    )
    .map_err(|error| {
        ApiError::conflict(format!(
            "accepted Study snapshot cannot be loaded for projection: {error:#}"
        ))
    })?;
    let snapshot = Arc::new(snapshot);
    *cache = Some(Arc::clone(&snapshot));
    Ok(snapshot)
}

/// The blocking load returns the exact intent-checked snapshot to this poll.
/// Borrow its immutable input instead of copying the mesh into every update.
fn accepted_runtime_problem<'a>(
    study: Option<&'a fullmag_runtime_control::AcceptedStudySnapshot>,
    run_id: &str,
    step_id: &str,
) -> Option<&'a fullmag_ir::ProblemIR> {
    let study = study.filter(|study| study.run.intent.run_id == run_id)?;
    study.catalog.entries().iter()
        .find(|entry| entry.step_id() == step_id)
        .map(|entry| entry.problem())
}

/// Rebuild plan-scoped provider capabilities only after the accepted state has
/// been checked against the durable prepared stage. The actual worker engine
/// and precision must agree with the runner's resolution of that immutable
/// plan; requested intent alone never selects or promotes a provider.
/// Capabilities of a running stage, resolved from the accepted immutable plan
/// the worker executes. Without them every live field is unrequestable until
/// the run ends and the viewport has nothing to colour. The worker's live
/// observation names its realization lane; any other lane (a fallback)
/// publishes nothing. Terminal projection re-derives them from the accepted
/// state's provenance, or clears them.
fn running_runtime_capabilities(
    problem: &fullmag_ir::ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    realization: &str,
) -> Option<fullmag_runner::BackendCapabilities> {
    if !matches!(
        &plan.backend_plan,
        fullmag_ir::BackendPlanIR::Fdm(_)
            | fullmag_ir::BackendPlanIR::FdmMultilayer(_)
            | fullmag_ir::BackendPlanIR::Fem(_)
    ) {
        return None;
    }
    let mut capabilities =
        fullmag_runner::resolve_planned_runtime_capabilities(problem, plan).ok()?;
    let registry = capabilities.resolved_quantity_registry.as_ref()?;
    if registry.source != fullmag_runner::QuantityProviderRegistrySource::ResolvedPlan
        || planned_realization_lane(capabilities.engine_id)? != realization
    {
        return None;
    }
    if let fullmag_ir::BackendPlanIR::Fdm(fdm) = &plan.backend_plan {
        capabilities.register_gpu_m1_accepted_live_preview(fdm);
    }
    Some(capabilities)
}

fn planned_realization_lane(engine: fullmag_runner::RuntimeEngineId) -> Option<&'static str> {
    match engine {
        fullmag_runner::RuntimeEngineId::FdmCpuReference
        | fullmag_runner::RuntimeEngineId::FdmCpuNativeHpc => Some("fdm_cpu"),
        fullmag_runner::RuntimeEngineId::FdmCuda => Some("fdm_gpu"),
        fullmag_runner::RuntimeEngineId::FemCpuNative => Some("fem_cpu"),
        fullmag_runner::RuntimeEngineId::FemNativeGpu => Some("fem_gpu"),
        _ => None,
    }
}

fn accepted_runtime_capabilities_for_state(
    problem: &fullmag_ir::ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
    plan_fingerprint: &str,
    run_id: &str,
    output: &VerifiedOutput,
) -> Option<fullmag_runner::BackendCapabilities> {
    let accepted_state_ref = output.accepted_state_ref.as_ref()?;
    if accepted_state_ref.id.run_id != run_id
        || accepted_state_ref.id.stage_id.as_deref() != Some(output.step_id.as_str())
        || accepted_state_ref.id.domain_digest != plan_fingerprint
    {
        return None;
    }
    let fullmag_application::DecodedStudyArtifact::MagnetizationState(state) = &output.decoded
    else {
        return None;
    };
    if state
        .provenance
        .get("resolved_fallback")
        .is_some_and(|fallback| !fallback.is_null())
        || state
            .provenance
            .get("lossy_fallback_used")
            .and_then(Value::as_bool)
            == Some(true)
    {
        return None;
    }
    if !matches!(
        &plan.backend_plan,
        fullmag_ir::BackendPlanIR::Fdm(_)
            | fullmag_ir::BackendPlanIR::FdmMultilayer(_)
            | fullmag_ir::BackendPlanIR::Fem(_)
    ) {
        return None;
    }
    let capabilities =
        fullmag_runner::resolve_planned_runtime_capabilities(problem, plan).ok()?;
    let registry = capabilities.resolved_quantity_registry.as_ref()?;
    let provenance_precision = state.provenance.get("precision").and_then(Value::as_str)?;
    if registry.source != fullmag_runner::QuantityProviderRegistrySource::ResolvedPlan
        || registry.precision != provenance_precision
        || accepted_state_ref.id.accepted_step != state.step
        || fullmag_runner::validate_accepted_state_execution_provenance(
            &plan.backend_plan,
            capabilities.engine_id,
            &state.provenance,
        )
        .is_err()
    {
        return None;
    }
    Some(capabilities)
}

/// Build a terminal read model from evidence already pinned by the caller's
/// native fence. This function acquires no locks and publishes no effects.
pub(crate) fn build_terminal_observation_stage_execution(
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    catalog: &fullmag_session::FmsRunCatalog,
    journal: &[fullmag_session::FmsCoordinatorJournalEntry],
    status: &'static str,
) -> Result<crate::types::StageExecutionState, ApiError> {
    if catalog.run_id != accepted.run.specification.run_id.as_str()
        || !matches!(status, "failed" | "completed" | "cancelled" | "interrupted")
        || catalog.tasks.is_empty()
        || catalog.tasks.iter().any(|task| !matches!(task.lifecycle,
            fullmag_session::FmsTaskLifecycle::Succeeded
                | fullmag_session::FmsTaskLifecycle::Failed
                | fullmag_session::FmsTaskLifecycle::Cancelled
                | fullmag_session::FmsTaskLifecycle::Interrupted))
    {
        return Err(ApiError::conflict("terminal stage observation requires its exact terminal catalog"));
    }
    let mut details = StageJournalDetailsCache::new();
    for task in &catalog.tasks {
        details.insert(task.task_id.clone(), CachedStageJournalDetails {
            resource_id: task.resource_id.clone(),
            genesis_digest: task.coordinator_genesis.as_ref().map(|g| g.checkpoint_sha256.clone()),
            run_id: catalog.run_id.clone(),
            input_fingerprint: task.input_fingerprint.clone(),
            attempt_id: task.attempt_id.clone(),
            ownership_epoch: task.ownership_epoch,
            lifecycle: task.lifecycle,
            watermark: task.coordinator_watermark,
            details: stage_journal_details_for_task(&catalog.run_id, task, journal)?,
        });
    }
    build_stage_execution(accepted, &catalog.tasks, None, &[], &details, status)
}

fn build_stage_execution(
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    tasks: &[fullmag_session::FmsTaskCatalogEntry],
    live_observation: Option<&(usize, crate::accepted_study_worker::AcceptedLiveObservation)>,
    verified_outputs: &[VerifiedOutput],
    journal_details: &StageJournalDetailsCache,
    status: &'static str,
) -> Result<crate::types::StageExecutionState, ApiError> {
    let tasks_by_id = tasks
        .iter()
        .map(|task| (task.task_id.as_str(), task))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut stages = Vec::with_capacity(accepted.lowered.steps.len());
    for step in &accepted.lowered.steps {
        let task_id = fullmag_session::task_id_for_study_step(accepted.run.specification.run_id.as_str(), &step.step_id)
            .map_err(|error| ApiError::conflict(format!("accepted stage identity is invalid: {error}")))?;
        // Only durable task entries represent executable accepted stages.
        // Authored setup operations can be present in the lowered plan while
        // intentionally producing no worker task; exposing them as Pending
        // inflates the public stage count after the executable run completes.
        let Some(task) = tasks_by_id.get(task_id.as_str()).copied() else {
            continue;
        };
        let stage_status = match task.lifecycle {
            fullmag_session::FmsTaskLifecycle::Running | fullmag_session::FmsTaskLifecycle::Stopping => {
                crate::types::StageLifecycleState::Running
            }
            fullmag_session::FmsTaskLifecycle::Succeeded => crate::types::StageLifecycleState::Completed,
            fullmag_session::FmsTaskLifecycle::Failed | fullmag_session::FmsTaskLifecycle::Interrupted => {
                crate::types::StageLifecycleState::Failed
            }
            fullmag_session::FmsTaskLifecycle::Cancelled => crate::types::StageLifecycleState::Cancelled,
            fullmag_session::FmsTaskLifecycle::Accepted | fullmag_session::FmsTaskLifecycle::Queued | fullmag_session::FmsTaskLifecycle::Preparing => {
                crate::types::StageLifecycleState::Pending
            }
        };
        let kind = match &step.kind {
            fullmag_authoring::StudyStepKind::Primitive {
                stage_kind: fullmag_authoring::StudyPrimitiveStageKind::FrequencyResponse,
            } => Some("frequency_response".to_owned()),
            fullmag_authoring::StudyStepKind::Primitive {
                stage_kind: fullmag_authoring::StudyPrimitiveStageKind::Eigenmodes,
            } => Some("eigenmodes".to_owned()),
            fullmag_authoring::StudyStepKind::Primitive {
                stage_kind: fullmag_authoring::StudyPrimitiveStageKind::Hysteresis,
            } => Some("hysteresis".to_owned()),
            _ => None,
        };
        let mut record = crate::session::accepted_stage_record(&step.step_id, kind, stage_status);
        record.authored_stage_id = accepted.authored_stage_ids.get(&step.step_id).cloned();
        if stage_status != crate::types::StageLifecycleState::Pending {
            record.current_settle_step_method = step.execution_plan.as_ref().and_then(|plan| {
                let relax_algo = match &plan.backend_plan {
                    fullmag_ir::BackendPlanIR::Fem(fem) => {
                        fem.relaxation.as_ref().map(|r| r.algorithm)
                    }
                    fullmag_ir::BackendPlanIR::Fdm(fdm) => {
                        fdm.relaxation.as_ref().map(|r| r.algorithm)
                    }
                    fullmag_ir::BackendPlanIR::FdmMultilayer(ml) => {
                        ml.relaxation.as_ref().map(|r| r.algorithm)
                    }
                    _ => None,
                };
                if let Some(algorithm) = relax_algo {
                    return serde_json::to_value(algorithm)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned));
                }
                let integrator = match &plan.backend_plan {
                    fullmag_ir::BackendPlanIR::Fem(fem) => fem.integrator,
                    fullmag_ir::BackendPlanIR::Fdm(fdm) => fdm.integrator,
                    fullmag_ir::BackendPlanIR::FdmMultilayer(ml) => Some(ml.integrator),
                    _ => None,
                };
                integrator.and_then(|choice| {
                    serde_json::to_value(choice)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                })
            });
        }
        record.antenna_solve_stage_id = match &step.kind {
            fullmag_authoring::StudyStepKind::ClosedLoopInspection { stage_id, .. } => {
                Some(stage_id.clone())
            }
            fullmag_authoring::StudyStepKind::RetainedCurrentFieldInspection { stage_id, .. } => {
                Some(stage_id.clone())
            }
            fullmag_authoring::StudyStepKind::Primitive {
                stage_kind: fullmag_authoring::StudyPrimitiveStageKind::AntennaFieldSolve,
            } => step.execution_plan.as_ref().and_then(|plan| match &plan.backend_plan {
                fullmag_ir::BackendPlanIR::AntennaRetainedCurrentFieldInspection(antenna) => Some(antenna.stage.id.clone()),
                fullmag_ir::BackendPlanIR::AntennaRetainedDirectFieldInspection(antenna) => Some(antenna.stage.id.clone()),
        fullmag_ir::BackendPlanIR::AntennaRetainedPreparationFieldInspection(antenna) => Some(antenna.stage.id.clone()),
                fullmag_ir::BackendPlanIR::AntennaFieldOnly(antenna) => Some(antenna.stage_id.clone()),
                fullmag_ir::BackendPlanIR::AntennaExternalLeadInspection(antenna) => {
                    Some(antenna.input.stage.id.clone())
                }
                _ => None,
            }),
            _ => None,
        };
        if let Some(cached) = journal_details.get(&task.task_id)
            .filter(|cached| cached.matches(accepted.run.specification.run_id.as_str(), task))
        {
            record.state_transition_reason = cached.details.reason.clone();
            record.started_at_unix_ms = cached.details.started_at_unix_ms;
            record.completed_at_unix_ms = cached.details.completed_at_unix_ms;
        }
        if let Some(output) = verified_outputs
            .iter()
            .filter(|output| output.step_id == step.step_id && output.data_kind == "state")
            .max_by(|left, right| compare_magnetization_outputs(left, right))
        {
            if let fullmag_application::DecodedStudyArtifact::MagnetizationState(state) = &output.decoded {
                if stage_status == crate::types::StageLifecycleState::Completed {
                    if let Some(completion) = &output.completion {
                        record.reason = completion.reason;
                        record.converged = completion.converged;
                        record.metric = completion.metric;
                        record.metric_name = completion.metric_name.clone();
                        record.metric_value = completion.metric_value;
                        record.threshold = completion.threshold;
                    }
                }
                if record.current_settle_step_method.is_none() {
                    record.current_settle_step_method = state
                        .provenance
                        .get("relaxation_algorithm")
                        .or_else(|| state.provenance.get("algorithm"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned);
                }
                record.completed_step = Some(state.step);
                record.applied_step = Some(state.step);
                if state.time_s.is_finite() && state.time_s >= 0.0 {
                    record.applied_time_seconds = Some(state.time_s);
                }
            }
        }
        if let Some((_, observation)) = live_observation.filter(|(_, observation)| {
            observation.header.step_id == step.step_id
        }) {
            apply_observation_stage_progress(&mut record, observation);
        }
        stages.push(record);
    }
    Ok(crate::session::accepted_stage_execution_state(
        stages,
        crate::session::accepted_runtime_lifecycle_state(status),
    ))
}

fn read_completed_modal_solver_summary(
    source: &crate::modal_artifact_source::ModalArtifactSource,
) -> Option<(bool, Option<u64>, Option<f64>, Option<f64>)> {
    let (value, _) = source
        .read_member_json(
            "eigen/diagnostics/solver.v1.json",
            crate::modal_artifact_source::MAX_MODAL_MANIFEST_CONTROL_BYTES,
        )
        .ok()
        .flatten()?;
    let accepted_mode_count = value.get("accepted_mode_count").and_then(serde_json::Value::as_u64);
    let block_residuals = value.get("block_residuals");
    let certified = block_residuals
        .and_then(|r| r.get("certified"))
        .and_then(serde_json::Value::as_bool)
        .or_else(|| value.get("complete").and_then(serde_json::Value::as_bool))
        .unwrap_or(accepted_mode_count.is_some_and(|n| n > 0));
    let eps_full = block_residuals
        .and_then(|r| r.get("eps_full"))
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite());
    let tolerance = block_residuals
        .and_then(|r| r.get("certification_tolerance"))
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite());
    Some((certified, accepted_mode_count, eps_full, tolerance))
}

fn associate_completed_modal_manifest_ref(
    stage_execution: &mut crate::types::StageExecutionState,
    modal: &CompletedModalEigenProjection,
) -> Result<(), ApiError> {
    let mut matching_stages = stage_execution
        .stages
        .iter_mut()
        .filter(|stage| stage.stage_id.as_deref() == Some(modal.step_id.as_str()));
    let stage = matching_stages.next().ok_or_else(|| {
        ApiError::conflict("verified modal generation has no matching eigenmodes stage record")
    })?;
    let expected_status = if modal.is_recovered {
        crate::types::StageLifecycleState::Failed
    } else {
        crate::types::StageLifecycleState::Completed
    };
    if matching_stages.next().is_some()
        || stage.kind.as_deref() != Some("eigenmodes")
        || stage.status != expected_status
    {
        return Err(ApiError::conflict(
            "verified modal generation differs from its eigenmodes stage lifecycle",
        ));
    }
    if !stage.artifact_refs.iter().any(|reference| {
        reference == MODAL_FREQUENCY_DOMAIN_MANIFEST_PATH
    }) {
        stage.artifact_refs.push(MODAL_FREQUENCY_DOMAIN_MANIFEST_PATH.to_owned());
    }
    if !modal.is_recovered {
        stage.progress_percent = Some(100.0);
    }
    if let Some((certified, accepted_mode_count, eps_full, tolerance)) =
        read_completed_modal_solver_summary(&modal.source)
    {
        stage.converged = certified;
        if let Some(count) = accepted_mode_count {
            stage.progress_label = Some(format!("{count} modes"));
            stage.progress_detail = Some(match eps_full {
                Some(eps) => format!("{count} certified modes · max residual {eps:.2e}"),
                None => format!("{count} modes published"),
            });
        } else if !modal.is_recovered && stage.progress_label.is_none() {
            stage.progress_label = Some("Completed".to_owned());
        }
        if let Some(eps) = eps_full {
            stage.metric_name = Some("max_residual_l2".to_owned());
            stage.metric_value = Some(eps);
        }
        if let Some(tol) = tolerance {
            stage.threshold = Some(tol);
        }
    } else if !modal.is_recovered {
        stage.converged = true;
        if stage.progress_label.is_none() {
            stage.progress_label = Some("Completed".to_owned());
        }
    }
    Ok(())
}

fn preserve_verified_modal_manifest_refs(
    current: &mut crate::types::StageExecutionState,
    previous: &crate::types::StageExecutionState,
) {
    for stage in current.stages.iter_mut().filter(|stage| {
        stage.kind.as_deref() == Some("eigenmodes")
            && matches!(
                stage.status,
                crate::types::StageLifecycleState::Completed
                    | crate::types::StageLifecycleState::Failed
            )
    }) {
        let prior = previous.stages.iter().find(|prior| {
            prior.stage_id == stage.stage_id
                && prior.kind.as_deref() == Some("eigenmodes")
                && prior.status == stage.status
                && prior.artifact_refs.iter().any(|reference| {
                    reference == MODAL_FREQUENCY_DOMAIN_MANIFEST_PATH
                })
        });
        if let Some(prior) = prior {
            if !stage.artifact_refs.iter().any(|reference| {
                reference == MODAL_FREQUENCY_DOMAIN_MANIFEST_PATH
            }) {
                stage.artifact_refs.push(MODAL_FREQUENCY_DOMAIN_MANIFEST_PATH.to_owned());
            }
            stage.converged = prior.converged;
            if stage.status == crate::types::StageLifecycleState::Completed {
                stage.progress_percent = prior.progress_percent.or(Some(100.0));
            }
            if stage.progress_label.is_none() {
                stage.progress_label = prior.progress_label.clone();
            }
            if stage.progress_detail.is_none() {
                stage.progress_detail = prior.progress_detail.clone();
            }
            if stage.metric_name.is_none() {
                stage.metric_name = prior.metric_name.clone();
            }
            if stage.metric_value.is_none() {
                stage.metric_value = prior.metric_value;
            }
            if stage.threshold.is_none() {
                stage.threshold = prior.threshold;
            }
        }
    }
}

fn observation_priority(lifecycle: fullmag_session::FmsTaskLifecycle, order: usize) -> (bool, usize) {
    (matches!(lifecycle, fullmag_session::FmsTaskLifecycle::Running
        | fullmag_session::FmsTaskLifecycle::Stopping), order)
}

fn observation_diagnostic_result(
    active: bool,
    result: Result<Option<crate::accepted_study_worker::AcceptedLiveObservation>, ApiError>,
) -> Result<Option<crate::accepted_study_worker::AcceptedLiveObservation>, ApiError> {
    // A terminal diagnostic cannot veto the authoritative durable outcome.
    if active { result } else { Ok(result.unwrap_or(None)) }
}

fn refresh_live_stage_progress(
    stage_execution: &mut crate::types::StageExecutionState,
    live_observation: Option<&(usize, crate::accepted_study_worker::AcceptedLiveObservation)>,
) {
    let Some((_, observation)) = live_observation else {
        for stage in &mut stage_execution.stages {
            if stage.antenna_progress.take().is_some() {
                stage.progress_percent = None;
                stage.progress_label = None;
                stage.progress_detail = None;
                stage.last_progress_unix_ms = None;
            }
        }
        return;
    };
    let Some(stage) = stage_execution.stages.iter_mut().find(|stage| {
        stage.stage_id.as_deref() == Some(observation.header.step_id.as_str())
    }) else {
        return;
    };
    apply_observation_stage_progress(stage, observation);
}

fn refresh_current_scalar_source_state(
    source_state: &mut Option<crate::types::CurrentScalarSourceState>,
    active_live_identity: Option<crate::types::AcceptedLiveScalarIdentity>,
    session_id: &str,
    run_id: &str,
    request_scope_epoch: &str,
    terminal: bool,
) -> bool {
    if source_state.is_none() && active_live_identity.is_none() {
        return false;
    }
    let mut current = source_state.clone().unwrap_or_default();
    let mut changed = false;
    if current.active_live_identity != active_live_identity {
        current.active_live_identity = active_live_identity.clone();
        changed = true;
    }
    let source_context_changed = current.public_source.as_ref().is_some_and(|source| {
        source.session_id != session_id
            || source.run_id != run_id
            || source.request_scope_epoch != request_scope_epoch
    });
    let accepted_identity_changed = current.accepted_live_identity.as_ref()
        .is_some_and(|identity| Some(identity) != active_live_identity.as_ref());
    let unqualified_public_pin_became_active = active_live_identity.is_some()
        && current.public_source.is_some()
        && current.accepted_live_identity.as_ref() != active_live_identity.as_ref();
    let active_observation_is_absent = !terminal
        && active_live_identity.is_none()
        && (current.public_source.is_some() || current.accepted_live_identity.is_some());
    if source_context_changed
        || accepted_identity_changed
        || unqualified_public_pin_became_active
        || active_observation_is_absent
    {
        current.public_source = None;
        current.accepted_live_identity = None;
        changed = true;
    }
    if current.public_source.is_none()
        && current.accepted_live_identity.is_none()
        && current.active_live_identity.is_none()
        && current.series.is_none()
    {
        *source_state = None;
    } else {
        *source_state = Some(current);
    }
    changed
}

fn accepted_scalar_row_already_projected(
    previous_row: Option<&crate::types::ScalarRow>,
    row: &crate::types::ScalarRow,
    source_state: Option<&crate::types::CurrentScalarSourceState>,
    active_live_identity: Option<&crate::types::AcceptedLiveScalarIdentity>,
    scalar_revision: u64,
    session_id: &str,
    run_id: &str,
    request_scope_epoch: &str,
    terminal: bool,
) -> bool {
    let Some(previous_row) = previous_row else {
        return false;
    };
    let same_physical_row = previous_row.step == row.step
        && previous_row.time.to_bits() == row.time.to_bits()
        && previous_row.e_total.to_bits() == row.e_total.to_bits()
        && previous_row.mx.to_bits() == row.mx.to_bits()
        && previous_row.my.to_bits() == row.my.to_bits()
        && previous_row.mz.to_bits() == row.mz.to_bits()
        && previous_row.direct_spin_torque == row.direct_spin_torque;
    if !same_physical_row {
        return false;
    }
    let Some(source_state) = source_state else {
        return false;
    };
    let Some(source) = source_state.public_source.as_ref() else {
        return false;
    };
    if source.session_id != session_id
        || source.run_id != run_id
        || source.request_scope_epoch != request_scope_epoch
        || source.scalar_revision != scalar_revision
        || source.source_step != row.step
    {
        return false;
    }
    if terminal {
        source_state.active_live_identity.is_none()
            && source_state.accepted_live_identity.is_none()
            && active_live_identity.is_none()
    } else {
        active_live_identity.is_some()
            && source_state.active_live_identity.as_ref() == active_live_identity
            && source_state.accepted_live_identity.as_ref() == active_live_identity
    }
}

fn apply_observation_stage_progress(
    stage: &mut crate::types::StageExecutionRecord,
    observation: &crate::accepted_study_worker::AcceptedLiveObservation,
) {
    if let Some(progress) = observation.header.operation_progress {
        stage.antenna_progress = Some(progress);
        stage.applied_step = None;
        stage.applied_time_seconds = None;
        // This percentage describes field targets only, never durable completion.
        stage.progress_percent = (matches!(progress.phase,
            fullmag_runner::AntennaOperationPhase::EvaluatingField
            | fullmag_runner::AntennaOperationPhase::ValidatingResult
            | fullmag_runner::AntennaOperationPhase::PublishingResult))
            .then_some(100.0 * progress.completed_targets as f64 / progress.total_targets as f64);
        stage.progress_label = Some(progress.phase.as_str().into());
        stage.progress_detail = Some(format!("field targets {}/{}; source cells {}; elapsed {:.1} s",
            progress.completed_targets, progress.total_targets, progress.source_cells, progress.elapsed_seconds));
        stage.last_progress_unix_ms = Some(observation.header.written_at_unix_ms);
    } else if let Some(stats) = observation.header.stats.as_ref() {
        if stats.time.is_finite() && stats.time >= 0.0
            && stats.dt.is_finite() && stats.dt >= 0.0 {
            stage.antenna_progress = None;
            stage.applied_step = Some(stats.step);
            stage.applied_time_seconds = Some(stats.time);
            let hysteresis_progress = observation.header.hysteresis_progress.as_ref();
            if let Some(field_m_t) = hysteresis_progress.and_then(|progress| progress.field_m_t) {
                stage.current_field_m_t = Some(field_m_t);
            }
            if let Some(point_index) = hysteresis_progress.and_then(|progress| progress.point_index) {
                stage.current_point_index = Some(point_index);
            }
            if let Some(step_index) = hysteresis_progress.and_then(|progress| progress.settle_step_index) {
                stage.current_settle_step_index = Some(step_index);
            }
            if let Some(step_kind) = hysteresis_progress.and_then(|progress| progress.settle_step_kind.as_ref()) {
                stage.current_settle_step_kind = Some(step_kind.clone());
            }
            if let Some(step_method) = hysteresis_progress.and_then(|progress| progress.settle_step_method.as_ref()) {
                stage.current_settle_step_method = Some(step_method.clone());
            }
            stage.progress_label = if hysteresis_progress.and_then(|progress| progress.field_m_t).is_some() {
                Some("Hysteresis sweep".to_owned())
            } else {
                Some("Solver update".to_owned())
            };
            stage.progress_detail = if let Some(field_m_t) = hysteresis_progress.and_then(|progress| progress.field_m_t) {
                Some(format!(
                    "H = {:.2} mT · point {} · step {}",
                    field_m_t,
                    hysteresis_progress
                        .and_then(|progress| progress.point_index)
                        .unwrap_or(0),
                    stats.step
                ))
            } else {
                Some(format!("step {}; time {:.9e} s; dt {:.9e} s",
                    stats.step, stats.time, stats.dt))
            };
            stage.last_progress_unix_ms = Some(observation.header.written_at_unix_ms);
        }
    }
}

fn modal_progress_counter(
    metrics: &std::collections::BTreeMap<String, f64>,
    key: &str,
) -> Option<u64> {
    let value = *metrics.get(key)?;
    (value.is_finite()
        && value >= 0.0
        && value.fract() == 0.0
        && value < (1_u64 << 53) as f64)
        .then_some(value as u64)
}

fn modal_progress_tagged<'a>(
    metrics: &'a std::collections::BTreeMap<String, f64>,
    prefix: &str,
) -> Option<&'a str> {
    let mut matches = metrics.iter().filter_map(|(key, value)| {
        key.strip_prefix(prefix)
            .filter(|suffix| !suffix.is_empty() && *value == 1.0)
    });
    let value = matches.next()?;
    matches.next().is_none().then_some(value)
}

fn modal_progress_phase(
    metrics: &std::collections::BTreeMap<String, f64>,
) -> (&'static str, &'static str) {
    if metrics.get("window_phase_base") == Some(&1.0) {
        return ("solving_native_frequency_window_base", "Solving frequency window (base)");
    }
    if metrics.get("window_phase_refinement") == Some(&1.0) {
        return (
            "solving_native_frequency_window_refinement",
            "Solving frequency window (refinement)",
        );
    }
    if let Some(kind) = modal_progress_tagged(metrics, "phase_kind:") {
        return match kind {
            "starting_modal_solver" => ("starting_modal_solver", "Starting modal solver"),
            "preparing_k_path_sample" => ("preparing_k_path_sample", "Preparing k-path sample"),
            "admitting_eigen_k_workers" => {
                ("admitting_eigen_k_workers", "Scheduling k-path workers")
            }
            "materializing_equilibrium" => {
                ("materializing_equilibrium", "Materializing equilibrium")
            }
            "assembling_operator" => ("assembling_operator", "Assembling eigen operator"),
            "solving_native_shift_invert" => {
                ("solving_native_shift_invert", "Solving native shift-invert")
            }
            "solving_native_contour_interval" => {
                ("solving_native_contour_interval", "Solving contour interval")
            }
            "cancelling_native_shift_invert" => {
                ("cancelling_native_shift_invert", "Cancelling modal solve")
            }
            "solving_sparse_lobpcg" => ("solving_sparse_lobpcg", "Solving sparse LOBPCG"),
            "solving_dense" => ("solving_dense", "Solving dense eigenproblem"),
            "writing_artifacts" => ("writing_artifacts", "Writing eigen artifacts"),
            "publishing_artifacts" => ("publishing_artifacts", "Publishing modal artifacts"),
            "completed" => ("completed", "Finalizing modal solve"),
            _ => ("solving", "Solving eigenmodes"),
        };
    }
    if metrics
        .get("phase_materializing_equilibrium")
        .is_some_and(|v| *v > 0.0)
    {
        ("materializing_equilibrium", "Materializing equilibrium")
    } else if metrics
        .get("phase_assembling_operator")
        .is_some_and(|v| *v > 0.0)
    {
        ("assembling_operator", "Assembling eigen operator")
    } else if metrics
        .get("phase_solving_sparse_lobpcg")
        .is_some_and(|v| *v > 0.0)
    {
        ("solving_sparse_lobpcg", "Solving sparse LOBPCG")
    } else if metrics.get("phase_solving_dense").is_some_and(|v| *v > 0.0) {
        ("solving_dense", "Solving dense eigenproblem")
    } else if metrics
        .get("phase_writing_artifacts")
        .is_some_and(|v| *v > 0.0)
    {
        ("writing_artifacts", "Writing eigen artifacts")
    } else if metrics.get("phase_completed").is_some_and(|v| *v > 0.0) {
        ("completed", "Finalizing modal solve")
    } else {
        ("solving", "Solving eigenmodes")
    }
}

fn modal_progress_solver<'a>(
    metrics: &'a std::collections::BTreeMap<String, f64>,
) -> Option<&'a str> {
    if let Some(kind) = modal_progress_tagged(metrics, "solver_kind:") {
        return Some(kind);
    }
    if metrics.get("solver_cpu_sparse_lobpcg") == Some(&1.0) {
        return Some("cpu_sparse_lobpcg");
    }
    None
}

fn modal_parallel_execution_telemetry(
    metrics: &std::collections::BTreeMap<String, f64>,
) -> Option<fullmag_runner::LiveParallelExecutionTelemetry> {
    if metrics.get("parallel_telemetry_available") != Some(&1.0) {
        return None;
    }
    let scalar_u32 = |key: &str| -> Option<u32> {
        let v = modal_progress_counter(metrics, key)?;
        u32::try_from(v).ok()
    };
    let scalar_u64_pair = |key: &str| -> Option<u64> {
        let lo = scalar_u32(&format!("{key}_lo"))?;
        let hi = scalar_u32(&format!("{key}_hi"))?;
        Some((u64::from(hi) << 32) | u64::from(lo))
    };
    let optional_u32 = |key: &str| -> Option<Option<u32>> {
        match metrics.get(key) {
            None => Some(None),
            Some(_) => scalar_u32(key).map(Some),
        }
    };
    let optional_f64 = |key: &str| -> Option<Option<f64>> {
        match metrics.get(key) {
            None => Some(None),
            Some(v) if v.is_finite() => Some(Some(*v)),
            Some(_) => None,
        }
    };
    let optional_u64_pair = |key: &str| -> Option<Option<u64>> {
        let has_lo = metrics.contains_key(&format!("{key}_lo"));
        let has_hi = metrics.contains_key(&format!("{key}_hi"));
        match (has_lo, has_hi) {
            (false, false) => Some(None),
            (true, true) => scalar_u64_pair(key).map(Some),
            _ => None,
        }
    };
    let cpu_target_percent = metrics.get("parallel_cpu_target_percent").copied()?;
    let memory_target_percent = metrics.get("parallel_memory_target_percent").copied()?;
    if !cpu_target_percent.is_finite()
        || !memory_target_percent.is_finite()
        || cpu_target_percent <= 0.0
        || memory_target_percent <= 0.0
    {
        return None;
    }
    Some(fullmag_runner::LiveParallelExecutionTelemetry {
        sampled_at_unix_ms: scalar_u64_pair("parallel_sampled_at_unix_ms")?,
        active_workers: scalar_u32("parallel_active_workers")?,
        admission_desired_workers: scalar_u32("parallel_admission_desired_workers")?,
        admission_worker_limit: optional_u32("parallel_admission_worker_limit")?,
        admission_pending_samples: scalar_u32("parallel_admission_pending_samples")?,
        resolved_workers: optional_u32("parallel_resolved_workers")?,
        cpu_target_percent,
        memory_target_percent,
        memory_reserve_bytes: scalar_u64_pair("parallel_memory_reserve_bytes")?,
        cpu_target_kind: modal_progress_tagged(metrics, "parallel_cpu_target_kind:")?.to_owned(),
        cpu_busy_percent: optional_f64("parallel_cpu_busy_percent")?,
        allocated_cpu_cores: optional_f64("parallel_allocated_cpu_cores")?,
        cpu_available_cores: optional_f64("parallel_cpu_available_cores")?,
        memory_limit_bytes: optional_u64_pair("parallel_memory_limit_bytes")?,
        memory_available_bytes: optional_u64_pair("parallel_memory_available_bytes")?,
        worker_peak_cpu_cores: optional_f64("parallel_worker_peak_cpu_cores")?,
        worker_peak_rss_bytes: optional_u64_pair("parallel_worker_peak_rss_bytes")?,
        admission_reason: modal_progress_tagged(metrics, "parallel_admission_reason:")?.to_owned(),
        terminal: metrics.get("parallel_telemetry_terminal") == Some(&1.0),
    })
}

fn apply_modal_stage_progress(
    stage: &mut crate::types::StageExecutionRecord,
    frame: &crate::accepted_study_worker::modal_lifecycle::ModalProgressFrame,
) {
    if stage.status != crate::types::StageLifecycleState::Running {
        return;
    }
    let metrics = &frame.metrics;
    let (phase_key, phase_label) = modal_progress_phase(metrics);
    let solver = modal_progress_solver(metrics);
    let is_ksp_norm = metrics.get("residual_source:ksp_norm") == Some(&1.0);

    if stage.started_at_unix_ms.is_none() {
        stage.started_at_unix_ms = Some(frame.started_at_unix_ms);
    }
    stage.last_progress_unix_ms = Some(frame.written_at_unix_ms);

    let percent = if phase_key == "starting_modal_solver" {
        None
    } else if phase_key == "publishing_artifacts" {
        metrics
            .get("percent")
            .copied()
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 99.0))
    } else {
        // Reserve 95% for publication and 100% strictly for durable completion.
        metrics
            .get("percent")
            .copied()
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 94.0))
    };
    if let Some(percent) = percent {
        stage.progress_percent = Some(percent);
    } else if phase_key == "starting_modal_solver" {
        stage.progress_percent = None;
    }
    stage.progress_label = Some(phase_label.to_owned());
    // Clear previous sample/phase residual metrics so stale values never bleed
    // across k-path samples or into non-solver phases.
    stage.metric_name = None;
    stage.metric_value = None;

    let mut parts = Vec::with_capacity(14);
    parts.push(phase_label.to_owned());
    parts.push(format!("device={}", frame.resolved_device));
    if let Some(solver) = solver {
        parts.push(format!("solver={solver}"));
    }
    let total_samples = modal_progress_counter(metrics, "total_samples")
        .filter(|v| *v > 0)
        .unwrap_or(frame.sample_count);
    if total_samples > 1 {
        if let Some(current_sample) = modal_progress_counter(metrics, "current_sample")
            .filter(|v| *v > 0)
        {
            parts.push(format!(
                "k_sample={}/{}",
                current_sample.min(total_samples),
                total_samples
            ));
        } else {
            parts.push(format!("total_samples={total_samples}"));
        }
    }
    if let (Some(current), Some(total)) = (
        modal_progress_counter(metrics, "current_subwindow").filter(|v| *v > 0),
        modal_progress_counter(metrics, "total_subwindows").filter(|v| *v > 0),
    ) {
        parts.push(format!("subwindow={}/{}", current.min(total), total));
    }
    if metrics.get("window_phase_base") == Some(&1.0) {
        parts.push("window_phase=base".to_owned());
    } else if metrics.get("window_phase_refinement") == Some(&1.0) {
        parts.push("window_phase=refinement".to_owned());
    }

    let solver_measures_modes = matches!(
        phase_key,
        "solving_native_frequency_window_base"
            | "solving_native_frequency_window_refinement"
            | "solving_native_shift_invert"
            | "solving_native_contour_interval"
            | "cancelling_native_shift_invert"
            | "solving_sparse_lobpcg"
            | "solving_dense"
            | "writing_artifacts"
            | "completed"
    );
    let requested_modes = modal_progress_counter(metrics, "requested_modes")
        .filter(|v| *v > 0)
        .unwrap_or(frame.requested_modes);
    let measured_computed_modes = modal_progress_counter(metrics, "computed_modes")
        .filter(|count| *count > 0 || solver_measures_modes);
    let candidate_modes = modal_progress_counter(metrics, "candidate_modes").unwrap_or(0);
    if requested_modes > 0 {
        parts.push(format!("requested_modes={requested_modes}"));
    }
    if let Some(computed_modes) = measured_computed_modes {
        parts.push(format!("computed_modes={computed_modes}"));
        if candidate_modes > computed_modes {
            parts.push(format!("candidate_modes={candidate_modes}"));
        }
    }

    if let Some(iteration) = modal_progress_counter(metrics, "iteration") {
        if let Some(max_iterations) =
            modal_progress_counter(metrics, "max_iterations").filter(|v| *v > 0)
        {
            parts.push(format!("iteration={iteration}/{max_iterations}"));
        } else {
            parts.push(format!("iteration={iteration}"));
        }
    }
    if !is_ksp_norm {
        if let Some(residual) = metrics
            .get("residual")
            .copied()
            .filter(|v| v.is_finite() && *v >= 0.0)
        {
            parts.push(format!("residual={residual:.3e}"));
            stage.metric_name = Some("residual_relative_l2".to_owned());
            stage.metric_value = Some(residual);
        }
    } else {
        if let Some(linear_iter) = modal_progress_counter(metrics, "linear_iteration") {
            if let Some(limit) =
                modal_progress_counter(metrics, "max_linear_iterations").filter(|v| *v > 0)
            {
                parts.push(format!("linear_iteration={linear_iter}/{limit}"));
            } else {
                parts.push(format!("linear_iteration={linear_iter}"));
            }
        }
        if let Some(norm) = metrics
            .get("linear_residual_norm")
            .copied()
            .filter(|v| v.is_finite() && *v >= 0.0)
        {
            parts.push(format!("ksp_norm={norm:.3e}"));
            stage.metric_name = Some("ksp_residual_norm".to_owned());
            stage.metric_value = Some(norm);
        }
        if let Some(role) = modal_progress_tagged(metrics, "linear_solver_role:")
            .filter(|role| matches!(*role, "poisson" | "shift_invert"))
        {
            parts.push(format!("linear_solver_role={role}"));
        }
        if let Some(ksp_type) = modal_progress_tagged(metrics, "linear_ksp_type:")
            .filter(|ksp| matches!(*ksp, "cg" | "gmres" | "fgmres" | "preonly"))
        {
            parts.push(format!("linear_ksp_type={ksp_type}"));
        }
    }

    if let Some(active_nodes) = modal_progress_counter(metrics, "active_nodes").filter(|v| *v > 0) {
        parts.push(format!("active_nodes={active_nodes}"));
    }
    if let Some(effective_dof) =
        modal_progress_counter(metrics, "effective_dof").filter(|v| *v > 0)
    {
        parts.push(format!("effective_dof={effective_dof}"));
    }
    if let Some(seconds) = metrics
        .get("subwindow_elapsed_seconds")
        .copied()
        .filter(|v| v.is_finite() && *v >= 0.0)
    {
        parts.push(format!("subwindow_s={seconds:.1}"));
    }
    if let Some(seconds) = metrics
        .get("window_elapsed_seconds")
        .copied()
        .filter(|v| v.is_finite() && *v >= 0.0)
    {
        parts.push(format!("window_s={seconds:.1}"));
    }
    if metrics
        .get("warning_dense_o_n3")
        .is_some_and(|v| *v > 0.0)
    {
        parts.push("warning=dense O(n^3) path has no internal iteration telemetry".to_owned());
    }

    stage.progress_detail = Some(parts.join("; "));
    if metrics.get("parallel_telemetry_available") == Some(&1.0) {
        stage.parallel_execution = modal_parallel_execution_telemetry(metrics);
    }
}

fn read_live_modal_progress_best_effort(
    store_root: &std::path::Path,
    run_id: &str,
    task_id: &str,
    step_id: &str,
    attempt_id: &str,
    ownership_epoch: u64,
    previous_identity: Option<String>,
    previous_sequence: Option<u64>,
) -> (
    Option<Box<crate::accepted_study_worker::modal_lifecycle::ModalProgressFrame>>,
    Option<String>,
    Option<u64>,
) {
    let identity = format!("{task_id}:{attempt_id}:{ownership_epoch}");
    // Optional modal progress telemetry must never block durable run catalog
    // projection (e.g. transitions to Stopping/Completed). Reject malformed or
    // regressed samples with a warning and retain durable state projection.
    let frame = match crate::accepted_study_worker::modal_lifecycle::read_progress(
        store_root,
        run_id,
        task_id,
        step_id,
        attempt_id,
        ownership_epoch,
    ) {
        Ok(frame) => frame,
        Err(error) => {
            tracing::warn!(
                %error,
                run_id = %run_id,
                task_id = %task_id,
                "ignoring invalid accepted modal eigen progress sample"
            );
            return (None, previous_identity, previous_sequence);
        }
    };
    if let Some((previous, next)) =
        previous_sequence.zip(frame.as_ref().map(|value| value.sequence))
    {
        if next < previous {
            tracing::warn!(
                run_id = %run_id,
                task_id = %task_id,
                previous_sequence = previous,
                observed_sequence = next,
                "ignoring regressed accepted modal eigen progress sequence"
            );
            return (None, previous_identity, previous_sequence);
        }
    }
    let sequence = frame.as_ref().map(|value| value.sequence);
    (frame.map(Box::new), Some(identity), sequence)
}

#[inline(never)]
fn load_live_modal_progress(
    store_root: &std::path::Path,
    context: &ProjectionContext,
    previous_cursor: Option<&ProjectionCursor>,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    active_task: Option<(usize, &fullmag_session::FmsTaskCatalogEntry)>,
) -> (
    Option<Box<crate::accepted_study_worker::modal_lifecycle::ModalProgressFrame>>,
    Option<String>,
    Option<u64>,
) {
    let Some((order, task)) = active_task.filter(|(order, task)| {
        matches!(
            task.lifecycle,
            fullmag_session::FmsTaskLifecycle::Running
                | fullmag_session::FmsTaskLifecycle::Stopping
        ) && matches!(
            accepted.lowered.steps[*order].kind,
            fullmag_authoring::StudyStepKind::Primitive {
                stage_kind: fullmag_authoring::StudyPrimitiveStageKind::Eigenmodes,
            }
        )
    }) else {
        return (None, None, None);
    };
    let step_id = &accepted.lowered.steps[order].step_id;
    let (Some(attempt_id), Some(ownership_epoch)) =
        (task.attempt_id.as_deref(), task.ownership_epoch)
    else {
        return (None, None, None);
    };
    let identity = format!("{}:{attempt_id}:{ownership_epoch}", task.task_id);
    let previous_matching = previous_cursor.filter(|cursor| {
        cursor_matches_context(cursor, context)
            && cursor.live_modal_progress_identity.as_deref() == Some(identity.as_str())
    });
    let previous_identity = previous_matching
        .and_then(|cursor| cursor.live_modal_progress_identity.clone());
    let previous_sequence = previous_matching
        .and_then(|cursor| cursor.live_modal_progress_sequence);
    read_live_modal_progress_best_effort(
        store_root,
        &context.run_id,
        &task.task_id,
        step_id,
        attempt_id,
        ownership_epoch,
        previous_identity,
        previous_sequence,
    )
}

#[inline(never)]
fn apply_live_modal_progress_to_stage_execution(
    stage_execution: &mut crate::types::StageExecutionState,
    frame: &crate::accepted_study_worker::modal_lifecycle::ModalProgressFrame,
) {
    let Some(stage) = stage_execution.stages.iter_mut().find(|stage| {
        stage.stage_id.as_deref() == Some(frame.step_id.as_str())
            && stage.kind.as_deref() == Some("eigenmodes")
    }) else {
        return;
    };
    apply_modal_stage_progress(stage, frame);
}

#[cfg(test)]
mod current_scalar_source_identity_tests {
    use super::{
        accepted_scalar_row_already_projected, refresh_current_scalar_source_state,
    };
    use crate::types::{
        AcceptedLiveScalarIdentity, CurrentScalarSourceState, ScalarRow,
    };

    fn header(
        task_id: &str,
        step_id: &str,
        attempt_id: &str,
        ownership_epoch: u64,
        sequence: u64,
    ) -> crate::accepted_study_worker::AcceptedLiveObservationHeader {
        crate::accepted_study_worker::AcceptedLiveObservationHeader {
            schema_version: crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_SCHEMA.into(),
            run_id: "run".into(),
            task_id: task_id.into(),
            step_id: step_id.into(),
            attempt_id: attempt_id.into(),
            ownership_epoch,
            realization: "fem_gpu".into(),
            sequence,
            written_at_unix_ms: 10_000 + sequence,
            stats: None,
            hysteresis_progress: None,
            operation_progress: None,
            magnetization: None,
        }
    }

    fn scalar_row() -> ScalarRow {
        serde_json::from_value(serde_json::json!({
            "kind": "physical_observation",
            "step": 0,
            "time": 0.0,
            "solver_dt": 1.0e-15,
            "mx": 0.1,
            "my": 0.2,
            "mz": 0.3,
            "e_ex": 1.0,
            "e_demag": 2.0,
            "e_ext": 3.0,
            "e_total": 6.0,
            "max_dm_dt": 4.0,
            "max_h_eff": 5.0,
            "max_h_demag": 6.0
        }))
        .expect("physical scalar row fixture")
    }

    fn pinned_source(identity: AcceptedLiveScalarIdentity, revision: u64) -> CurrentScalarSourceState {
        CurrentScalarSourceState {
            series: None,
            public_source: Some(crate::schemas::scalars::ScalarObservationSource {
                session_id: "session".into(),
                run_id: "run".into(),
                request_scope_epoch: "instance:7".into(),
                source_step: 0,
                scalar_revision: revision,
            }),
            accepted_live_identity: Some(identity.clone()),
            active_live_identity: Some(identity),
        }
    }

    fn source_matches(
        previous: &ScalarRow,
        row: &ScalarRow,
        state: Option<&CurrentScalarSourceState>,
        identity: Option<&AcceptedLiveScalarIdentity>,
        revision: u64,
        terminal: bool,
    ) -> bool {
        accepted_scalar_row_already_projected(
            Some(previous), row, state, identity, revision,
            "session", "run", "instance:7", terminal,
        )
    }

    #[test]
    fn identical_clock_and_values_from_new_stage_or_attempt_are_not_deduplicated() {
        let previous_row = scalar_row();
        let new_row = scalar_row();
        let old_identity = AcceptedLiveScalarIdentity::from_header(
            &header("task-a", "stage-a", "attempt-a", 3, 8),
        );
        let changed_identities = [
            AcceptedLiveScalarIdentity::from_header(
                &header("task-b", "stage-a", "attempt-a", 3, 1),
            ),
            AcceptedLiveScalarIdentity::from_header(
                &header("task-a", "stage-b", "attempt-a", 3, 1),
            ),
            AcceptedLiveScalarIdentity::from_header(
                &header("task-a", "stage-a", "attempt-b", 3, 1),
            ),
            AcceptedLiveScalarIdentity::from_header(
                &header("task-a", "stage-a", "attempt-a", 4, 1),
            ),
        ];

        for new_identity in changed_identities {
            let mut source = Some(pinned_source(old_identity.clone(), 11));
            assert!(refresh_current_scalar_source_state(
                &mut source, Some(new_identity.clone()), "session", "run", "instance:7", false,
            ));
            let refreshed = source.as_ref().expect("new active identity retained");
            assert_eq!(refreshed.active_live_identity.as_ref(), Some(&new_identity));
            assert!(refreshed.public_source.is_none());
            assert!(refreshed.accepted_live_identity.is_none());
            assert!(
                !source_matches(
                    &previous_row, &new_row, source.as_ref(), Some(&new_identity), 11, false,
                ),
                "same step/time/value from a different stage attempt must reach normal scalar upsert"
            );
            let mut rows = vec![previous_row.clone()];
            assert!(
                crate::session::upsert_scalar_row(&mut rows, new_row.clone()),
                "the existing equal-step upsert replaces the current physical row and advances its revision"
            );

            let updated_pin = pinned_source(new_identity.clone(), 12);
            assert!(source_matches(
                &new_row, &new_row, Some(&updated_pin), Some(&new_identity), 12, false,
            ));
        }
    }

    #[test]
    fn worker_sequence_tick_does_not_change_attempt_scalar_identity() {
        let first = AcceptedLiveScalarIdentity::from_header(
            &header("task-a", "stage-a", "attempt-a", 3, 8),
        );
        let next_sequence = AcceptedLiveScalarIdentity::from_header(
            &header("task-a", "stage-a", "attempt-a", 3, 9),
        );
        assert_eq!(first, next_sequence);

        let row = scalar_row();
        let source = pinned_source(first.clone(), 11);
        let mut state = Some(source);
        assert!(!refresh_current_scalar_source_state(
            &mut state, Some(next_sequence.clone()), "session", "run", "instance:7", false,
        ));
        assert!(source_matches(&row, &row, state.as_ref(), Some(&next_sequence), 11, false));
    }

    #[test]
    fn missing_active_header_invalidates_prior_live_source_without_a_new_row() {
        let old_identity = AcceptedLiveScalarIdentity::from_header(
            &header("task-a", "stage-a", "attempt-a", 3, 8),
        );
        let row = scalar_row();
        let mut state = Some(pinned_source(old_identity, 11));

        assert!(refresh_current_scalar_source_state(
            &mut state, None, "session", "run", "instance:7", false,
        ));
        assert!(state.is_none());
        assert!(!source_matches(&row, &row, state.as_ref(), None, 11, false));
    }

    #[test]
    fn active_runtime_without_a_live_header_clears_a_terminal_only_pin() {
        let row = scalar_row();
        let mut state = Some(CurrentScalarSourceState {
            series: None,
            public_source: Some(crate::schemas::scalars::ScalarObservationSource {
                session_id: "session".into(),
                run_id: "run".into(),
                request_scope_epoch: "instance:7".into(),
                source_step: 0,
                scalar_revision: 11,
            }),
            accepted_live_identity: None,
            active_live_identity: None,
        });

        assert!(refresh_current_scalar_source_state(
            &mut state, None, "session", "run", "instance:7", false,
        ));
        assert!(state.is_none());
        assert!(!source_matches(&row, &row, state.as_ref(), None, 11, false));
    }

    #[test]
    fn private_attempt_identity_does_not_change_public_scalar_source_wire_shape() {
        let identity = AcceptedLiveScalarIdentity::from_header(
            &header("task-a", "stage-a", "attempt-a", 3, 8),
        );
        let source = pinned_source(identity, 11);
        assert_eq!(
            serde_json::to_value(source.public_source.expect("public source")).unwrap(),
            serde_json::json!({
                "session_id": "session",
                "run_id": "run",
                "request_scope_epoch": "instance:7",
                "source_step": 0,
                "scalar_revision": 11
            })
        );
    }

    #[test]
    fn terminal_scalar_pin_keeps_non_live_dedup_semantics() {
        let row = scalar_row();
        let source = CurrentScalarSourceState {
            series: None,
            public_source: Some(crate::schemas::scalars::ScalarObservationSource {
                session_id: "session".into(),
                run_id: "run".into(),
                request_scope_epoch: "instance:7".into(),
                source_step: 0,
                scalar_revision: 11,
            }),
            accepted_live_identity: None,
            active_live_identity: None,
        };
        assert!(source_matches(&row, &row, Some(&source), None, 11, true));
    }
}

fn stage_failure_summary(reason: &str, lease_token: &str) -> String {
    let report = reason.split_once(" | stdout:").map_or(reason, |(head, _)| head);
    let summary = crate::router_v2::handlers::simulation::stage_recovery::worker_failure_summary(
        report, lease_token,
    );
    // An unstructured worker stderr excerpt can contain command lines and paths.
    if let Some(status) = summary.strip_prefix("accepted worker process failed (") {
        for prefix in ["signal: 9 (SIGKILL)", "signal: 11 (SIGSEGV)", "signal: 6 (SIGABRT)", "exit status: 137"] {
            if status.strip_prefix(prefix).is_some_and(|tail| tail.starts_with(')') || tail.starts_with(" (core dumped))")) {
                return format!("Worker process failed ({prefix}).");
            }
        }
        return "Worker process failed before reporting a solver error.".into();
    }
    summary.split_whitespace().map(|word| {
        let diagnostic = word.split_once('=').is_some_and(|(key, value)| match key {
            "armijo_device" => matches!(value, "cpu" | "gpu"),
            "armijo_reason" => matches!(value, "non_descent" | "unchanged" | "uncertain"
                | "zero_threshold" | "nonfinite" | "insufficient" | "insufficient_decrease"),
            "accepted_step" | "raw_gradient_restart" | "rejected_attempts" | "renormalized_nodes" =>
                value.parse::<u64>().is_ok(),
            "current_torque_apm" | "torque_tolerance_apm" =>
                value.parse::<f64>().is_ok_and(|v| v.is_finite() && v >= 0.0),
            _ => false,
        });
        if word.contains(['/', '\\']) || (word.contains('=') && !diagnostic) {
            "[redacted]"
        } else {
            word
        }
    }).collect::<Vec<_>>().join(" ").chars().take(768).collect()
}

/// Observe diagnostics under the same read fence as the failed catalog. They
/// cannot establish a lifecycle, an end time, or a verified journal cache hit.
fn failed_exit_summaries(
    store: &fullmag_session::SessionStore,
    catalog: &fullmag_session::FmsRunCatalog,
) -> std::collections::BTreeMap<String, String> {
    let Ok(receipts) = store.list_worker_process_exit_receipts(&catalog.run_id) else {
        return Default::default();
    };
    catalog.tasks.iter().filter_map(|task| {
        let reason = verified_worker_failure(
            store, &catalog.run_id, task, &receipts, WorkerFailureSource::PendingJournal,
        )?;
        Some((task.task_id.clone(), reason))
    }).collect()
}

#[derive(Clone, Copy)]
pub(crate) enum WorkerFailureSource {
    PendingJournal,
    History,
}

/// Called under the same read fence as the catalog. Only the historical views
/// accept wait receipts predating termination_evidence. Neither path treats
/// supervisor loss, an operator stop or an ambiguous receipt as a solver error.
pub(crate) fn verified_worker_failure(
    store: &fullmag_session::SessionStore,
    run_id: &str,
    task: &fullmag_session::FmsTaskCatalogEntry,
    receipts: &[fullmag_session::FmsWorkerProcessExitReceipt],
    source: WorkerFailureSource,
) -> Option<String> {
    use fullmag_session::{FmsResourceLeaseState, FmsTaskLifecycle, FmsWorkerProcessTerminationEvidence};
    if task.lifecycle != FmsTaskLifecycle::Failed {
        return None;
    }
    let genesis = task.coordinator_genesis.as_ref()?;
    let mut matching = receipts.iter().filter(|exit| {
        exit.run_id == run_id && exit.validate_for_task(task).is_ok()
    });
    let exit = matching.next()?;
    if matching.next().is_some() || exit.status_success || exit.stop_requested
        || exit.lease_token != genesis.lease_token
    {
        return None;
    }
    match exit.termination_evidence.as_ref() {
        Some(FmsWorkerProcessTerminationEvidence::WaitStatus) => {}
        None if matches!(source, WorkerFailureSource::History) => {}
        _ => return None,
    }
    let mut lease = store.read_resource_lease(run_id, &exit.resource_id, &exit.lease_token).ok()??;
    if lease.state != FmsResourceLeaseState::Released || lease.released_at.is_none() {
        return None;
    }
    // Validate the receipted pre-release identity in memory only.
    lease.state = FmsResourceLeaseState::Active;
    lease.released_at = None;
    exit.validate_for_lease(&lease).ok()?;
    let reason = stage_failure_summary(exit.failure_reason.as_deref()?, &exit.lease_token);
    (!reason.is_empty()).then_some(reason)
}

/// Reuse details only for the same task input, attempt and lifecycle. Durable
/// entries are immutable; heartbeat revisions must not trigger a full replay.
fn load_stage_journal_details(
    store: &fullmag_session::SessionStore,
    catalog: &fullmag_session::FmsRunCatalog,
    previous: Option<&StageJournalDetailsCache>,
) -> Result<StageJournalCapture, ApiError> {
    use fullmag_session::FmsTaskLifecycle as Life;
    let _elapsed = ProjectionPhaseTimer::new("stage_journal_total");
    let mut details = matching_journal_cache(catalog, previous);
    let missing = catalog.tasks.iter().filter(|task| !details.contains_key(&task.task_id))
        .filter(|task| task.attempt_id.is_some() && task.ownership_epoch.is_some()
            && matches!(task.lifecycle, Life::Running | Life::Stopping | Life::Succeeded
                | Life::Failed | Life::Cancelled | Life::Interrupted)).collect::<Vec<_>>();
    if missing.is_empty() { return Ok(StageJournalCapture { details, pending: false }); }
    let journal = {
        let _elapsed = ProjectionPhaseTimer::new("stage_journal_snapshot");
        match store.read_coordinator_journal_batched_readonly(catalog) {
            Ok(Some(journal)) => journal,
            Ok(None) => return Ok(StageJournalCapture { details, pending: true }),
            Err(error) if error.chain().any(|cause| matches!(cause.downcast_ref::<std::fs::TryLockError>(),
                Some(std::fs::TryLockError::WouldBlock))) => {
                // Only native shared-lock acquisition has this typed error.
                // No unlocked journal read or fabricated verified cache entry.
                return Ok(StageJournalCapture { details, pending: true });
            }
            Err(error) => return Err(ApiError::conflict(format!("read accepted stage journal: {error:#}"))),
        }
    };
    let _elapsed = ProjectionPhaseTimer::new("stage_journal_interpretation");
    for task in missing {
        if let Some(watermark) = task.coordinator_watermark {
            let mut command = 0;
            let mut event = 0;
            for entry in journal.iter().filter(|entry| entry.task_id == task.task_id
                && Some(entry.attempt_id.as_str()) == task.attempt_id.as_deref()
                && Some(entry.ownership_epoch) == task.ownership_epoch) {
                match entry.direction {
                    fullmag_session::FmsCoordinatorJournalDirection::Command => command = command.max(entry.sequence),
                    fullmag_session::FmsCoordinatorJournalDirection::Event => event = event.max(entry.sequence),
                }
            }
            if command != watermark.command_sequence || event != watermark.event_sequence {
                return Err(ApiError::conflict("accepted stage catalog watermark differs from its durable journal"));
            }
        }
        details.insert(task.task_id.clone(), CachedStageJournalDetails {
            resource_id: task.resource_id.clone(),
            genesis_digest: task.coordinator_genesis.as_ref().map(|g| g.checkpoint_sha256.clone()),
            run_id: catalog.run_id.clone(), input_fingerprint: task.input_fingerprint.clone(),
            attempt_id: task.attempt_id.clone(), ownership_epoch: task.ownership_epoch,
            lifecycle: task.lifecycle, watermark: task.coordinator_watermark,
            details: stage_journal_details_for_task(&catalog.run_id, task, &journal)?,
        });
    }
    Ok(StageJournalCapture { details, pending: false })
}

/// UTC timestamps describe durable worker stage events, not native-call or CPU time.
fn stage_journal_details_for_task(
    run_id: &str,
    task: &fullmag_session::FmsTaskCatalogEntry,
    journal: &[fullmag_session::FmsCoordinatorJournalEntry],
) -> Result<StageJournalDetails, ApiError> {
    use fullmag_application::{
        CoordinatorMessage as Message, TaskLifecycle as TaskLife, WorkerCommand, WorkerEvent,
    };
    use fullmag_session::{FmsCoordinatorJournalDirection as Direction, FmsTaskLifecycle as Life};

    let mut details = StageJournalDetails::default();
    let (Some(attempt_id), Some(epoch)) = (task.attempt_id.as_deref(), task.ownership_epoch) else {
        return Ok(details);
    };
    let mut failure_reason = None;
    let mut stop_reason = None;
    let mut saw_started = false;
    for entry in journal.iter().filter(|entry| {
        entry.task_id == task.task_id
            && entry.attempt_id == attempt_id
            && entry.ownership_epoch == epoch
    }) {
        entry.validate_for_task(task).map_err(|error| {
            ApiError::conflict(format!("invalid accepted stage journal entry: {error}"))
        })?;
        let transition: fullmag_application::CoordinatorTransition =
            serde_json::from_value(entry.payload.clone()).map_err(|error| {
                ApiError::conflict(format!(
                    "accepted task coordinator transition is invalid: {error}"
                ))
            })?;
        let checkpoint = &transition.checkpoint;
        let claim = &checkpoint.claim;
        if entry.run_id != run_id
            || claim.run_id.as_str() != run_id
            || claim.task_id.as_str() != task.task_id
            || claim.attempt_id.as_str() != attempt_id
            || claim.ownership_epoch.value() != epoch
            || entry.lease_token != claim.lease.lease_token.as_str()
            || task.resource_id.as_ref().is_some_and(|id| id != &claim.lease.resource_id)
            || task.coordinator_genesis.as_ref().is_some_and(|g| g.lease_token != entry.lease_token)
            || transition.schema_version != fullmag_application::COORDINATOR_TRANSITION_SCHEMA
            || checkpoint.schema_version != fullmag_application::COORDINATOR_CHECKPOINT_SCHEMA
            || checkpoint.task.run_id != claim.run_id
            || checkpoint.task.task_id != claim.task_id
            || checkpoint.task.attempt_id.as_ref() != Some(&claim.attempt_id)
            || checkpoint.task.ownership_epoch != Some(claim.ownership_epoch)
            || checkpoint.task.input_fingerprint != task.input_fingerprint
        {
            return Err(ApiError::conflict(
                "accepted stage journal claim differs from its task attempt",
            ));
        }
        checkpoint.task.fence(claim).map_err(|error| {
            ApiError::conflict(format!(
                "accepted stage checkpoint claim is invalid: {error}"
            ))
        })?;
        let timestamp = u64::try_from(entry.created_at.timestamp_millis())
            .ok()
            .filter(|value| *value > 0);
        match (entry.direction, &transition.message) {
            (Direction::Command, Message::Command(envelope)) => {
                envelope
                    .validate_for_claim(&claim.identity())
                    .map_err(|error| {
                        ApiError::conflict(format!(
                            "accepted stage command claim is invalid: {error}"
                        ))
                    })?;
                if entry.entry_id != envelope.message_id
                    || entry.sequence != envelope.sequence
                    || checkpoint.command_sequence != envelope.sequence
                    || entry.terminal
                {
                    return Err(ApiError::conflict(
                        "accepted stage command identity differs from journal",
                    ));
                }
                if let WorkerCommand::Stop { reason } = &envelope.command {
                    stop_reason = Some(reason.clone());
                }
            }
            (Direction::Event, Message::Event(envelope)) => {
                envelope
                    .validate_for_claim(&claim.identity())
                    .map_err(|error| {
                        ApiError::conflict(format!(
                            "accepted stage event claim is invalid: {error}"
                        ))
                    })?;
                if entry.entry_id != envelope.message_id
                    || entry.sequence != envelope.sequence
                    || checkpoint.event_sequence != envelope.sequence
                    || entry.terminal
                        != matches!(
                            &envelope.event,
                            WorkerEvent::Completed { .. }
                                | WorkerEvent::Failed { .. }
                                | WorkerEvent::Rejected { .. }
                        )
                {
                    return Err(ApiError::conflict(
                        "accepted stage event identity differs from journal",
                    ));
                }
                let expected_terminal = match &envelope.event {
                    WorkerEvent::Started => {
                        if saw_started || checkpoint.task.lifecycle != TaskLife::Running {
                            return Err(ApiError::conflict(
                                "accepted stage has inconsistent Started evidence",
                            ));
                        }
                        saw_started = true;
                        details.started_at_unix_ms = timestamp;
                        None
                    }
                    WorkerEvent::Completed { .. } => Some((Life::Succeeded, TaskLife::Succeeded)),
                    WorkerEvent::Stopped => Some((Life::Cancelled, TaskLife::Cancelled)),
                    WorkerEvent::Failed { reason, .. } | WorkerEvent::Rejected { reason } => {
                        failure_reason = Some(stage_failure_summary(reason, &entry.lease_token));
                        Some((Life::Failed, TaskLife::Failed))
                    }
                    _ => None,
                };
                if let Some((lifecycle, checkpoint_lifecycle)) = expected_terminal {
                    if checkpoint.task.lifecycle != checkpoint_lifecycle {
                        return Err(ApiError::conflict(
                            "accepted terminal event differs from its checkpoint",
                        ));
                    }
                    // Interrupted has no worker event of its own. Keep its historical
                    // failure reason without inventing a process termination timestamp.
                    if task.lifecycle == Life::Interrupted && lifecycle == Life::Failed {
                        continue;
                    }
                    if task.lifecycle != lifecycle {
                        return Err(ApiError::conflict(
                            "accepted terminal event differs from task lifecycle",
                        ));
                    }
                    details.completed_at_unix_ms = timestamp;
                }
            }
            _ => {
                return Err(ApiError::conflict(
                    "accepted stage journal direction differs from its transition",
                ))
            }
        }
    }
    details.reason = match task.lifecycle {
        Life::Interrupted if matches!(&task.readiness,
            fullmag_session::FmsTaskReadiness::Blocked { reason }
                if reason == fullmag_session::host_resource_ledger::CLAIMED_WORKER_INTERRUPTION_REASON) =>
            Some(fullmag_session::host_resource_ledger::CLAIMED_WORKER_INTERRUPTION_REASON.into()),
        Life::Failed | Life::Interrupted => failure_reason,
        Life::Cancelled => stop_reason,
        _ => None,
    };
    if details
        .started_at_unix_ms
        .zip(details.completed_at_unix_ms)
        .is_some_and(|(start, end)| end < start)
    {
        details.completed_at_unix_ms = None;
    }
    Ok(details)
}

fn cursor_matches_context(cursor: &ProjectionCursor, context: &ProjectionContext) -> bool {
    cursor.api_instance_id == context.api_instance_id
        && cursor.session_id == context.session_id
        && cursor.session_epoch == context.session_epoch
        && match (
            cursor.execution_input_sha256.as_deref(),
            context.execution_input.as_ref(),
        ) {
            (Some(cursor_input), Some(identity)) => cursor_input == identity.sha256,
            _ => cursor.scene_revision == context.scene_revision,
        }
        && cursor.run_id == context.run_id
}

fn compare_magnetization_outputs(
    left: &VerifiedOutput,
    right: &VerifiedOutput,
) -> std::cmp::Ordering {
    let fullmag_application::DecodedStudyArtifact::MagnetizationState(state) = &left.decoded else {
        return std::cmp::Ordering::Less;
    };
    let fullmag_application::DecodedStudyArtifact::MagnetizationState(right_state) = &right.decoded
    else {
        return std::cmp::Ordering::Greater;
    };
    left.task_order
        .cmp(&right.task_order)
        .then_with(|| state.step.cmp(&right_state.step))
        .then_with(|| state.time_s.total_cmp(&right_state.time_s))
        .then_with(|| left.object_ref.cmp(&right.object_ref))
}

fn compare_scalar_outputs(left: &VerifiedOutput, right: &VerifiedOutput) -> std::cmp::Ordering {
    let fullmag_application::DecodedStudyArtifact::Scalar(left_scalar) = &left.decoded else {
        return std::cmp::Ordering::Less;
    };
    let fullmag_application::DecodedStudyArtifact::Scalar(right_scalar) = &right.decoded else {
        return std::cmp::Ordering::Greater;
    };
    left.task_order
        .cmp(&right.task_order)
        .then_with(|| left_scalar.step.cmp(&right_scalar.step))
        .then_with(|| left_scalar.time_s.total_cmp(&right_scalar.time_s))
        .then_with(|| scalar_identity(left_scalar).cmp(&scalar_identity(right_scalar)))
}

fn scalar_identity(scalar: &fullmag_application::StudyScalarArtifact) -> String {
    format!(
        "scalar:{}:{}:{}",
        scalar.step,
        scalar.time_s.to_bits(),
        scalar.value_si.to_bits()
    )
}

fn validate_live_intent(
    context: &ProjectionContext,
    specification: &Value,
) -> Result<(), ApiError> {
    let live = specification
        .pointer("/parameters/live_workspace")
        .and_then(Value::as_object)
        .ok_or_else(|| ApiError::conflict("accepted RunIntent has no live workspace binding"))?;
    if (!context.allow_api_instance_rebind
        && live.get("api_instance_id").and_then(Value::as_str)
            != Some(context.api_instance_id.as_str()))
        || live.get("session_id").and_then(Value::as_str) != Some(context.session_id.as_str())
        || live.get("session_epoch").and_then(Value::as_u64) != Some(context.session_epoch)
    {
        return Err(ApiError::conflict_with_code(
            "accepted_projection_live_binding_mismatch",
            "accepted RunIntent is not bound to the current API instance, session and epoch",
        ));
    }
    if let Some(identity) = context.execution_input.as_ref() {
        crate::live_execution_binding::validate_input_binding(
            specification,
            identity,
            context.scene_revision,
        )?;
    } else if live.get("scene_revision").and_then(Value::as_u64) != Some(context.scene_revision) {
        return Err(ApiError::conflict_with_code(
            "accepted_projection_live_binding_mismatch",
            "historical accepted RunIntent requires its exact scene revision",
        ));
    }
    Ok(())
}

/// Runtime capabilities of the accepted step the RunIntent targets. The
/// in-process runner publishes these with its fields; without them an
/// accepted run keeps the scratch authoring capabilities, whose registry is
/// not a resolved plan, so the quantity catalog and field routes refuse every
/// field except the prepared m.
fn accepted_step_capabilities(
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    specification: &Value,
) -> Option<fullmag_runner::BackendCapabilities> {
    let step_id = specification
        .pointer("/parameters/live_workspace/step_id")
        .and_then(Value::as_str);
    let entry = accepted
        .catalog
        .entries()
        .iter()
        .find(|entry| step_id.is_none_or(|step_id| entry.step_id() == step_id))?;
    match fullmag_runner::resolve_runtime_capabilities(entry.problem()) {
        Ok(capabilities) => Some(capabilities),
        Err(error) => {
            tracing::warn!(error = %error, "accepted step runtime capabilities are unavailable");
            None
        }
    }
}

/// Accepted runs projected into an editable workspace have their own
/// lifecycle. Completing one of them makes the workspace ready for edits.
fn session_status_after_projection(run_status: &'static str) -> &'static str {
    match run_status {
        "waiting_for_solve" | "completed" | "failed" | "cancelled" => "awaiting_command",
        status => status,
    }
}

fn catalog_status(tasks: &[fullmag_session::FmsTaskCatalogEntry]) -> &'static str {
    if tasks.is_empty() {
        return "waiting_for_compute";
    }
    if tasks.iter().any(|task| {
        matches!(
            task.lifecycle,
            fullmag_session::FmsTaskLifecycle::Failed
                | fullmag_session::FmsTaskLifecycle::Interrupted
        )
    }) {
        return "failed";
    }
    if tasks
        .iter()
        .any(|task| task.lifecycle == fullmag_session::FmsTaskLifecycle::Cancelled)
    {
        return "cancelled";
    }
    if tasks
        .iter()
        .any(|task| task.lifecycle == fullmag_session::FmsTaskLifecycle::Stopping)
    {
        return "stopping";
    }
    if tasks
        .iter()
        .all(|task| task.lifecycle == fullmag_session::FmsTaskLifecycle::Succeeded)
    {
        return "completed";
    }
    if tasks
        .iter()
        .any(|task| task.lifecycle == fullmag_session::FmsTaskLifecycle::Running)
    {
        return "running";
    }
    "waiting_for_compute"
}

fn terminal_catalog_without_outputs(tasks: &[fullmag_session::FmsTaskCatalogEntry]) -> bool {
    !tasks.is_empty()
        && tasks.iter().all(|task| {
            matches!(
                task.lifecycle,
                fullmag_session::FmsTaskLifecycle::Failed
                    | fullmag_session::FmsTaskLifecycle::Interrupted
                    | fullmag_session::FmsTaskLifecycle::Cancelled
            ) && task.artifact_ids.is_empty()
        })
}

fn failed_first_task_with_unstarted_dependents(tasks: &[fullmag_session::FmsTaskCatalogEntry]) -> bool {
    let Some(first) = tasks.first() else {
        return false;
    };
    tasks.len() > 1
        && first.lifecycle == fullmag_session::FmsTaskLifecycle::Failed
        && first.attempt_id.is_some()
        && first.ownership_epoch.is_some()
        && first.resource_id.is_some()
        && matches!(
            first.observation,
            None | Some(fullmag_session::FmsObservationState::Disconnected)
        )
        && first.artifact_ids.is_empty()
        && tasks.iter().skip(1).all(|task| {
            task.lifecycle == fullmag_session::FmsTaskLifecycle::Accepted
                && task.attempt_id.is_none()
                && task.ownership_epoch.is_none()
                && task.resource_id.is_none()
                && task.resolved_input_fingerprint.is_none()
                && task.observation.is_none()
                && task.artifact_ids.is_empty()
                && task.coordinator_watermark.is_none()
                && task.coordinator_genesis.is_none()
        })
}

fn failed_first_task_matches_accepted_study(
    specification: &fullmag_application::RunSpecification,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    catalog: &fullmag_session::FmsRunCatalog,
) -> Result<bool, ApiError> {
    let planned = accepted
        .lowered
        .steps
        .iter()
        .filter(|step| matches!(step.status, fullmag_plan::StudyStepLoweringStatus::Planned))
        .collect::<Vec<_>>();
    if planned.len() < 2 || planned.len() != catalog.tasks.len() {
        return Ok(false);
    }
    let first_step_id = planned[0].step_id.as_str();
    for (index, (step, task)) in planned.iter().zip(&catalog.tasks).enumerate() {
        let task_id = fullmag_session::task_id_for_study_step(
            catalog.run_id.as_str(),
            &step.step_id,
        )
        .map_err(|error| ApiError::conflict(format!("prelaunch Study task identity is invalid: {error}")))?;
        let fingerprint = fullmag_application::study_task_input_fingerprint(specification, step)
            .map_err(|error| ApiError::conflict(format!("prelaunch Study task input is invalid: {error}")))?;
        if !matches!(step.status, fullmag_plan::StudyStepLoweringStatus::Planned)
            || task.task_id != task_id
            || task.input_fingerprint != fingerprint
            || (index > 0
                && !study_step_depends_on(accepted, &step.step_id, first_step_id))
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn study_step_depends_on<'a>(
    accepted: &'a fullmag_runtime_control::AcceptedStudySnapshot,
    step_id: &'a str,
    target_step_id: &'a str,
) -> bool {
    let steps = accepted
        .lowered
        .steps
        .iter()
        .map(|step| (step.step_id.as_str(), step))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut pending = vec![step_id];
    let mut visited = std::collections::BTreeSet::new();
    while let Some(current) = pending.pop() {
        if !visited.insert(current) {
            continue;
        }
        let Some(step) = steps.get(current) else {
            continue;
        };
        let dependencies = step
            .completion_dependencies
            .iter()
            .map(String::as_str)
            .chain(step.inputs.iter().filter(|input| input.required).filter_map(|input| {
                match &input.source {
                    fullmag_authoring::StudyInputSource::StepOutput { step_id, .. } => {
                        Some(step_id.as_str())
                    }
                    _ => None,
                }
            }));
        for dependency in dependencies {
            if dependency == target_step_id {
                return true;
            }
            pending.push(dependency);
        }
    }
    false
}

fn accepted_projection_status(
    store: &fullmag_session::SessionStore,
    run_id: &str,
    tasks: &[fullmag_session::FmsTaskCatalogEntry],
) -> Result<&'static str, ApiError> {
    let catalog_status = catalog_status(tasks);
    let start_permitted = store
        .accepted_run_start_permitted(run_id)
        .map_err(|error| {
            ApiError::conflict(format!(
                "accepted run start gate cannot be read for projection: {error}"
            ))
        })?;
    Ok(projected_status_for_gate(catalog_status, start_permitted))
}

fn projected_status_for_gate(catalog_status: &'static str, start_permitted: bool) -> &'static str {
    if catalog_status == "waiting_for_compute" && !start_permitted {
        // A manual startup run has a durable whole-Study catalog before the
        // interactive Compute command. Keep the run-level gate visible so the
        // next command releases this exact run instead of creating a second
        // accepted RunIntent.
        return "waiting_for_solve";
    }
    catalog_status
}

pub(crate) struct AcceptedFrequencyProgressView {
    pub status: String,
    pub total_frequency_count: u64,
    pub completed_frequency_count: u64,
    pub current_frequency_hz: Option<f64>,
    pub frequency_index: Option<u64>,
    pub iteration: Option<u64>,
    pub relative_residual_l2_norm: Option<f64>,
}

pub(crate) async fn read_current_accepted_frequency_progress(
    state: &Arc<AppState>,
) -> Result<Option<AcceptedFrequencyProgressView>, ApiError> {
    let Some(store_root) = state.submit_store_root.clone() else { return Ok(None); };
    let request_context = crate::capture_current_live_request_context(state).await?;
    let (run_id, step_id) = {
        let current = state.current_live_state.read().await;
        let Some(snapshot) = current.as_ref() else { return Ok(None); };
        let Some(run) = snapshot.run.as_ref().filter(|run| run.run_id.starts_with("run-live-")) else { return Ok(None); };
        let Some(stage) = snapshot.stage_execution.as_ref().and_then(|execution| execution.stages.iter()
            .find(|stage| stage.kind.as_deref() == Some("frequency_response"))) else { return Ok(None); };
        let Some(step_id) = stage.stage_id.clone() else { return Ok(None); };
        (run.run_id.clone(), step_id)
    };
    let expected_run = run_id.clone();
    let progress = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        use fullmag_session::FmsTaskLifecycle as Lifecycle;
        let store = fullmag_session::SessionStore::open_existing(&store_root)?;
        let task_id = fullmag_session::task_id_for_study_step(&run_id, &step_id)?;
        let Some(catalog) = store.read_run_catalog(&run_id)? else { return Ok(None); };
        let Some(task) = catalog.tasks.iter().find(|task| task.task_id == task_id) else { return Ok(None); };
        let Some((attempt, epoch)) = task.attempt_id.as_deref().zip(task.ownership_epoch) else { return Ok(None); };
        let status = match task.lifecycle {
            Lifecycle::Running => "running",
            Lifecycle::Stopping => "stopping",
            Lifecycle::Cancelled => "cancelled",
            Lifecycle::Failed | Lifecycle::Interrupted => "failed",
            // Completion is served from the immutable published generation.
            _ => return Ok(None),
        };
        let frame = crate::accepted_study_worker::frequency_response_lifecycle::read_progress(
            &store_root, &run_id, &task_id, &step_id, attempt, epoch,
        )?;
        Ok(frame.map(|frame| {
            let metric = |key| frame.metrics.get(key).copied();
            AcceptedFrequencyProgressView {
                status: status.into(), total_frequency_count: frame.frequency_count,
                completed_frequency_count: metric("completed_frequency_count").unwrap_or(0.0) as u64,
                current_frequency_hz: metric("frequency_hz"),
                frequency_index: metric("frequency_index").map(|v| v as u64),
                iteration: metric("iteration").map(|v| v as u64),
                relative_residual_l2_norm: metric("relative_residual_l2_norm"),
            }
        }))
    }).await.map_err(|error| ApiError::internal(format!("response progress reader panicked: {error}")))?
        .map_err(|error| ApiError::conflict(format!("invalid accepted response progress: {error:#}")))?;
    crate::validate_current_live_request_context(state, &request_context).await?;
    let current = state.current_live_state.read().await;
    if current.as_ref().and_then(|snapshot| snapshot.run.as_ref())
        .is_none_or(|run| run.run_id != expected_run)
    { return Err(ApiError::conflict("current run changed while reading response progress")); }
    Ok(progress)
}

fn active_or_completed_hysteresis_root(
    store: &fullmag_session::SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    run: &fullmag_session::FmsRunCatalog,
    task_order: &std::collections::BTreeMap<String, usize>,
) -> Option<std::path::PathBuf> {
    use fullmag_authoring::{StudyPrimitiveStageKind, StudyStepKind};
    use fullmag_session::FmsTaskLifecycle;

    let hysteresis_task_ids: std::collections::BTreeSet<String> = accepted
        .lowered
        .steps
        .iter()
        .filter(|step| {
            matches!(
                &step.kind,
                StudyStepKind::Primitive {
                    stage_kind: StudyPrimitiveStageKind::Hysteresis,
                }
            )
        })
        .filter_map(|step| {
            fullmag_session::task_id_for_study_step(
                accepted.run.specification.run_id.as_str(),
                &step.step_id,
            )
            .ok()
        })
        .collect();
    if hysteresis_task_ids.is_empty() {
        return None;
    }

    run.tasks
        .iter()
        .filter(|task| {
            hysteresis_task_ids.contains(&task.task_id)
                && matches!(
                    task.lifecycle,
                    FmsTaskLifecycle::Running
                        | FmsTaskLifecycle::Stopping
                        | FmsTaskLifecycle::Succeeded
                )
        })
        .filter_map(|task| {
            let order = *task_order.get(&task.task_id)?;
            let root = crate::accepted_study_worker::existing_private_attempt_output_dir_for_identity(
                store,
                &run.run_id,
                &task.task_id,
                task.attempt_id.as_deref()?,
                task.ownership_epoch?,
            )
            .ok()?;
            Some((order, root))
        })
        .max_by_key(|(order, _)| *order)
        .map(|(_, root)| root)
}

fn completed_transport_fields_root(
    store: &fullmag_session::SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    run: &fullmag_session::FmsRunCatalog,
    task_order: &std::collections::BTreeMap<String, usize>,
) -> Option<std::path::PathBuf> {
    use fullmag_session::FmsTaskLifecycle;

    run.tasks
        .iter()
        .filter(|task| task.lifecycle == FmsTaskLifecycle::Succeeded)
        .filter_map(|task| {
            let order = *task_order.get(&task.task_id)?;
            let root = crate::accepted_study_worker::existing_private_attempt_output_dir_for_identity(
                store, &run.run_id, &task.task_id, task.attempt_id.as_deref()?, task.ownership_epoch?,
            ).ok()?;
            let charge_only = accepted.lowered.steps.get(order)?.execution_plan.as_ref()
                .and_then(|plan| crate::accepted_study_worker::fdm_gpu_charge::module_id(&plan.backend_plan))
                .is_some();
            let quantities = if charge_only {
                ["V_electric", "J_charge"]
            } else {
                ["spin_current_tensor", "torque_stt"]
            };
            let available = |quantity: &str| {
                crate::router_v2::handlers::data::fields::transport_artifact_frame(&root, quantity)
                    .is_ok_and(|frame| frame.is_some())
            };
            let complete = if charge_only {
                quantities.iter().all(|quantity| available(quantity))
            } else {
                quantities.iter().any(|quantity| available(quantity))
            };
            complete.then_some((order, root))
        })
        .max_by_key(|(order, _)| *order)
        .map(|(_, root)| root)
}

fn verify_cas_modal_projection_step(
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    source: &crate::modal_artifact_source::ModalArtifactSource,
    step_id: &str,
    expected_recovered: bool,
) -> Result<(), ApiError> {
    use fullmag_authoring::{StudyPortDataKind, StudyPrimitiveStageKind, StudyStepKind};

    let Some(step) = accepted.lowered.steps.iter().find(|step| step.step_id == step_id) else {
        return Err(ApiError::conflict(format!(
            "modal manifest step `{step_id}` is not part of the accepted study"
        )));
    };
    let is_eigen_step = matches!(
        step.kind,
        StudyStepKind::Primitive {
            stage_kind: StudyPrimitiveStageKind::Eigenmodes,
            ..
        }
    ) && step.outputs.iter().any(|output| {
        output.port_id == fullmag_application::MODAL_EIGEN_OUTPUT_PORT
            && output.data_kind == StudyPortDataKind::Artifact
    });
    if !is_eigen_step {
        return Err(ApiError::conflict(format!(
            "modal manifest step `{step_id}` is not an eigenmodes producer"
        )));
    }
    let Some(manifest) = source.cas_manifest() else {
        return Err(ApiError::internal("expected CasManifest source"));
    };
    let expected_runtime_id = format!(
        "runtime:modal:{}:epoch-{}",
        manifest.owner.attempt_id, manifest.owner.ownership_epoch
    );
    if manifest.owner.runtime_id != expected_runtime_id {
        return Err(ApiError::conflict(
            "modal manifest runtime_id differs from producing task attempt",
        ));
    }
    if expected_recovered != manifest.recovery.is_some() {
        return Err(ApiError::conflict(
            "modal manifest recovery provenance disagrees with publication kind",
        ));
    }
    Ok(())
}

fn completed_modal_eigen_root(
    store: &Arc<fullmag_session::SessionStore>,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    context: &ProjectionContext,
    run: &fullmag_session::FmsRunCatalog,
    catalog: Option<&fullmag_session::FmsArtifactCatalog>,
    memory_reserve: Option<u64>,
) -> Result<Option<CompletedModalEigenProjection>, ApiError> {
    if run.run_id != context.run_id {
        return Err(ApiError::conflict(
            "invalid accepted FEM modal generation: modal projection catalog belongs to another run",
        ));
    }
    if let Some(catalog) = catalog {
        if catalog.run_id != context.run_id {
            return Err(ApiError::conflict(
                "invalid accepted FEM modal generation: artifact catalog belongs to another run",
            ));
        }
        // Precedence 1: accepted fullmag.study.modal_eigen_manifest@v2 in CAS.
        if let Some(resolved) = crate::modal_artifact_source::resolve_accepted_v2_modal_source(
            store,
            run,
            catalog,
            Some(&context.session_id),
            None,
        )? {
            let step_id = resolved.step_id.ok_or_else(|| {
                ApiError::conflict("accepted modal v2 manifest is missing step_id")
            })?;
            verify_cas_modal_projection_step(accepted, &resolved.source, &step_id, false)?;
            return Ok(Some(CompletedModalEigenProjection {
                source: resolved.source,
                step_id,
                is_recovered: false,
                recovery_solution_set_id: None,
            }));
        }
        // Precedence 2: legacy accepted fullmag.study.modal_eigen_bundle@v1.
        if let Some(legacy) = completed_legacy_v1_modal_eigen_root(
            store,
            accepted,
            context,
            run,
            catalog,
            memory_reserve,
        )? {
            return Ok(Some(legacy));
        }
    }
    // Precedence 3: recovered modal SolutionSet (Option B).
    if let Some(resolved) = crate::modal_artifact_source::resolve_recovered_modal_source(
        store,
        run,
        Some(&context.session_id),
        None,
    )? {
        let step_id = resolved.step_id.ok_or_else(|| {
            ApiError::conflict("recovered modal v2 manifest is missing step_id")
        })?;
        verify_cas_modal_projection_step(accepted, &resolved.source, &step_id, true)?;
        return Ok(Some(CompletedModalEigenProjection {
            source: resolved.source,
            step_id,
            is_recovered: true,
            recovery_solution_set_id: resolved.recovery_solution_set_id,
        }));
    }
    Ok(None)
}

fn completed_legacy_v1_modal_eigen_root(
    store: &fullmag_session::SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    context: &ProjectionContext,
    run: &fullmag_session::FmsRunCatalog,
    catalog: &fullmag_session::FmsArtifactCatalog,
    memory_reserve: Option<u64>,
) -> Result<Option<CompletedModalEigenProjection>, ApiError> {
    use anyhow::{bail, Context};
    use fullmag_authoring::{StudyPortDataKind, StudyPrimitiveStageKind, StudyStepKind};
    use fullmag_session::{FmsArtifactStatus, FmsTaskLifecycle};

    #[derive(Clone)]
    struct Candidate {
        order: usize,
        task: fullmag_session::FmsTaskCatalogEntry,
        step_id: String,
        output: fullmag_session::FmsStudyOutputManifestEntry,
    }

    let result = (|| -> anyhow::Result<_> {
        if run.run_id != context.run_id || catalog.run_id != context.run_id {
            bail!("modal projection catalog belongs to another run");
        }
        let task_order = accepted
            .lowered
            .steps
            .iter()
            .enumerate()
            .map(|(order, step)| {
                fullmag_session::task_id_for_study_step(&context.run_id, &step.step_id)
                    .map(|task_id| (task_id, (order, step)))
            })
            .collect::<Result<std::collections::BTreeMap<_, _>, _>>()?;
        let mut candidates = Vec::new();
        for task in run
            .tasks
            .iter()
            .filter(|task| task.lifecycle == FmsTaskLifecycle::Succeeded)
        {
            let Some((order, step)) = task_order.get(&task.task_id).copied() else {
                continue;
            };
            if !matches!(
                &step.kind,
                StudyStepKind::Primitive {
                    stage_kind: StudyPrimitiveStageKind::Eigenmodes
                }
            ) {
                continue;
            }
            if step.outputs.as_slice()
                != [fullmag_authoring::StudyOutputPort {
                    port_id: fullmag_application::MODAL_EIGEN_OUTPUT_PORT.into(),
                    data_kind: StudyPortDataKind::Artifact,
                }]
            {
                bail!("accepted eigenmodes stage does not declare its exact modal artifact output");
            }
            let (attempt_id, epoch) = task
                .attempt_id
                .as_deref()
                .zip(task.ownership_epoch)
                .context("succeeded modal task has no attempt identity")?;
            let mut manifests = catalog.entries.iter().filter(|entry| {
                entry.artifact_type == "study_output_manifest"
                    && entry.task_id == task.task_id
                    && entry.attempt_id == attempt_id
                    && entry.ownership_epoch == epoch
                    && entry.status == FmsArtifactStatus::Published
                    && task.artifact_ids.contains(&entry.artifact_id)
            });
            let manifest_entry = manifests
                .next()
                .context("succeeded modal task has no exact output manifest")?;
            if manifests.next().is_some() {
                bail!("succeeded modal task has multiple output manifests");
            }
            let manifest_ref = manifest_entry
                .object_ref
                .as_deref()
                .filter(|reference| *reference == manifest_entry.content_sha256)
                .context("modal output manifest has no exact CAS pin")?;
            let manifest_bytes = store
                .cas()
                .get_bounded(manifest_ref, fullmag_session::MAX_TERMINAL_CATALOG_METADATA_BYTES)?
                .context("modal output manifest is absent from CAS")?;
            let manifest = fullmag_runtime_control::read_study_output_manifest_projection(
                &manifest_bytes,
            )?;
            if manifest.run_id != context.run_id
                || manifest.task_id != task.task_id
                || manifest.step_id != step.step_id
                || manifest.attempt_id != attempt_id
                || manifest.ownership_epoch != epoch
                || manifest.outputs.len() != 1
            {
                bail!("modal output manifest differs from the exact accepted task identity");
            }
            let output = manifest.outputs.into_iter().next().unwrap();
            if output.port_id != fullmag_application::MODAL_EIGEN_OUTPUT_PORT
                || output.case_id != "default"
                || output.data_kind != "artifact"
                || output.codec_id != fullmag_application::MODAL_EIGEN_BUNDLE_CODEC_ID
                || output.codec_version != fullmag_application::MODAL_EIGEN_BUNDLE_CODEC_VERSION
                || output.object_ref != output.content_sha256
                || !task.artifact_ids.contains(&output.artifact_id)
            {
                bail!("modal output manifest has another port, case, or codec");
            }
            let mut pins = catalog.entries.iter().filter(|entry| {
                entry.artifact_type == "artifact"
                    && entry.artifact_id == output.artifact_id
                    && entry.task_id == task.task_id
                    && entry.attempt_id == attempt_id
                    && entry.ownership_epoch == epoch
                    && entry.status == FmsArtifactStatus::Published
                    && task.artifact_ids.contains(&entry.artifact_id)
                    && entry.object_ref.as_deref() == Some(output.object_ref.as_str())
                    && entry.content_sha256 == output.content_sha256
                    && entry.study_output.as_ref().is_some_and(|study_output| {
                        study_output.step_id == step.step_id
                            && study_output.port_id == fullmag_application::MODAL_EIGEN_OUTPUT_PORT
                            && study_output.case_id == "default"
                    })
            });
            if pins.next().is_none() || pins.next().is_some() {
                bail!("modal bundle is not pinned by one exact artifact catalog lineage");
            }
            candidates.push(Candidate {
                order,
                task: task.clone(),
                step_id: step.step_id.clone(),
                output,
            });
        }
        if candidates.is_empty() {
            return Ok(None);
        }
        let latest_order = candidates
            .iter()
            .map(|candidate| candidate.order)
            .max()
            .context("modal candidate list unexpectedly became empty")?;
        let mut latest = candidates
            .into_iter()
            .filter(|candidate| candidate.order == latest_order);
        let candidate = latest.next().context("modal candidate disappeared")?;
        if latest.next().is_some() {
            bail!("multiple modal outputs have the same accepted task order");
        }
        let attempt_id = candidate
            .task
            .attempt_id
            .as_deref()
            .context("modal output attempt identity missing")?;
        let epoch = candidate
            .task
            .ownership_epoch
            .context("modal output epoch missing")?;
        let leased_memory = candidate
            .task
            .coordinator_genesis
            .as_ref()
            .and_then(|genesis| {
                genesis.checkpoint["claim"]["lease"]["budget"]["memory_bytes"].as_u64()
            });
        let effective_memory_reserve = match (leased_memory, memory_reserve) {
            (Some(leased), Some(requested)) => Some(leased.max(requested)),
            (Some(leased), None) => Some(leased),
            (None, Some(requested)) => Some(requested),
            (None, None) => None,
        };
        let maximum = effective_memory_reserve
            .map(|bytes| bytes / 8)
            .unwrap_or(fullmag_application::MODAL_EIGEN_BUNDLE_MAX_BYTES as u64)
            .min(fullmag_application::MODAL_EIGEN_BUNDLE_MAX_BYTES as u64);
        if maximum == 0 {
            bail!("modal result exceeds the admitted projection memory reserve");
        }
        let bundle_bytes = store
            .cas()
            .get_bounded(&candidate.output.object_ref, maximum)?
            .context("modal bundle is absent from CAS")?;
        if fullmag_session::hex_sha256(&bundle_bytes) != candidate.output.object_ref {
            bail!("modal bundle CAS bytes differ from their exact digest");
        }
        let bundle = fullmag_application::decode_modal_eigen_bundle(
            &bundle_bytes,
            usize::try_from(maximum).unwrap_or(usize::MAX),
        )?;
        if bundle.run_id != context.run_id || bundle.stage_id != candidate.step_id {
            bail!("modal generation belongs to another accepted run or stage");
        }
        let runtime_id = format!("runtime:modal:{attempt_id}:epoch-{epoch}");
        let modal_manifest: Value = serde_json::from_slice(
            bundle
                .payloads
                .get(MODAL_FREQUENCY_DOMAIN_MANIFEST_PATH)
                .context("modal bundle has no frequency-domain manifest")?,
        )?;
        if modal_manifest["session_id"].as_str() != Some(context.session_id.as_str())
            || modal_manifest["run_id"].as_str() != Some(context.run_id.as_str())
            || modal_manifest["stage_id"].as_str() != Some(candidate.step_id.as_str())
            || modal_manifest["stage_kind"].as_str() != Some("eigenmodes")
            || modal_manifest["study_product"].as_str() != Some("modal_eigen")
            || modal_manifest["scope_id"].as_str() != Some("scope:modal-eigen")
            || modal_manifest["runtime_id"].as_str() != Some(runtime_id.as_str())
            || modal_manifest["requested_execution"]["backend"].as_str() != Some("fem")
            || !matches!(
                modal_manifest["requested_execution"]["device"].as_str(),
                Some("cpu" | "gpu" | "auto")
            )
            || modal_manifest["requested_execution"]["precision"].as_str() != Some("double")
            || modal_manifest["requested_execution"]["operator"].as_str()
                != Some("full_2x2")
            || modal_manifest["requested_execution"]["execution_mode"].as_str()
                != Some("strict")
            || (!bundle.payloads.contains_key("eigen/dispersion.csv")
                && !bundle.payloads.contains_key("eigen/spectrum.v2.json"))
        {
            bail!("modal generation manifest is not bound to the exact passive FEM worker contract");
        }
        let attempt_root = crate::accepted_study_worker::existing_private_attempt_output_dir_for_identity(
            store,
            &context.run_id,
            &candidate.task.task_id,
            attempt_id,
            epoch,
        )?;
        let analysis_root = attempt_root.join("analysis");
        let capture = fullmag_runner::artifact_generation::capture(&analysis_root)?
            .context("succeeded modal attempt has no restored immutable generation")?;
        let expected: fullmag_runner::artifact_generation::GenerationCommit =
            serde_json::from_slice(&bundle.commit_bytes)?;
        let stage_id = candidate.step_id;
        let expected_owner = fullmag_runner::artifact_generation::PublicationOwner {
            run_id: context.run_id.clone(),
            stage_id: stage_id.clone(),
            stage_kind: "eigenmodes".into(),
        };
        if !capture.is_immutable()
            || capture.commit != expected
            || capture.commit.generation_id != bundle.generation_id
            || capture.commit.content.producer.as_ref() != Some(&expected_owner)
        {
            bail!("restored modal generation differs from its exact accepted CAS owner");
        }
        capture.ensure_current(&analysis_root)?;
        Ok(Some(CompletedModalEigenProjection {
            source: crate::modal_artifact_source::ModalArtifactSource::local_directory(
                analysis_root,
                Some(capture),
            ),
            step_id: stage_id,
            is_recovered: false,
            recovery_solution_set_id: None,
        }))
    })();
    result.map_err(|error| {
        ApiError::conflict(format!("invalid accepted FEM modal generation: {error:#}"))
    })
}

fn completed_frequency_response_root(
    store: &fullmag_session::SessionStore,
    context: &ProjectionContext,
    run: &fullmag_session::FmsRunCatalog,
    catalog: &fullmag_session::FmsArtifactCatalog,
    memory_reserve: Option<u64>,
) -> Result<Option<std::path::PathBuf>, ApiError> {
    let result = (|| -> anyhow::Result<_> {
        use anyhow::{bail, Context};
        use fullmag_session::{FmsArtifactStatus, FmsTaskLifecycle};
        let mut root = None;
        for task in run.tasks.iter().filter(|task| task.lifecycle == FmsTaskLifecycle::Succeeded) {
            let Some((attempt_id, epoch)) = task.attempt_id.as_deref().zip(task.ownership_epoch) else {
                continue;
            };
            for entry in &catalog.entries {
                let Some(output) = &entry.study_output else { continue; };
                if output.port_id != "response" || entry.status != FmsArtifactStatus::Published
                    || entry.task_id != task.task_id || entry.attempt_id != attempt_id
                    || entry.ownership_epoch != epoch || !task.artifact_ids.contains(&entry.artifact_id)
                { continue; }
                if root.is_some() { bail!("multiple accepted response index owners"); }
                let hash = entry.object_ref.as_deref().filter(|hash| *hash == entry.content_sha256)
                    .context("response index has no exact CAS pin")?;
                let bytes = store.cas().get_bounded(hash, fullmag_application::FREQUENCY_RESPONSE_BUNDLE_MAX_BYTES as u64)?
                    .context("response index is absent from CAS")?;
                let bundle = fullmag_application::decode_frequency_response_index_bundle(
                    &bytes, fullmag_application::FREQUENCY_RESPONSE_BUNDLE_MAX_BYTES,
                )?;
                let owner = &bundle.manifest().identity;
                if owner.session_id != context.session_id || owner.run_id != run.run_id
                    || owner.task_id != task.task_id || owner.stage_id != output.step_id
                    || owner.attempt_id != attempt_id || owner.ownership_epoch != epoch
                    || owner.case_id != output.case_id
                { bail!("response index identifies a different accepted attempt"); }
                let expected: fullmag_runner::artifact_generation::GenerationCommit =
                    serde_json::from_value(bundle.manifest().native_metadata.get("generation")
                        .cloned().context("response index generation missing")?)?;
                let path = crate::accepted_study_worker::frequency_response_lifecycle::published_root(
                    store, &run.run_id, task,
                )?;
                let expected_owner = fullmag_runner::artifact_generation::PublicationOwner {
                    run_id: run.run_id.clone(), stage_id: output.step_id.clone(), stage_kind: "frequency_response".into(),
                };
                if expected.content.producer.as_ref() != Some(&expected_owner)
                    || expected.content.schema_version != fullmag_session::frequency_domain_artifact_generation::IMMUTABLE_SCHEMA
                    || fullmag_session::frequency_domain_artifact_generation::generation_id(&expected.content)? != expected.generation_id
                { bail!("response index has a different generation owner"); }
                if let Some(capture) = fullmag_runner::artifact_generation::capture(&path)? {
                    if capture.commit != expected { bail!("published response generation differs from CAS"); }
                } else {
                    let leased_memory = task.coordinator_genesis.as_ref().and_then(|genesis| {
                        genesis.checkpoint["claim"]["lease"]["budget"]["memory_bytes"].as_u64()
                    });
                    let effective_memory_reserve = match (leased_memory, memory_reserve) {
                        (Some(leased), Some(requested)) => Some(leased.max(requested)),
                        (Some(leased), None) => Some(leased),
                        (None, Some(requested)) => Some(requested),
                        (None, None) => None,
                    };
                    restore_completed_frequency_response_root(
                        store,
                        task,
                        catalog,
                        &bundle,
                        &expected,
                        &path,
                        effective_memory_reserve
                            .context("response restoration has no admitted RAM reserve")?,
                    )?;
                }
                root = Some(path);
            }
        }
        Ok(root)
    })();
    result.map_err(|error| ApiError::conflict(format!("invalid accepted frequency response: {error:#}")))
}

fn restore_completed_frequency_response_root(
    store: &fullmag_session::SessionStore,
    task: &fullmag_session::FmsTaskCatalogEntry,
    catalog: &fullmag_session::FmsArtifactCatalog,
    index: &fullmag_application::FrequencyResponseBundle,
    generation: &fullmag_runner::artifact_generation::GenerationCommit,
    destination: &std::path::Path,
    memory_reserve: u64,
) -> anyhow::Result<()> {
    use anyhow::{bail, Context};
    use fullmag_application::FREQUENCY_RESPONSE_BUNDLE_MAX_BYTES as MAX_BUNDLE;
    let maximum = memory_reserve / 8;
    let member_bytes = generation.content.members.values()
        .try_fold(0_u64, |total, member| total.checked_add(member.byte_length))
        .context("response restoration byte count overflow")?;
    if member_bytes > maximum || index.byte_length() as u64 > maximum {
        bail!("response restoration requires more than its admitted RAM reserve");
    }
    let owner = &index.manifest().identity;
    let mut files = std::collections::BTreeMap::new();
    let mut retain = |bundle: &fullmag_application::FrequencyResponseBundle| -> anyhow::Result<()> {
        for (path, bytes) in bundle.payloads() {
            let expected = generation.content.members.get(path).context("unexpected response member")?;
            if expected.byte_length != bytes.len() as u64
                || expected.sha256 != fullmag_session::frequency_domain_artifact_generation::digest(bytes)
                || files.insert(path.clone(), bytes.clone()).is_some()
            { bail!("response member differs from the pinned generation"); }
        }
        Ok(())
    };
    retain(index)?;
    let mut framed_bytes = index.byte_length() as u64;
    for point in &index.manifest().points {
        let mut entries = catalog.entries.iter().filter(|entry| {
            entry.task_id == owner.task_id && entry.attempt_id == owner.attempt_id
                && entry.ownership_epoch == owner.ownership_epoch
                && entry.status == fullmag_session::FmsArtifactStatus::Published
                && task.artifact_ids.contains(&entry.artifact_id)
                && entry.study_output.as_ref().is_some_and(|output| output.port_id == point.port_id
                    && output.step_id == owner.stage_id && output.case_id == owner.case_id)
        });
        let entry = entries.next().context("frequency point is missing from the accepted catalog")?;
        if entries.next().is_some() || entry.object_ref.as_deref() != Some(point.bundle_sha256.as_str())
            || entry.content_sha256 != point.bundle_sha256
        { bail!("frequency point does not have one exact CAS pin"); }
        let bytes = store.cas().get_bounded(&point.bundle_sha256, (MAX_BUNDLE as u64).min(maximum.saturating_sub(framed_bytes)))?
            .context("frequency point is absent from CAS")?;
        let bundle = fullmag_application::decode_frequency_response_point_bundle(&bytes, MAX_BUNDLE)?;
        let record = bundle.manifest().point.as_ref().context("frequency point metadata missing")?;
        if &bundle.manifest().identity != owner || bundle.manifest().frequency_count != index.manifest().frequency_count
            || record.index != point.index || record.port_id != point.port_id
            || record.frequency_hz.to_bits() != point.frequency_hz.to_bits()
        { bail!("frequency point differs from its accepted index"); }
        framed_bytes = framed_bytes.checked_add(bytes.len() as u64).context("response frame length overflow")?;
        retain(&bundle)?;
    }
    if files.len() != generation.content.members.len() {
        bail!("response restoration closure is incomplete");
    }
    let actual = fullmag_runner::artifact_generation::publish_immutable(
        destination, generation.content.producer.clone(), files,
    )?;
    if &actual != generation { bail!("restored response generation changed identity"); }
    Ok(())
}

fn load_verified_outputs(
    store: &fullmag_session::SessionStore,
    run_catalog: &fullmag_session::FmsRunCatalog,
    artifact_catalog: &fullmag_session::FmsArtifactCatalog,
    task_order: &std::collections::BTreeMap<String, usize>,
) -> Result<Vec<VerifiedOutput>, ApiError> {
    let mut outputs = Vec::new();
    for task in &run_catalog.tasks {
        if task.lifecycle != fullmag_session::FmsTaskLifecycle::Succeeded {
            continue;
        }
        let (Some(attempt_id), Some(ownership_epoch)) =
            (task.attempt_id.as_deref(), task.ownership_epoch)
        else {
            return Err(ApiError::conflict(
                "succeeded accepted task has no attempt/ownership identity",
            ));
        };
        let task_order = task_order.get(&task.task_id).copied().ok_or_else(|| {
            ApiError::conflict(
                "accepted task is not present in the canonical Study execution order",
            )
        })?;
        let mut manifests = artifact_catalog.entries.iter().filter(|entry| {
            entry.artifact_type == "study_output_manifest"
                && entry.task_id == task.task_id
                && entry.attempt_id == attempt_id
                && entry.ownership_epoch == ownership_epoch
                && entry.status == fullmag_session::FmsArtifactStatus::Published
                && task.artifact_ids.contains(&entry.artifact_id)
        });
        let Some(manifest_entry) = manifests.next() else {
            return Err(ApiError::conflict(
                "succeeded accepted task has no published output manifest",
            ));
        };
        if manifests.next().is_some() {
            return Err(ApiError::conflict(
                "accepted task has multiple published output manifests",
            ));
        }
        let manifest_ref = manifest_entry
            .object_ref
            .as_deref()
            .filter(|object_ref| *object_ref == manifest_entry.content_sha256)
            .ok_or_else(|| ApiError::conflict("accepted output manifest digest is not pinned"))?;
        let manifest_bytes = store
            .cas()
            .get(manifest_ref)
            .map_err(|error| ApiError::internal(format!("read accepted output manifest: {error}")))?
            .ok_or_else(|| ApiError::conflict("accepted output manifest is missing from CAS"))?;
        let manifest = fullmag_runtime_control::read_study_output_manifest_projection(&manifest_bytes)
            .map_err(|error| ApiError::conflict(format!("accepted output manifest is invalid: {error}")))?;
        if manifest.run_id != run_catalog.run_id
            || manifest.task_id != task.task_id
            || manifest.attempt_id != attempt_id
            || manifest.ownership_epoch != ownership_epoch
        {
            return Err(ApiError::conflict(
                "accepted output manifest ownership identity mismatch",
            ));
        }
        let step_id = manifest.step_id.clone();
        let accepted_state_ref = manifest.accepted_state_ref.clone();
        for output in manifest.outputs {
            let artifact = artifact_catalog
                .entries
                .iter()
                .find(|entry| {
                    entry.artifact_id == output.artifact_id
                        && entry.task_id == task.task_id
                        && entry.attempt_id == attempt_id
                        && entry.ownership_epoch == ownership_epoch
                        && entry.status == fullmag_session::FmsArtifactStatus::Published
                        && entry.object_ref.as_deref() == Some(output.object_ref.as_str())
                        && entry.content_sha256 == output.content_sha256
                        && entry.study_output.as_ref().is_some_and(|study_output| {
                            study_output.step_id == manifest.step_id
                                && study_output.port_id == output.port_id
                                && study_output.case_id == output.case_id
                        })
                })
                .ok_or_else(|| {
                    ApiError::conflict("accepted output is not pinned by the artifact catalog")
                })?;
            let object_ref = artifact
                .object_ref
                .clone()
                .ok_or_else(|| ApiError::conflict("accepted output has no CAS reference"))?;
            if matches!(output.codec_id.as_str(),
                fullmag_application::FREQUENCY_RESPONSE_INDEX_CODEC_ID
                    | fullmag_application::FREQUENCY_RESPONSE_POINT_CODEC_ID
                    | fullmag_application::MODAL_EIGEN_BUNDLE_CODEC_ID
                    | fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_ID
                    | fullmag_application::FEM_RELAX_STAGE_HANDOFF_CODEC_ID)
            {
                // Frequency-domain results have verified attempt roots. The
                // Relax handoff is an input to the modal worker. Neither contributes
                // scalar or magnetization state to this projection.
                continue;
            }
            let bytes = store
                .cas()
                .get(&object_ref)
                .map_err(|error| ApiError::internal(format!("read accepted output CAS: {error}")))?
                .ok_or_else(|| ApiError::conflict("accepted output CAS object is missing"))?;
            let decoded = fullmag_application::decode_study_artifact(
                &fullmag_application::ResolvedStudyArtifact {
                    artifact_id: output.artifact_id.clone(),
                    object_ref: object_ref.clone(),
                    data_kind: output.data_kind.clone(),
                    codec_id: output.codec_id.clone(),
                    codec_version: output.codec_version.clone(),
                },
                &bytes,
            )
            .map_err(|error| {
                ApiError::conflict(format!("accepted output decode failed: {error}"))
            })?;
            outputs.push(VerifiedOutput {
                task_id: task.task_id.clone(),
                attempt_id: attempt_id.to_owned(),
                ownership_epoch,
                task_order,
                step_id: step_id.clone(),
                case_id: output.case_id,
                object_ref,
                data_kind: output.data_kind,
                accepted_state_ref: accepted_state_ref.clone(),
                decoded,
                completion: None,
            });
        }
    }
    for output in &mut outputs {
        let fullmag_application::DecodedStudyArtifact::MagnetizationState(final_state) =
            &output.decoded else { continue; };
        output.completion = terminal_completion_from_pinned_artifact(
            store, run_catalog, artifact_catalog, &task_order, output, final_state);
    }
    Ok(outputs)
}

fn terminal_stats_from_pinned_artifact(
    store: &fullmag_session::SessionStore,
    run_catalog: &fullmag_session::FmsRunCatalog,
    artifact_catalog: &fullmag_session::FmsArtifactCatalog,
    task_order: &std::collections::BTreeMap<String, usize>,
    output: &VerifiedOutput,
    final_state: &fullmag_application::MagnetizationStateArtifact,
) -> Option<(fullmag_runner::StepStats, crate::types::AcceptedLiveScalarIdentity)> {
    let accepted_state_ref = output.accepted_state_ref.as_ref()?;
    let task = run_catalog.tasks.iter().find(|task| {
        task.lifecycle == fullmag_session::FmsTaskLifecycle::Succeeded
            && task_order.get(&task.task_id) == Some(&output.task_order)
    })?;
    let attempt_id = task.attempt_id.as_deref()?;
    let ownership_epoch = task.ownership_epoch?;
    if accepted_state_ref.id.run_id != run_catalog.run_id
        || accepted_state_ref.id.stage_id.as_deref() != Some(output.step_id.as_str())
        || accepted_state_ref.generation.runtime_epoch != ownership_epoch
        || accepted_state_ref.id.accepted_step != final_state.step
    {
        tracing::warn!(task_id = %task.task_id,
            "terminal scalar artifact source does not match the final accepted state identity");
        return None;
    }
    let mut matches = artifact_catalog.entries.iter().filter(|entry| {
        task.artifact_ids.contains(&entry.artifact_id)
            && entry.task_id == task.task_id
            && entry.attempt_id == attempt_id
            && entry.ownership_epoch == ownership_epoch
            && entry.artifact_type == crate::accepted_field_materialization_worker::TERMINAL_SCALAR_ARTIFACT_TYPE
            && entry.status == fullmag_session::FmsArtifactStatus::Published
    });
    let Some(entry) = matches.next() else { return None; };
    if matches.next().is_some() {
        tracing::warn!(task_id = %task.task_id,
            "terminal scalar artifact pin is ambiguous; scalar row remains unknown");
        return None;
    }
    let stats = match crate::accepted_field_materialization_worker::read_terminal_scalar_stats(store, entry) {
        Ok(record) => record,
        Err(error) => {
            tracing::warn!(task_id = %task.task_id, error = %error,
                "terminal scalar artifact is invalid; scalar row remains unknown");
            return None;
        }
    };
    if stats.source != *accepted_state_ref
        || stats.source.id.run_id != run_catalog.run_id
        || stats.source.id.stage_id.as_deref() != Some(output.step_id.as_str())
        || stats.source.generation.runtime_epoch != ownership_epoch
        || stats.state_object_ref != output.object_ref
        || stats.run_id != run_catalog.run_id
        || stats.task_id != task.task_id
        || stats.step_id != output.step_id
        || stats.attempt_id != attempt_id
        || stats.ownership_epoch != ownership_epoch
        || stats.stats.step != final_state.step
        || stats.stats.time.to_bits() != final_state.time_s.to_bits()
        || stats.stats.dt.to_bits() != final_state.solver_dt_s.to_bits()
        || crate::accepted_field_materialization_worker::validate_scalar_row_stats(&stats.stats).is_err()
    {
        tracing::warn!(task_id = %task.task_id,
            "terminal scalar artifact does not match the pinned final state; scalar row remains unknown");
        return None;
    }
    Some((stats.stats, crate::types::AcceptedLiveScalarIdentity {
        run_id: run_catalog.run_id.clone(),
        task_id: task.task_id.clone(),
        step_id: output.step_id.clone(),
        case_id: output.case_id.clone(),
        attempt_id: attempt_id.into(),
        ownership_epoch,
    }))
}

fn terminal_completion_from_pinned_artifact(
    store: &fullmag_session::SessionStore,
    run_catalog: &fullmag_session::FmsRunCatalog,
    artifact_catalog: &fullmag_session::FmsArtifactCatalog,
    task_order: &std::collections::BTreeMap<String, usize>,
    output: &VerifiedOutput,
    final_state: &fullmag_application::MagnetizationStateArtifact,
) -> Option<fullmag_ir::StageCompletionIR> {
    if artifact_catalog.run_id != run_catalog.run_id {
        return None;
    }
    let task = run_catalog.tasks.iter().find(|task| {
        task.lifecycle == fullmag_session::FmsTaskLifecycle::Succeeded
            && task_order.get(&task.task_id) == Some(&output.task_order)
    })?;
    let record = crate::accepted_field_materialization_worker::terminal_completion_for_final_state(
        store,
        artifact_catalog,
        task,
        &output.step_id,
        output.accepted_state_ref.as_ref()?,
        &output.object_ref,
    )?;
    if record.clock.accepted_step != final_state.step
        || record.clock.time_seconds.to_bits() != final_state.time_s.to_bits()
        || record.solver_dt_s.to_bits() != final_state.solver_dt_s.to_bits()
    {
        tracing::warn!(task_id = %task.task_id, "terminal completion clock differs from decoded final state");
        return None;
    }
    Some(record.completion)
}

#[derive(Debug, Clone)]
struct PreparedProjectionDomain {
    preparation_id: String,
    execution_plan: Arc<fullmag_ir::ExecutionPlanIR>,
    plan_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FemProjectionDomainIdentity {
    backend: &'static str,
    fe_order: u32,
    node_count: usize,
    topology_fingerprint: String,
}

/// Ensure that the state output is preceded by the exact preparation receipt
/// for its accepted Study step.  The existing preparation bridge owns receipt,
/// plan, native mesh, and current-session publication; this projector only
/// selects the step and verifies the decoded output against that pinned plan.
async fn ensure_stage_preparation(
    state: &Arc<AppState>,
    context: &ProjectionContext,
    projection: &DurableProjection,
) -> Result<Option<PreparedProjectionDomain>, ApiError> {
    let Some(output) = projection.latest_state.as_ref() else {
        return Ok(None);
    };
    let fullmag_application::DecodedStudyArtifact::MagnetizationState(state_output) =
        &output.decoded
    else {
        return Ok(None);
    };
    let prepared = ensure_stage_preparation_for_step(
        state,
        context,
        ProjectionStageSource::Output(output, projection.artifact_catalog_revision),
    )
    .await?;
    validate_accepted_state_domain(
        state_output,
        &prepared.execution_plan,
        &prepared.plan_fingerprint,
        context.run_id.as_str(),
        output.step_id.as_str(),
        output.accepted_state_ref.as_ref(),
    ).map_err(rejected_output_layout)?;
    Ok(Some(prepared))
}

#[derive(Clone, Copy)]
enum ProjectionStageSource<'a> {
    Live(&'a crate::accepted_study_worker::AcceptedLiveObservationHeader),
    Output(&'a VerifiedOutput, Option<u64>),
}

fn workspace_matches_projection_attempt(
    workspace: &Value,
    task_id: &str,
    attempt_id: &str,
    ownership_epoch: u64,
) -> bool {
    workspace.get("accepted_task_id").and_then(Value::as_str) == Some(task_id)
        && workspace.get("accepted_attempt_id").and_then(Value::as_str) == Some(attempt_id)
        && workspace.get("accepted_ownership_epoch").and_then(Value::as_u64) == Some(ownership_epoch)
}

async fn ensure_stage_preparation_for_step(
    state: &Arc<AppState>,
    context: &ProjectionContext,
    source: ProjectionStageSource<'_>,
) -> Result<PreparedProjectionDomain, ApiError> {
    let (step_id, accepted_state_ref) = match source {
        ProjectionStageSource::Live(header) => (header.step_id.as_str(), None),
        ProjectionStageSource::Output(output, _) =>
            (output.step_id.as_str(), output.accepted_state_ref.as_ref()),
    };
    let (existing, terminal_restore) = {
        let current = state.current_live_state.read().await;
        let terminal_restore = context.allow_api_instance_rebind && current.as_ref()
            .and_then(|snapshot| snapshot.run.as_ref())
            .is_some_and(|run| matches!(run.status.as_str(), "completed" | "failed" | "cancelled"));
        let existing = current.as_ref().and_then(|snapshot| {
            let workspace = snapshot.mesh_workspace.as_ref()?;
            if workspace.get("accepted_run_id").and_then(Value::as_str)
                != Some(context.run_id.as_str())
                || workspace.get("accepted_step_id").and_then(Value::as_str)
                    != Some(step_id)
            {
                return None;
            }
            if let ProjectionStageSource::Live(header) = source {
                if !workspace_matches_projection_attempt(
                    workspace, &header.task_id, &header.attempt_id, header.ownership_epoch,
                ) || snapshot.latest_fields.get("m").is_none() {
                    return None;
                }
            }
            if let ProjectionStageSource::Output(output, _) = source {
                if !workspace_matches_projection_attempt(
                    workspace, &output.task_id, &output.attempt_id, output.ownership_epoch,
                ) {
                    return None;
                }
            }
            let preparation_id = workspace.get("preparation_id").and_then(Value::as_str)?;
            let plan_fingerprint = workspace.get("plan_fingerprint").and_then(Value::as_str)?;
            if !accepted_state_ref_matches_plan(accepted_state_ref, context.run_id.as_str(), step_id, plan_fingerprint) {
                return None;
            }
            let execution_plan = snapshot.metadata.as_ref()?.execution_plan()?;
            Some(PreparedProjectionDomain {
                preparation_id: preparation_id.to_owned(),
                execution_plan,
                plan_fingerprint: plan_fingerprint.to_owned(),
            })
        });
        (existing, terminal_restore)
    };

    let prepared = if let Some(existing) = existing {
        let live_attempt = match source {
            ProjectionStageSource::Live(header) => Some((
                header.task_id.clone(), header.attempt_id.clone(), header.ownership_epoch,
            )),
            ProjectionStageSource::Output(_, _) => None,
        };
        reread_durable_stage_preparation(state, context, step_id, &existing, live_attempt).await?;
        existing
    } else {
        let live_context = crate::types::CurrentLiveRequestContext {
            session_id: context.session_id.clone(),
            run_id: Some(context.run_id.clone()),
            session_epoch: context.session_epoch,
            request_scope_epoch: format!("{}:{}", context.api_instance_id, context.session_epoch),
        };
        let published = match source {
            ProjectionStageSource::Live(header) => {
                crate::live_scene_preparation::publish_accepted_task_preparation_for_observation(
                    state, &live_context, header,
                ).await?
            }
            ProjectionStageSource::Output(output, revision) => {
                let identity = crate::live_scene_preparation::AcceptedStageOutputIdentity {
                    run_id: context.run_id.clone(),
                    task_id: output.task_id.clone(),
                    step_id: output.step_id.clone(),
                    case_id: output.case_id.clone(),
                    attempt_id: output.attempt_id.clone(),
                    ownership_epoch: output.ownership_epoch,
                    object_ref: output.object_ref.clone(),
                    data_kind: output.data_kind.clone(),
                    plan_fingerprint: accepted_state_ref.map(|reference| reference.id.domain_digest.clone()),
                };
                let artifact_revision = revision.ok_or_else(|| {
                    ApiError::conflict("accepted output requires an artifact catalog revision")
                })?;
                let fullmag_application::DecodedStudyArtifact::MagnetizationState(field) = &output.decoded
                else { return Err(domain_mismatch("expected a decoded magnetization artifact")); };
                let install = |snapshot: &mut SessionStateResponse,
                               domain: &crate::live_scene_preparation::LiveScenePreparationReadModel| {
                    validate_accepted_state_domain(
                        field, &domain.execution_plan, &domain.plan_fingerprint, &context.run_id,
                        &output.step_id, output.accepted_state_ref.as_ref(),
                    ).map_err(rejected_output_layout)?;
                    install_verified_output_m(snapshot, context, output, field, artifact_revision)
                };
                if terminal_restore {
                    crate::live_scene_preparation::restore_terminal_task_domain_for_output(
                        state, &live_context, identity, install,
                    ).await?
                } else {
                    crate::live_scene_preparation::publish_accepted_task_domain_for_output(
                        state, &live_context, identity, install,
                    ).await?
                }
            }
        };
        PreparedProjectionDomain {
            preparation_id: published.read_model.preparation_id,
            execution_plan: Arc::new(published.read_model.execution_plan),
            plan_fingerprint: published.read_model.plan_fingerprint,
        }
    };
    Ok(prepared)
}

/// Re-read the durable stage and its exact task receipt before trusting an
/// in-memory mesh workspace. A matching JSON snapshot is only a cache; it
/// cannot authorize output after deletion, corruption, or stage substitution.
async fn reread_durable_stage_preparation(
    state: &Arc<AppState>,
    context: &ProjectionContext,
    step_id: &str,
    domain: &PreparedProjectionDomain,
    live_attempt: Option<(String, String, u64)>,
) -> Result<(), ApiError> {
    let store_root = state.submit_store_root.clone().ok_or_else(|| {
        ApiError::with_status_and_code(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "accepted_projection_store_unavailable",
            "accepted projection requires the configured durable run store",
        )
    })?;
    let run_id = context.run_id.clone();
    let step_id = step_id.to_owned();
    let expected_preparation_id = domain.preparation_id.clone();
    let expected_plan_fingerprint = domain.plan_fingerprint.clone();
    tokio::task::spawn_blocking(move || {
        let store = fullmag_session::SessionStore::open_existing(&store_root).map_err(|error| {
            cached_domain_read_error(
                error,
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "accepted_projection_store_unavailable",
                "failed to open accepted projection store",
            )
        })?;
        if let Some((task_id, attempt_id, epoch)) = live_attempt {
            let catalog = store.read_run_catalog(&run_id).map_err(|error| {
                cached_domain_read_error(error, axum::http::StatusCode::CONFLICT,
                    "accepted_projection_run_catalog_invalid", "accepted run catalog read failed")
            })?.ok_or_else(|| ApiError::conflict("accepted run catalog is missing"))?;
            let active = catalog.tasks.iter().any(|task| {
                task.task_id == task_id && task.attempt_id.as_deref() == Some(attempt_id.as_str())
                    && task.ownership_epoch == Some(epoch)
                    && matches!(task.lifecycle, fullmag_session::FmsTaskLifecycle::Running
                        | fullmag_session::FmsTaskLifecycle::Stopping
                        | fullmag_session::FmsTaskLifecycle::Preparing)
            });
            if !active {
                return Err(ApiError::conflict_with_code(
                    "accepted_preparation_current_state_changed",
                    "the observed attempt changed during stage preparation",
                ));
            }
        }
        let stage = store
            .read_accepted_stage_preparation_receipt(&run_id, &step_id)
            .map_err(|error| {
                cached_domain_read_error(
                    error,
                    axum::http::StatusCode::CONFLICT,
                    "accepted_projection_stage_receipt_invalid",
                    "accepted stage preparation receipt read failed",
                )
            })?;
        let Some(stage) = stage else {
            return Err(ApiError::conflict_with_code(
                "accepted_projection_stage_receipt_missing",
                "accepted projection has no durable stage preparation receipt",
            ));
        };
        let task_id = fullmag_session::task_id_for_study_step(&run_id, &step_id)
            .map_err(|error| {
                ApiError::conflict(format!("accepted projection step identity is invalid: {error}"))
            })?;
        let task = store
            .read_task_preparation_receipt(&run_id, &task_id)
            .map_err(|error| {
                cached_domain_read_error(
                    error,
                    axum::http::StatusCode::CONFLICT,
                    "accepted_projection_task_receipt_invalid",
                    "accepted task preparation receipt read failed",
                )
            })?;
        let Some(task) = task else {
            return Err(ApiError::conflict_with_code(
                "accepted_projection_task_receipt_missing",
                "accepted projection has no durable task preparation receipt",
            ));
        };
        let expected_stage =
            fullmag_session::FmsAcceptedStagePreparationReceipt::from_task_receipt(&task)
                .map_err(|error| {
                    ApiError::conflict_with_code(
                        "accepted_projection_stage_receipt_invalid",
                        format!("accepted task preparation receipt is invalid: {error}"),
                    )
                })?;
        if !stage_receipt_matches_projection(
            Some(&stage),
            Some(&expected_stage),
            &run_id,
            &step_id,
            &expected_preparation_id,
            &expected_plan_fingerprint,
        ) {
            return Err(ApiError::conflict_with_code(
                "accepted_projection_stage_receipt_mismatch",
                "durable accepted stage does not match the live projection domain",
            ));
        }
        Ok(())
    })
    .await
    .map_err(|error| ApiError::internal(format!("accepted projection receipt task failed: {error}")))?
}

fn cached_domain_read_error(
    error: anyhow::Error,
    status: axum::http::StatusCode,
    code: &'static str,
    context: &'static str,
) -> ApiError {
    let message = format!("{context}: {error:#}");
    if fullmag_runtime_control::is_transient_store_io(&error) {
        // Only used when rereading a domain already pinned to this run and
        // stage. Retry the observation without admitting any new frame.
        ApiError::with_status_and_code(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "accepted_projection_receipt_read_deferred",
            message,
        )
    } else {
        ApiError::with_status_and_code(status, code, message)
    }
}

async fn invalidate_rejected_preparation(
    state: &Arc<AppState>,
    context: &ProjectionContext,
    error: &ApiError,
) -> Result<(), ApiError> {
    if matches!(
        error.code.as_deref(),
        Some("accepted_preparation_current_state_changed" | "accepted_preparation_pending"
            | "accepted_projection_store_pending" | "accepted_projection_receipt_read_deferred" | "accepted_projection_output_layout_invalid")
    ) {
        return Ok(());
    }
    clear_stale_magnetization(state, context).await
}

fn stage_receipt_matches_projection(
    stage: Option<&fullmag_session::FmsAcceptedStagePreparationReceipt>,
    task_stage: Option<&fullmag_session::FmsAcceptedStagePreparationReceipt>,
    run_id: &str,
    step_id: &str,
    preparation_id: &str,
    plan_fingerprint: &str,
) -> bool {
    let Some(stage) = stage else {
        return false;
    };
    let Some(task_stage) = task_stage else {
        return false;
    };
    stage.same_immutable_payload(task_stage)
        && stage.run_id == run_id
        && stage.step_id == step_id
        && stage.preparation_id == preparation_id
        && stage.plan_fingerprint == plan_fingerprint
}

fn accepted_state_ref_matches_plan(
    accepted_state_ref: Option<&fullmag_quantities::AcceptedStateRef>,
    run_id: &str,
    step_id: &str,
    plan_fingerprint: &str,
) -> bool {
    let Some(reference) = accepted_state_ref else {
        return true;
    };
    reference.id.run_id == run_id
        && reference.id.stage_id.as_deref() == Some(step_id)
        && reference.id.domain_digest == plan_fingerprint
}

fn validate_live_magnetization_domain(
    observation: &crate::accepted_study_worker::AcceptedLiveObservation,
    execution_plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<(), ApiError> {
    let reference = observation
        .header
        .magnetization
        .as_ref()
        .ok_or_else(|| domain_mismatch("accepted live field has no payload reference"))?;
    let values = observation
        .magnetization_values
        .as_ref()
        .ok_or_else(|| domain_mismatch("accepted live field payload was not read"))?;
    let (expected_backend, expected_sample_count) = match &execution_plan.backend_plan {
        fullmag_ir::BackendPlanIR::Fdm(plan)
            if matches!(observation.header.realization.as_str(), "fdm_cpu" | "fdm_gpu")
                && reference.fem_local_node_map.is_none() =>
        {
            ("fdm", plan.initial_magnetization.len())
        }
        fullmag_ir::BackendPlanIR::FdmMultilayer(plan)
            if matches!(observation.header.realization.as_str(), "fdm_cpu" | "fdm_gpu")
                && reference.fem_local_node_map.is_none() =>
        {
            let mut expected_offset = 0usize;
            for layer in &plan.layers {
                expected_offset = expected_offset
                    .checked_add(layer.initial_magnetization.len())
                    .ok_or_else(|| domain_mismatch("pinned FDM multilayer sample count overflows"))?;
            }
            ("fdm_multilayer", expected_offset)
        }
        fullmag_ir::BackendPlanIR::Fem(plan)
            if (plan.fe_order == 1
                && matches!(observation.header.realization.as_str(), "fem_cpu" | "fem_gpu"))
                || (plan.is_p2_magnetization() && observation.header.realization == "fem_cpu") =>
        {
            let map = reference
                .fem_local_node_map
                .as_ref()
                .ok_or_else(|| domain_mismatch("accepted live FEM field has no native node-map identity"))?;
            let node_count = if plan.is_p2_magnetization() {
                plan.mesh.p2_tet4_dof_count().map_err(domain_mismatch)?
            } else {
                plan.mesh.nodes.len()
            };
            if map.mesh_generation_id.is_empty()
                || map.node_count != node_count
                || !fullmag_quantities::is_canonical_sha256(&map.local_node_index_map_sha256)
            {
                return Err(domain_mismatch(
                    "accepted live FEM node-map identity does not match the pinned coefficient domain",
                ));
            }
            ("fem", node_count)
        }
        _ => {
            return Err(domain_mismatch(
                "accepted live field requires an explicitly mapped FDM or native FEM CPU/GPU lane",
            ));
        }
    };
    let expected_layout = fullmag_runner::study_magnetization_layout_for_plan(execution_plan)
        .map_err(|error| {
            domain_mismatch(format!(
                "pinned live {expected_backend} layout is unavailable: {}",
                error.message
            ))
        })?;
    let expected_fingerprint =
        fullmag_application::study_state_layout_sha256(&expected_layout).map_err(|error| {
            domain_mismatch(format!("pinned live FDM fingerprint is unavailable: {error}"))
        })?;
    if reference.layout != expected_layout
        || reference.space_fingerprint != expected_fingerprint
        || usize::try_from(reference.sample_count).ok() != Some(expected_sample_count)
        || values.len() != expected_sample_count
        || !reference.source_time_s.is_finite()
        || reference.source_time_s < 0.0
        || !reference.solver_dt_s.is_finite()
        || reference.solver_dt_s < 0.0
    {
        return Err(domain_mismatch(
            "accepted live field does not exactly match the pinned native layout and source clock",
        ));
    }
    Ok(())
}

fn rejected_output_layout(mut error: ApiError) -> ApiError {
    // The uninstalled artifact is invalid. The field already on screen still
    // belongs to its own verified frame and preparation.
    error.code = Some("accepted_projection_output_layout_invalid".into());
    error
}

pub(crate) fn validate_accepted_state_domain(
    state: &fullmag_application::MagnetizationStateArtifact,
    execution_plan: &fullmag_ir::ExecutionPlanIR,
    plan_fingerprint: &str,
    run_id: &str,
    step_id: &str,
    accepted_state_ref: Option<&fullmag_quantities::AcceptedStateRef>,
) -> Result<(), ApiError> {
    if !accepted_state_ref_matches_plan(accepted_state_ref, run_id, step_id, plan_fingerprint) {
        return Err(domain_mismatch(
            "accepted state identity does not match the pinned run, stage, and preparation receipt",
        ));
    }

    let backend = state
        .layout
        .get("backend")
        .and_then(Value::as_str)
        .ok_or_else(|| domain_mismatch("accepted state layout has no backend identity"))?;
    match (&execution_plan.backend_plan, backend) {
        (fullmag_ir::BackendPlanIR::Fdm(_), "fdm")
        | (fullmag_ir::BackendPlanIR::FdmMultilayer(_), "fdm_multilayer") => {
            validate_exact_study_layout(&state.layout, execution_plan)?;
        }
        (fullmag_ir::BackendPlanIR::Fem(plan), "fem") if plan.is_p2_magnetization() => {
            // Validate the complete edge order, topology and material mask
            // against the pinned plan before taking a display trace.
            validate_exact_study_layout(&state.layout, execution_plan)?;
        }
        (fullmag_ir::BackendPlanIR::Fem(plan), "fem") => {
            validate_fem_domain(
                &state.layout,
                &FemProjectionDomainIdentity {
                    backend: "fem",
                    fe_order: plan.fe_order,
                    node_count: plan.mesh.nodes.len(),
                    topology_fingerprint: plan.mesh.topology_fingerprint_v6(),
                },
            )?;
        }
        (fullmag_ir::BackendPlanIR::FemEigen(plan), "fem_eigen") => {
            validate_fem_domain(
                &state.layout,
                &FemProjectionDomainIdentity {
                    backend: "fem_eigen",
                    fe_order: plan.fe_order,
                    node_count: plan.mesh.nodes.len(),
                    topology_fingerprint: plan.mesh.topology_fingerprint_v6(),
                },
            )?;
        }
        (fullmag_ir::BackendPlanIR::FemFrequencyResponse(plan), "fem_frequency_response") => {
            validate_fem_domain(
                &state.layout,
                &FemProjectionDomainIdentity {
                    backend: "fem_frequency_response",
                    fe_order: plan.fe_order,
                    node_count: plan.mesh.nodes.len(),
                    topology_fingerprint: plan.mesh.topology_fingerprint_v6(),
                },
            )?;
        }
        (fullmag_ir::BackendPlanIR::AntennaExternalLeadInspection(_), _) => {
            return Err(domain_mismatch(
                "magnetization output cannot use an antenna-only preparation domain",
            ));
        }
        (expected, actual) => {
            return Err(domain_mismatch(format!(
                "accepted state backend `{actual}` does not match pinned plan `{expected:?}`",
            )));
        }
    }
    Ok(())
}

fn validate_exact_study_layout(
    layout: &Value,
    execution_plan: &fullmag_ir::ExecutionPlanIR,
) -> Result<(), ApiError> {
    let expected =
        fullmag_runner::study_magnetization_layout_for_plan(execution_plan).map_err(|error| {
            domain_mismatch(format!(
                "pinned study layout is unavailable: {}",
                error.message
            ))
        })?;
    if layout != &expected {
        return Err(domain_mismatch(
            "accepted state layout does not exactly match the pinned study domain",
        ));
    }
    Ok(())
}

fn validate_fem_domain(
    layout: &Value,
    expected: &FemProjectionDomainIdentity,
) -> Result<(), ApiError> {
    let actual_nodes = layout
        .get("n_nodes")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok());
    let actual_order = layout.get("fe_order").and_then(Value::as_u64);
    if layout.get("backend").and_then(Value::as_str) != Some(expected.backend)
        || actual_order != Some(u64::from(expected.fe_order))
        || actual_nodes != Some(expected.node_count)
        || layout.get("topology_fingerprint").and_then(Value::as_str)
            != Some(expected.topology_fingerprint.as_str())
    {
        return Err(domain_mismatch(format!(
            "accepted FEM field does not match pinned {} topology",
            expected.backend
        )));
    }
    Ok(())
}

fn domain_mismatch(message: impl Into<String>) -> ApiError {
    ApiError::conflict_with_code("accepted_projection_domain_mismatch", message)
}

/// A scalar tick can arrive after the successor's admitted input was displayed
/// and before the solver has emitted its first vector. Keep exactly that input.
fn displays_current_step_input(
    field: &Value,
    workspace: &Value,
    header: &crate::accepted_study_worker::AcceptedLiveObservationHeader,
    domain_generation: &str,
) -> bool {
    let Some(provenance) = field.get("provenance") else {
        return false;
    };
    if provenance.get("source_kind").and_then(Value::as_str)
        != Some("accepted_step_output_initial_state")
        || field
            .pointer("/observation_frame/domain_generation_id")
            .and_then(Value::as_str)
            != Some(domain_generation)
    {
        return false;
    }
    for key in ["preparation_id", "plan_fingerprint"] {
        let Some(expected) = workspace.get(key).and_then(Value::as_str) else {
            return false;
        };
        if provenance.get(key).and_then(Value::as_str) != Some(expected) {
            return false;
        }
    }
    let Some(target) = provenance.get("target_attempt") else {
        return false;
    };
    target.get("run_id").and_then(Value::as_str) == Some(header.run_id.as_str())
        && target.get("task_id").and_then(Value::as_str) == Some(header.task_id.as_str())
        && target.get("step_id").and_then(Value::as_str) == Some(header.step_id.as_str())
        && target.get("attempt_id").and_then(Value::as_str) == Some(header.attempt_id.as_str())
        && target.get("ownership_epoch").and_then(Value::as_u64) == Some(header.ownership_epoch)
}

async fn clear_stale_magnetization(
    state: &Arc<AppState>,
    context: &ProjectionContext,
) -> Result<(), ApiError> {
    let transition = state.current_live_session_transition.lock().await;
    // Build the cleared candidate from a read-side clone; the write lock is
    // held only for the fenced swap so health/status readers do not queue
    // behind the frame application on large domains.
    let mut next = state
        .current_live_state
        .read()
        .await
        .as_ref()
        .cloned()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    ensure_projection_context(state, context, &next)?;
    if next.latest_fields.get("m").is_none() {
        return Ok(());
    }
    let publication_fence = ProjectionPublicationFence::capture(&next)?;
    let mut fields = next.latest_fields.clone();
    fields.remove("m");
    let stale = fields.entries().filter(|(_, value)| {
        value.pointer("/provenance/source").and_then(Value::as_str) == Some("accepted_live_observation")
    }).map(|(id, _)| id.clone()).collect::<Vec<_>>();
    for id in stale { fields.remove(&id); }
    let sequence = next
        .terminal_field_generations
        .get(&context.run_id)
        .copied()
        .unwrap_or_default()
        .saturating_add(1);
    crate::session::apply_current_live_field_frame_to_candidate(
        &mut next,
        CurrentLiveFieldFrameRequest {
            session_id: context.session_id.clone(),
            latest_fields: Some(fields),
            replace_latest_fields: true,
            field_generation: Some(CurrentLiveFieldGeneration {
                run_id: context.run_id.clone(),
                sequence,
            }),
            preview_fields: None,
            clear_preview_cache: true,
        },
        None,
    )?;
    let display_revision = state.current_display_selection.read().await.revision;
    let realtime_state =
        crate::current_live_realtime_state_from_snapshot(state, &next, display_revision).await;
    let previous = {
        let mut current = state.current_live_state.write().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        ensure_projection_context(state, context, snapshot)?;
        if ProjectionPublicationFence::capture(snapshot)? != publication_fence {
            return Err(ApiError::conflict_with_code(
                "accepted_projection_current_state_changed",
                "current live resources changed while stale magnetization was being cleared",
            ));
        }
        std::mem::replace(&mut *current, Some(next))
    };
    drop(transition);
    if let Some(previous) = previous {
        let _ = tokio::task::spawn_blocking(move || drop(previous));
    }
    crate::router_v2::handlers::sessions::status::record_current_live_heartbeat(state).await;
    crate::publish_current_live_realtime_batch_changed(state, &realtime_state, true, 100).await
}

fn snapshot_accepts_live_projection(snapshot: &SessionStateResponse) -> bool {
    snapshot.runtime_status.code != "imported_read_only"
        && !matches!(snapshot.session.status.as_str(), "closing" | "closed")
}

fn ensure_projection_context(
    state: &AppState,
    context: &ProjectionContext,
    snapshot: &SessionStateResponse,
) -> Result<(), ApiError> {
    if !snapshot_accepts_live_projection(snapshot)
        || snapshot.session.session_id != context.session_id
        || snapshot.run.as_ref().map(|run| run.run_id.as_str()) != Some(context.run_id.as_str())
        || snapshot.scene_document.as_ref().map(|scene| scene.revision)
            != Some(context.scene_revision)
        || state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire)
            != context.session_epoch
    {
        return Err(ApiError::conflict_with_code(
            "accepted_projection_current_session_changed",
            "current live session changed while accepted output was being projected",
        ));
    }
    Ok(())
}

pub(crate) fn profile_content_identity(profile: &crate::schemas::diagnostics::SolverProfileResource) -> Result<String, ApiError> {
    let mut value = serde_json::to_value(profile)
        .map_err(|error| ApiError::internal(format!("serialize operation diagnostics identity: {error}")))?;
    value.as_object_mut().ok_or_else(|| ApiError::internal("solver profile resource must be an object"))?
        .remove("revision");
    Ok(fullmag_session::canonical_json_sha256(&value))
}

/// Extract canonical `runtime_device_override` (`source == "managed_launcher"`)
/// provenance from one `ProblemIR` (R12).
pub(crate) fn launcher_device_override_from_problem(
    problem: &fullmag_ir::ProblemIR,
) -> crate::types::LauncherDeviceOverrideProvenance {
    if let Some(obj) = problem
        .problem_meta
        .runtime_metadata
        .get("runtime_device_override")
        .and_then(Value::as_object)
    {
        let source = obj
            .get("source")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let device = obj
            .get("device")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|d| !d.is_empty());
        if source == Some("managed_launcher") {
            return crate::types::LauncherDeviceOverrideProvenance {
                overridden: true,
                device: device.map(str::to_owned),
                source: Some("managed_launcher".to_string()),
            };
        }
    }
    crate::types::LauncherDeviceOverrideProvenance {
        overridden: false,
        device: None,
        source: None,
    }
}

fn launcher_device_override_from_catalog(
    catalog: &fullmag_plan::StudyProblemCatalog,
) -> Option<crate::types::LauncherDeviceOverrideProvenance> {
    if catalog.entries().is_empty() {
        return None;
    }
    for entry in catalog.entries() {
        let prov = launcher_device_override_from_problem(entry.problem());
        if prov.overridden {
            return Some(prov);
        }
    }
    Some(crate::types::LauncherDeviceOverrideProvenance {
        overridden: false,
        device: None,
        source: None,
    })
}

fn extract_device_identity_from_provenance(provenance: &Value) -> Option<String> {
    for key in ["device_identity", "device_id", "cuda_device_id"] {
        if let Some(raw) = provenance.get(key).and_then(Value::as_str) {
            let trimmed = raw.trim();
            if !trimmed.is_empty()
                && fullmag_application::agent_control::validate_domain_id(
                    trimmed,
                    "device_identity",
                )
                .is_ok()
            {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

/// Build an attempt-bound `AcceptedExecutionProof` from validated worker
/// capabilities and execution mode (R11).
pub(crate) fn build_accepted_execution_proof_from_capabilities(
    run_id: &str,
    task_id: &str,
    step_id: &str,
    attempt_id: &str,
    ownership_epoch: u64,
    capabilities: &fullmag_runner::BackendCapabilities,
    mode: fullmag_ir::ExecutionMode,
    device_identity: Option<String>,
    proof_source: &str,
) -> Option<crate::types::AcceptedExecutionProof> {
    let registry = capabilities.resolved_quantity_registry.as_ref()?;
    if registry.source != fullmag_runner::QuantityProviderRegistrySource::ResolvedPlan {
        return None;
    }
    let (backend, device) = match capabilities.engine_id {
        fullmag_runner::RuntimeEngineId::FdmCpuReference
        | fullmag_runner::RuntimeEngineId::FdmCpuNativeHpc => ("fdm", "cpu"),
        fullmag_runner::RuntimeEngineId::FdmCuda => ("fdm", "gpu"),
        fullmag_runner::RuntimeEngineId::FemCpuNative => ("fem", "cpu"),
        fullmag_runner::RuntimeEngineId::FemNativeGpu => ("fem", "gpu"),
        _ => return None,
    };
    let mode_str = match mode {
        fullmag_ir::ExecutionMode::Strict => "strict",
        fullmag_ir::ExecutionMode::Extended => "extended",
        fullmag_ir::ExecutionMode::Hybrid => "hybrid",
    };
    Some(crate::types::AcceptedExecutionProof {
        run_id: run_id.to_owned(),
        task_id: task_id.to_owned(),
        step_id: step_id.to_owned(),
        attempt_id: attempt_id.to_owned(),
        ownership_epoch,
        solve_started: true,
        executed_lane: Some(crate::types::AcceptedExecutedLaneProof {
            backend: backend.to_owned(),
            device: device.to_owned(),
            precision: registry.precision.clone(),
            mode: mode_str.to_owned(),
            engine_id: capabilities.engine_id.as_str().to_owned(),
            device_identity,
        }),
        proof_source: proof_source.to_owned(),
    })
}

/// Build process-local provenance binding an accepted `SolverProfileResource`
/// (including FEM step profiles with `sample.trace == None`) to its verified
/// attempt identity and canonical content digest (B08).
pub(crate) fn build_accepted_solver_profile_provenance(
    profile: &crate::schemas::diagnostics::SolverProfileResource,
    run_id: &str,
    task_id: &str,
    step_id: &str,
    stage_sequence: u64,
    attempt_id: &str,
    ownership_epoch: u64,
) -> Result<crate::types::AcceptedSolverProfileProvenance, ApiError> {
    Ok(crate::types::AcceptedSolverProfileProvenance {
        run_id: run_id.to_owned(),
        task_id: task_id.to_owned(),
        step_id: step_id.to_owned(),
        stage_sequence,
        attempt_id: attempt_id.to_owned(),
        ownership_epoch,
        profile_content_sha256: profile_content_identity(profile)?,
    })
}

fn replace_operation_profile(
    current: &mut crate::schemas::diagnostics::SolverProfileResource,
    mut candidate: crate::schemas::diagnostics::SolverProfileResource,
) -> Result<bool, ApiError> {
    if profile_content_identity(&candidate)? == profile_content_identity(current)? { return Ok(false); }
    candidate.revision = current.revision.wrapping_add(1);
    *current = candidate;
    Ok(true)
}

fn accepted_profile_candidate(
    mut candidate: crate::schemas::diagnostics::SolverProfileResource,
    next_admission: Option<crate::schemas::diagnostics::SolverProfileCommandConfig>,
) -> crate::schemas::diagnostics::SolverProfileResource {
    // Step samples have no separate execution_config in the public resource.
    // Their config therefore remains the immutable configuration that actually
    // produced them. The command journal still owns next-admission settings.
    if candidate.latest_samples.is_empty() {
        if let Some(config) = next_admission { candidate.config = config; }
    }
    candidate.state = if candidate.config.enabled { "enabled" } else { "disabled" }.into();
    if !candidate.config.enabled {
        candidate.operation_samples.clear(); candidate.latest_samples.clear();
        candidate.aggregates = Default::default(); candidate.rates = Default::default(); candidate.threading = None;
    }
    candidate
}

fn validate_observation_publication_candidate(
    state: &AppState,
    context: &ProjectionContext,
    display_revision: u64,
    expected: &ProjectionPublicationFence,
) -> Result<(), ApiError> {
    // The second CAS runs with a shared native observation fence.
    let busy = |_| ApiError::conflict_with_code(
        "accepted_projection_store_pending",
        "live resources are busy during observation validation",
    );
    if state.current_display_selection.try_read().map_err(busy)?.revision != display_revision {
        return Err(ApiError::conflict_with_code(
            "accepted_projection_current_state_changed",
            "display selection changed while accepted output was being projected",
        ));
    }
    let current = state.current_live_state.try_read().map_err(busy)?;
    let snapshot = current
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    ensure_projection_context(state, context, snapshot)?;
    if ProjectionPublicationFence::capture(snapshot)? != *expected {
        return Err(ApiError::conflict_with_code(
            "accepted_projection_current_state_changed",
            "current live resources changed while accepted output was being projected",
        ));
    }
    Ok(())
}

/// Only vertices are shared by both magnetic bases and the linear viewport.
/// Keep the original V+E source and its fingerprint in the artifact.
pub(crate) fn display_trace(layout: &Value, count: usize) -> Result<(usize, std::borrow::Cow<'_, Value>), ApiError> {
    let Some(space) = layout.get("p2_magnetization") else {
        return Ok((count, std::borrow::Cow::Borrowed(layout)));
    };
    let v = layout["geometry_node_count"].as_u64().and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| domain_mismatch("P2 display trace has no geometric domain"))?;
    // Historical linear traces only carried the Bernstein basis label.
    let legacy = space.get("schema_version").is_none() && space.get("p2_formulation").is_none()
        && space["basis"] == "bernstein";
    if v == 0 || v >= count || space["vertex_count"].as_u64() != Some(v as u64)
        || space["edge_count"].as_u64() != Some((count - v) as u64)
        || space["ordering"] != "vertices_then_mfem_edges"
        || (!legacy && crate::accepted_fem_state::p2_layout_formulation(space).is_none())
        || layout["n_nodes"].as_u64() != Some(count as u64)
        || layout["fe_order"].as_u64() != Some(2)
    {
        return Err(domain_mismatch("P2 display trace differs from its verified source"));
    }
    let trace = json!({
        "backend": "fem", "n_nodes": v,
        "topology_fingerprint": layout["topology_fingerprint"],
        "sampling": "tet4_vertex_trace", "source_fe_order": 2,
        "source_coefficient_count": count, "source_map_sha256": space["map_sha256"],
    });
    Ok((v, std::borrow::Cow::Owned(trace)))
}

// Each caller owns an unpublished candidate and must discard it on error.
fn publish_accepted_live_observation_fields(
    next: &mut crate::types::SessionStateResponse,
    context: &ProjectionContext,
    observation: &crate::accepted_study_worker::AcceptedLiveObservation,
    include_magnetization: bool,
) -> Result<bool, ApiError> {
    let reference = observation
        .header
        .magnetization
        .as_ref()
        .ok_or_else(|| domain_mismatch("accepted live field has no payload reference"))?;
    let values = observation
        .magnetization_values
        .as_ref()
        .ok_or_else(|| domain_mismatch("accepted live field payload was not read"))?;
    let frame = accepted_output_frame(next, reference.source_step, reference.source_time_s)?;
    let (display_count, display_layout) = display_trace(&reference.layout, values.len())?;
    let provenance = json!({
        "source": "accepted_live_observation",
        "run_id": observation.header.run_id,
        "task_id": observation.header.task_id,
        "step_id": observation.header.step_id,
        "attempt_id": observation.header.attempt_id,
        "ownership_epoch": observation.header.ownership_epoch,
        "realization": observation.header.realization,
        "fem_local_node_map": reference.fem_local_node_map,
        "observation_identity": format!(
            "{}:{}:{}",
            observation.header.task_id,
            observation.header.attempt_id,
            observation.header.ownership_epoch
        ),
        "sequence": reference.sequence,
        "written_at_unix_ms": observation.header.written_at_unix_ms,
    });
    let mut fields = crate::types::LatestFields::default();
    if include_magnetization {
        fields.insert(
            "m".to_string(),
            json!({
                "source_step": reference.source_step,
                "source_time_seconds": reference.source_time_s,
                "solver_dt": reference.solver_dt_s,
                "source_revision": reference.sequence,
                "carrier_fingerprint": reference.space_fingerprint,
                "values": &values[..display_count],
                "layout": display_layout,
                "provenance": provenance,
                "observation_frame": frame,
            }),
        );
    }
    for field in &observation.fields {
        if field.quantity_id == "m" || field.layout != reference.layout {
            return Err(domain_mismatch("accepted live quantity carrier differs from magnetization"));
        }
        let field_values = if display_count < values.len() {
            if field.n_comp == 0 || values.len().checked_mul(field.n_comp) != Some(field.values.len()) {
                return Err(domain_mismatch("P2 quantity differs from its coefficient domain"));
            }
            &field.values[..display_count * field.n_comp]
        } else {
            &field.values[..]
        };
        fields.insert(field.quantity_id.clone(), json!({
            "values": field_values, "n_comp": field.n_comp,
            "layout": display_layout, "carrier_id": field.carrier_id,
            "spatial_kind": field.spatial_kind,
            "carrier_fingerprint": reference.space_fingerprint,
            "source_step": reference.source_step, "source_time_seconds": reference.source_time_s,
            "solver_dt": reference.solver_dt_s, "source_revision": reference.sequence,
            "observation_frame": frame, "provenance": provenance,
        }));
    }
    let field_revision = crate::router_v2::handlers::sessions::status::field_revision(next);
    let generation = next
        .terminal_field_generations
        .get(&context.run_id)
        .copied()
        .unwrap_or_default()
        .saturating_add(1);
    crate::session::apply_current_live_field_frame_to_candidate(
        next,
        CurrentLiveFieldFrameRequest {
            session_id: context.session_id.clone(),
            latest_fields: Some(fields),
            replace_latest_fields: false,
            field_generation: Some(CurrentLiveFieldGeneration {
                run_id: context.run_id.clone(),
                sequence: generation,
            }),
            preview_fields: None,
            clear_preview_cache: false,
        },
        Some(&frame),
    )?;
    Ok(crate::router_v2::handlers::sessions::status::field_revision(next) != field_revision)
}

async fn apply_projection(
    state: &Arc<AppState>,
    context: &ProjectionContext,
    projection: DurableProjection,
) -> Result<(), ApiError> {
    let mut next = state
        .current_live_state
        .read()
        .await
        .as_ref()
        .cloned()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    ensure_projection_context(state, context, &next)?;
    if crate::live_authored_initial_state::supersedes_run(&next, &context.run_id) {
        return Ok(());
    }
    let publication_fence = ProjectionPublicationFence::capture(&next)?;
    let display_revision = state.current_display_selection.read().await.revision;
    // Revisions before this projection: the realtime batch names only the
    // resources (and field quantities) that this tick actually changed.
    let previous_revisions =
        crate::current_live_realtime_state_from_snapshot(state, &next, display_revision)
            .await
            .revisions;

    let profile_changed = if let Some(profile) = projection.solver_profile.as_ref() {
        // The recovered journal, rather than a default startup frame, owns a
        // later explicit next-admission config (including Disable).
        let configured = state.current_command_ledger.lock().await.iter().rev()
            .find(|record| record.command.kind == "set_solver_profile"
                && record.status == crate::types::CommandLifecycleState::Completed)
            .and_then(|record| record.command.profile.clone());
        let next_config = configured.map(serde_json::from_value).transpose()
            .map_err(|error| ApiError::conflict(format!("invalid recovered solver profile configuration: {error}")))?;
        let candidate = accepted_profile_candidate(profile.clone(), next_config);
        replace_operation_profile(&mut next.solver_profile, candidate)?
    } else if !next.solver_profile.operation_samples.is_empty() || !next.solver_profile.latest_samples.is_empty() {
        next.solver_profile.operation_samples.clear(); next.solver_profile.latest_samples.clear();
        next.solver_profile.aggregates = Default::default(); next.solver_profile.rates = Default::default();
        next.solver_profile.threading = None;
        next.solver_profile.revision = next.solver_profile.revision.wrapping_add(1);
        true
    } else { false };
    let next_profile_provenance = if projection.solver_profile.is_some()
        && next.solver_profile.config.enabled
    {
        projection
            .solver_profile_meta
            .as_ref()
            .map(|meta| {
                build_accepted_solver_profile_provenance(
                    &next.solver_profile,
                    &meta.run_id,
                    &meta.task_id,
                    &meta.step_id,
                    meta.stage_sequence,
                    &meta.attempt_id,
                    meta.ownership_epoch,
                )
            })
            .transpose()?
    } else {
        None
    };
    let mut changed = profile_changed;
    if next.accepted_projection_evidence.solver_profile_provenance != next_profile_provenance {
        next.accepted_projection_evidence.solver_profile_provenance = next_profile_provenance;
        changed = true;
    }
    if next.accepted_projection_evidence.launcher_device_override != projection.launcher_device_override {
        next.accepted_projection_evidence.launcher_device_override = projection.launcher_device_override.clone();
        changed = true;
    }
    let next_limit_approval = if matches!(projection.status, "completed" | "failed" | "cancelled") {
        None
    } else {
        projection.active_limit_approval.clone()
    };
    if next.accepted_projection_evidence.active_limit_approval != next_limit_approval {
        next.accepted_projection_evidence.active_limit_approval = next_limit_approval;
        changed = true;
    }
    if let Some(incoming_proof) = projection.accepted_execution_proof.as_ref() {
        let keep_stronger_existing = next
            .accepted_projection_evidence
            .execution_proof
            .as_ref()
            .is_some_and(|existing| {
                existing.run_id == incoming_proof.run_id
                    && existing.attempt_id == incoming_proof.attempt_id
                    && existing.ownership_epoch == incoming_proof.ownership_epoch
                    && existing.executed_lane.is_some()
                    && incoming_proof.executed_lane.is_none()
            });
        if !keep_stronger_existing
            && next.accepted_projection_evidence.execution_proof.as_ref() != Some(incoming_proof)
        {
            next.accepted_projection_evidence.execution_proof = Some(incoming_proof.clone());
            changed = true;
        }
    } else if next
        .accepted_projection_evidence
        .execution_proof
        .as_ref()
        .is_some_and(|existing| existing.run_id != context.run_id)
    {
        next.accepted_projection_evidence.execution_proof = None;
        changed = true;
    }
    let previous_status = next.session.status.clone();
    let previous_fields_await_run =
        crate::router_v2::handlers::data::quantities::accepted_fields_require_terminal_run(&next);
    let terminal = matches!(projection.status, "completed" | "failed" | "cancelled");
    let run_just_finished = terminal
        && next.run.as_ref().is_some_and(|run| run.status != projection.status);
    // A blank session can start on CPU and accept a GPU study later. Keep
    // the original request (including auto) separate from the worker lane.
    if next.session.requested_device != projection.requested_device {
        next.session.requested_device.clone_from(&projection.requested_device);
        changed = true;
    }

    // These cancellations were validated against every unclaimed task in
    // this run's durable catalog. Missing journal details alone prove nothing.
    let preclaim_cancelled_run_id = (!projection.preclaim_cancellations.is_empty())
        .then(|| context.run_id.clone());
    if next.preclaim_cancelled_run_id != preclaim_cancelled_run_id {
        next.preclaim_cancelled_run_id = preclaim_cancelled_run_id;
        changed = true;
    }
    let mut scalar_sample_advanced = false;
    if let Some(run) = next.run.as_mut() {
        if let Some(root) = projection.modal_eigen_root.as_ref()
            .and_then(|modal| modal.analysis_root())
            .or(projection.frequency_response_root.as_deref())
            .or(projection.transport_fields_root.as_deref())
            .or(projection.hysteresis_root.as_deref())
        {
            let root = root.to_str().ok_or_else(|| ApiError::conflict("non-UTF8 accepted artifact root"))?;
            if run.artifact_dir != root {
                run.artifact_dir = root.to_owned();
                if projection.transport_fields_root.is_some() {
                    next.field_catalog_revision = next.field_catalog_revision.wrapping_add(1);
                }
                changed = true;
            }
        }
        if run.status != projection.status {
            run.status = projection.status.to_string();
            changed = true;
        }
        if let Some((stats, _)) = projection.terminal_stats.as_ref() {
            // These statistics are pinned to the exact final accepted state,
            // task attempt and clock, just like the terminal scalar series.
            // Study output ports may omit E_total or refer to an earlier frame.
            for (target, value) in [
                (&mut run.final_time, stats.time),
                (&mut run.final_e_ex, stats.e_ex),
                (&mut run.final_e_demag, stats.e_demag),
                (&mut run.final_e_ext, stats.e_ext),
                (&mut run.final_e_ani, stats.e_ani),
                (&mut run.final_e_dmi, stats.e_dmi),
                (&mut run.final_e_rotated_dmi, stats.e_rotated_dmi),
                (&mut run.final_e_total, stats.e_total),
            ] {
                if *target != Some(value) {
                    *target = Some(value);
                    changed = true;
                }
            }
        } else if let Some(scalar) = projection.latest_total_energy.as_ref() {
            if scalar.time_s.is_finite() && scalar.time_s >= 0.0 {
                if run.final_time != Some(scalar.time_s) {
                    run.final_time = Some(scalar.time_s);
                    changed = true;
                }
                if run.final_e_total != Some(scalar.value_si) {
                    run.final_e_total = Some(scalar.value_si);
                    changed = true;
                }
            }
        }
        if let Some(fullmag_application::DecodedStudyArtifact::MagnetizationState(state_output)) =
            projection
                .latest_state
                .as_ref()
                .map(|output| &output.decoded)
        {
            if state_output.time_s.is_finite()
                && state_output.time_s >= 0.0
                && run.final_time != Some(state_output.time_s)
            {
                // The observation timestamp is a real value from the pinned
                // accepted state artifact. It is useful even for studies that
                // do not publish an E_total scalar output.
                run.final_time = Some(state_output.time_s);
                changed = true;
            }
        }
    }
    let public_status = session_status_after_projection(projection.status);
    if next.session.status != public_status {
        next.session.status = public_status.to_string();
        changed = true;
    }
    next.runtime_status = crate::session::build_runtime_status_view(public_status);
    if let Some(capabilities) = projection.resolved_capabilities.as_ref() {
        let unchanged = next.capabilities.as_ref().is_some_and(|current| {
            serde_json::to_value(current).ok() == serde_json::to_value(capabilities).ok()
        });
        if !unchanged {
            next.capabilities = Some(capabilities.clone());
            changed = true;
        }
    }
    if let Some(live) = next.live_state.as_mut() {
        if live.status != public_status {
            live.status = public_status.to_string();
            changed = true;
        }
    }
    if public_status == "awaiting_command" && next.session.finished_at_unix_ms != 0 {
        next.session.finished_at_unix_ms = 0;
        changed = true;
    }

    changed |= preparation_failure::install(
        &mut next, projection.failed_preparation.clone(), projection.previous_preparation_key.as_ref(),
    );
    if crate::session::replace_current_live_stage_execution(
        &mut next,
        projection.stage_execution.clone(),
    ) {
        changed = true;
    }
    let next_fields_await_run =
        crate::router_v2::handlers::data::quantities::accepted_fields_require_terminal_run(&next);
    if previous_fields_await_run != next_fields_await_run {
        next.field_catalog_revision = next.field_catalog_revision.wrapping_add(1);
        changed = true;
    }
    if let Some(capabilities) = projection
        .accepted_runtime_capabilities
        .as_ref()
        .filter(|capabilities| {
            capabilities
                .resolved_quantity_registry
                .as_ref()
                .is_some_and(|registry| {
                    registry.source == fullmag_runner::QuantityProviderRegistrySource::ResolvedPlan
                })
        })
    {
        if let Some(registry) = capabilities.resolved_quantity_registry.as_ref() {
            let same_plan_registry = next.capabilities.as_ref().is_some_and(|current| {
                current.engine_id == capabilities.engine_id
                    && current.resolved_quantity_registry.as_ref() == Some(registry)
            });
            if !same_plan_registry {
                next.capabilities = Some(capabilities.clone());
                next.field_catalog_revision = next.field_catalog_revision.wrapping_add(1);
                changed = true;
            }
            let resolved_lane = match capabilities.engine_id {
                fullmag_runner::RuntimeEngineId::FdmCpuReference
                | fullmag_runner::RuntimeEngineId::FdmCpuNativeHpc => Some(("fdm", "cpu")),
                fullmag_runner::RuntimeEngineId::FdmCuda => Some(("fdm", "gpu")),
                fullmag_runner::RuntimeEngineId::FemCpuNative => Some(("fem", "cpu")),
                fullmag_runner::RuntimeEngineId::FemNativeGpu => Some(("fem", "gpu")),
                _ => None,
            };
            if let Some((resolved_backend, resolved_device)) = resolved_lane {
                if next.session.resolved_backend.as_deref() != Some(resolved_backend) {
                    next.session.resolved_backend = Some(resolved_backend.to_owned());
                    changed = true;
                }
                if next.session.resolved_device.as_deref() != Some(resolved_device) {
                    next.session.resolved_device = Some(resolved_device.to_owned());
                    changed = true;
                }
                if next.session.resolved_engine_id.as_deref()
                    != Some(capabilities.engine_id.as_str())
                {
                    next.session.resolved_engine_id =
                        Some(capabilities.engine_id.as_str().to_owned());
                    changed = true;
                }
                if next.session.resolved_precision.as_deref() != Some(registry.precision.as_str()) {
                    next.session.resolved_precision = Some(registry.precision.clone());
                    changed = true;
                }
                // Complete the identity from the same verified immutable plan,
                // never from requested intent. A partial identity is correctly
                // rejected by the public capability snapshot and hides fields.
                if let Some(mode) = projection.accepted_runtime_mode {
                    let mode = match mode {
                        fullmag_ir::ExecutionMode::Strict => "strict",
                        fullmag_ir::ExecutionMode::Extended => "extended",
                        fullmag_ir::ExecutionMode::Hybrid => "hybrid",
                    };
                    if next.session.resolved_mode.as_deref() != Some(mode) {
                        next.session.resolved_mode = Some(mode.to_owned());
                        changed = true;
                    }
                }
            }
        }
    } else if terminal && projection.latest_state.is_some() {
        let stale_resolved_plan = next
            .capabilities
            .as_ref()
            .and_then(|current| {
                current
                    .resolved_quantity_registry
                    .as_ref()
                    .filter(|registry| {
                        registry.source
                            == fullmag_runner::QuantityProviderRegistrySource::ResolvedPlan
                    })
                    .map(|_| current.engine_id)
            });
        if let Some(engine_id) = stale_resolved_plan {
            next.capabilities = None;
            changed = true;
            if next.session.resolved_engine_id.as_deref() == Some(engine_id.as_str()) {
                next.session.resolved_backend = None;
                next.session.resolved_device = None;
                next.session.resolved_engine_id = None;
                next.session.resolved_precision = None;
                next.session.resolved_mode = None;
                changed = true;
            }
        }
    }
    let live_observation = projection.preferred_live_observation();
    let active_live_scalar_identity = if terminal {
        None
    } else {
        live_observation.map(|observation| {
            crate::types::AcceptedLiveScalarIdentity::from_header(&observation.header)
        })
    };
    let scalar_series = if terminal {
        projection.terminal_stats.as_ref().map(|(_, series)| series)
    } else {
        projection.active_scalar_series.as_ref()
    };
    let scalar_stats = if terminal {
        projection.terminal_stats.as_ref().map(|(stats, _)| stats)
    } else {
        live_observation
            .filter(|_| active_live_scalar_identity.as_ref().is_some_and(|live| Some(live) == scalar_series))
            .and_then(|observation| observation.header.stats.as_ref())
    };
    let scalar_sample = scalar_stats.filter(|stats| stats.kind.is_physical_observation())
        .map(|stats| (stats, crate::types::ScalarRow::from_accepted_stats(stats)))
        .filter(|(_, row)| row.is_physical_observation());
    use crate::router_v2::handlers::data::tables::observed_direct_spin_columns;
    let previous_spin_columns = scalar_sample.as_ref().map(|_| {
        observed_direct_spin_columns(&next.scalar_rows)
    });
    // A new stage changes the series owner together with its first sample.
    // Keep the previous series available while its successor is being prepared.
    if scalar_sample.is_some()
        && crate::session::select_current_accepted_scalar_series(&mut next, &context.run_id, scalar_series)
    {
        changed = true;
    }
    let request_scope_epoch = format!("{}:{}", context.api_instance_id, context.session_epoch);
    if refresh_current_scalar_source_state(
        &mut next.latest_scalar_source,
        active_live_scalar_identity.clone(),
        &context.session_id,
        &context.run_id,
        &request_scope_epoch,
        terminal,
    ) {
        changed = true;
    }

    if let Some((stats, row)) = scalar_sample {
        // Repeated headers may retain the same physical row. Deduplicate
        // only for the same accepted attempt identity; equal clocks and
        // values from a changed task/attempt must refresh the current pin.
        let already_projected = accepted_scalar_row_already_projected(
            next.scalar_rows.last(),
            &row,
            next.latest_scalar_source.as_ref(),
            active_live_scalar_identity.as_ref(),
            next.scalar_revision,
            &context.session_id,
            &context.run_id,
            &request_scope_epoch,
            terminal,
        );
        if !already_projected {
            let scalar_revision = next.scalar_revision;
            let series = scalar_series.ok_or_else(|| {
                ApiError::conflict("accepted scalar sample has no verified series")
            })?;
            crate::session::apply_current_live_accepted_scalar_row(&mut next, series, row)?;
            if next.scalar_revision != scalar_revision {
                let source_state = next.latest_scalar_source
                    .get_or_insert_with(crate::types::CurrentScalarSourceState::default);
                source_state.public_source = Some(crate::schemas::scalars::ScalarObservationSource {
                    session_id: context.session_id.clone(),
                    run_id: context.run_id.clone(),
                    request_scope_epoch: request_scope_epoch.clone(),
                    source_step: stats.step,
                    scalar_revision: next.scalar_revision,
                });
                source_state.accepted_live_identity = if terminal {
                    None
                } else {
                    active_live_scalar_identity.clone()
                };
                source_state.active_live_identity = active_live_scalar_identity.clone();
                changed = true;
                scalar_sample_advanced = true;
            }
        }
    }

    let table_columns_changed = previous_spin_columns
        .is_some_and(|previous| previous != observed_direct_spin_columns(&next.scalar_rows));

    let live_stage_is_newer = live_observation.is_some();
    let live_field = live_observation.filter(|observation| observation.magnetization_values.is_some());
    let active_identity = projection.live_observation_identity.as_deref();
    let displayed_field = next.latest_fields.get("m");
    let displayed_identity = displayed_field
        .and_then(|field| field.pointer("/provenance/observation_identity"))
        .and_then(Value::as_str);
    let displayed_is_accepted = active_identity.is_some() && displayed_identity == active_identity;
    let active_step = projection.live_observation.as_ref()
        .map(|(_, observation)| observation.header.step_id.as_str());
    let current_stage_workspace = next.mesh_workspace.as_ref().filter(|workspace| {
        workspace.get("accepted_run_id").and_then(Value::as_str) == Some(context.run_id.as_str())
            && active_step.is_some() && workspace.get("accepted_step_id").and_then(Value::as_str) == active_step
    });
    let displayed_is_prepared = crate::live_authored_initial_state::current_publication(&next)
        .is_some_and(|prepared| {
            current_stage_workspace.is_some() && displayed_field
                .and_then(|field| field.pointer("/observation_frame/observation_frame_id"))
                .and_then(Value::as_str) == Some(prepared.frame.observation_frame_id.as_str())
        });
    let displayed_is_current = displayed_is_accepted
        || displayed_is_prepared
        || current_stage_workspace
            .zip(displayed_field)
            .zip(projection.live_observation.as_ref())
            .is_some_and(|((workspace, field), (_, observation))| {
                displays_current_step_input(
                    field,
                    workspace,
                    &observation.header,
                    &crate::router_v2::handlers::sessions::status::domain_generation_id(&next),
                )
            });
    let displayed_is_checkpoint = displayed_field
        .is_some_and(|field| {
            field.get("state_object_ref").and_then(Value::as_str)
                .zip(projection.latest_output_identity.as_deref())
                .is_some_and(|(displayed, verified)| displayed == verified)
                && field.pointer("/observation_frame/domain_generation_id").and_then(Value::as_str)
                    .is_some_and(|generation| generation == crate::router_v2::handlers::sessions::status::domain_generation_id(&next))
        });
    if let Some(observation) = live_field {
        changed |= publish_accepted_live_observation_fields(
            &mut next, context, observation, true,
        )?;
    } else if live_stage_is_newer {
        // A scalar-only update retains the active attempt's last vector or
        // its prepared input. Another step's output can have the same grid
        // while representing an unrelated state.
        let stale_field = active_identity.is_some() && !displayed_is_current;
        if stale_field && next.latest_fields.get("m").is_some() {
            let mut fields = next.latest_fields.clone();
            fields.remove("m");
            let stale = fields.entries().filter(|(_, value)| {
                value.pointer("/provenance/source").and_then(Value::as_str) == Some("accepted_live_observation")
            }).map(|(id, _)| id.clone()).collect::<Vec<_>>();
            for id in stale { fields.remove(&id); }
            let field_revision = crate::router_v2::handlers::sessions::status::field_revision(&next);
            let generation = next
                .terminal_field_generations
                .get(&context.run_id)
                .copied()
                .unwrap_or_default()
                .saturating_add(1);
            crate::session::apply_current_live_field_frame_to_candidate(
                &mut next,
                CurrentLiveFieldFrameRequest {
                    session_id: context.session_id.clone(),
                    latest_fields: Some(fields),
                    replace_latest_fields: true,
                    field_generation: Some(CurrentLiveFieldGeneration {
                        run_id: context.run_id.clone(),
                        sequence: generation,
                    }),
                    preview_fields: None,
                    clear_preview_cache: true,
                },
                None,
            )?;
            changed |= crate::router_v2::handlers::sessions::status::field_revision(&next) != field_revision;
        }
    } else {
        if let Some(output) = projection.latest_state.as_ref().filter(|_| !displayed_is_checkpoint) {
            if let fullmag_application::DecodedStudyArtifact::MagnetizationState(state_output) =
                &output.decoded
            {
                let artifact_revision = projection.artifact_catalog_revision.ok_or_else(|| {
                    ApiError::conflict(
                        "accepted output cannot be projected without an artifact catalog revision",
                    )
                })?;
                install_verified_output_m(&mut next, context, output, state_output, artifact_revision)?;
                changed = true;
            }
        }
    }
    if let Some(retained) = projection.retained_live_fields.as_ref()
        .filter(|_| !terminal && live_observation.is_some())
    {
        // A newer M-only frame and the retained fields carry different
        // accepted clocks. Apply the derived fields at their own clock.
        changed |= publish_accepted_live_observation_fields(
            &mut next, context, retained, false,
        )?;
    }
    if !changed && previous_status == public_status && !terminal {
        return Ok(());
    }
    next.state_version = next.state_version.saturating_add(1);
    let published_fence = ProjectionPublicationFence::capture(&next)?;
    // Accepted runs publish scalars through this projection, so emit the same
    // scalar.sample event the interactive sync path does for live clients.
    let scalar_sample = scalar_sample_advanced
        .then(|| next.scalar_rows.last().cloned())
        .flatten()
        .map(|row| crate::PendingRealtimeScalarSample {
            session_id: next.session.session_id.clone(),
            run_id: next.run.as_ref().map(|run| run.run_id.clone()),
            revision: next.scalar_revision,
            row,
            terminal,
        });
    let mut realtime_state =
        crate::current_live_realtime_state_from_snapshot(state, &next, display_revision).await;

    // Artifact decoding, field/frame construction, and the candidate state
    // clone above are deliberately outside the transition fence.  Serialize
    // only the final identity/revision CAS, terminal command completion, and
    // state pointer swap.
    let transition = state.current_live_session_transition.lock().await;
    validate_observation_publication_candidate(state, context, display_revision, &publication_fence)?;
    let journal_before = state.current_command_journal_revision.load(std::sync::atomic::Ordering::Acquire);
    if let Some(record) = projection.recovered_compute {
        crate::live_command_journal::recover_accepted_compute(state, &next, record).await?;
    }
    // A run that failed or was cancelled before publishing outputs still ends
    // its bound command; otherwise its client would wait forever.
    if terminal {
        complete_bound_command(
            state,
            &next,
            projection.command_id.as_deref(),
            &projection.preclaim_cancellations,
            projection.status,
            projection.pending_failure.as_ref(),
        )
        .await?;
    }
    let journal_after = state.current_command_journal_revision.load(std::sync::atomic::Ordering::Acquire);
    let journal_changed = journal_before != journal_after;
    if journal_changed {
        realtime_state =
            crate::current_live_realtime_state_from_snapshot(state, &next, display_revision).await;
    }
    if !changed && previous_status == public_status && !journal_changed {
        drop(transition);
        return Ok(());
    }
    let (transition, observation_fence) =
        if let Some((_, observation)) = projection.live_observation.as_ref().filter(|_| live_stage_is_newer) {
            let store_root = state.submit_store_root.as_deref()
                .ok_or_else(|| ApiError::conflict("accepted live observation requires its session store"))?;
            use crate::live_scene_preparation::hold_live_observation_publication_fence;

            match hold_live_observation_publication_fence(store_root, &observation.header, Duration::ZERO).await {
                Ok(fence) => (transition, Some(fence)),
                Err(error) if !journal_changed && error.code.as_deref() == Some("accepted_projection_store_pending") => {
                    // A changed command journal and its candidate must stay
                    // under one transition. Only an observation that made no
                    // journal change may release it here. Let commands proceed
                    // while the durable writer is busy. Never wait for the
                    // transition while holding a store fence: command paths
                    // may already hold it and need the store's writer.
                    drop(transition);
                    let fence = hold_live_observation_publication_fence(
                        store_root,
                        &observation.header,
                        LIVE_PUBLICATION_FENCE_WAIT,
                    ).await?;
                    let transition = state.current_live_session_transition.try_lock().map_err(|_| {
                        ApiError::conflict_with_code(
                            "accepted_projection_store_pending",
                            "session transition is busy after reading the live observation",
                        )
                    })?;
                    validate_observation_publication_candidate(
                        state, context, display_revision, &publication_fence,
                    )?;
                    if state.current_command_journal_revision.load(std::sync::atomic::Ordering::Acquire) != journal_after {
                        return Err(ApiError::conflict_with_code(
                            "accepted_projection_current_state_changed",
                            "command journal changed while waiting to publish the live observation",
                        ));
                    }
                    (transition, Some(fence))
                }
                Err(error) => return Err(error),
            }
        } else {
            (transition, None)
        };
    // Clearing an old failure must also prove that no newer exit arrived
    // after the retry. Running and terminal states have their own authority.
    let preparation_fence = if projection.status == "waiting_for_compute"
        && (projection.preparation_key.is_some() || projection.previous_preparation_key.is_some())
    {
        let root = state.submit_store_root.clone()
            .ok_or_else(|| ApiError::conflict("preparation projection has no session store"))?;
        Some(preparation_failure::publication_fence(
            root, context.run_id.clone(), projection.run_catalog_revision, projection.preparation_key.clone(),
        ).await?)
    } else {
        None
    };
    let previous = {
        let mut current = if preparation_fence.is_some() || observation_fence.is_some() {
            // Do not wait on a session reader while holding the store fence.
            state.current_live_state.try_write().map_err(|_| ApiError::conflict_with_code(
                "accepted_projection_store_pending",
                "session state is in use while publishing accepted output",
            ))?
        } else {
            state.current_live_state.write().await
        };
        std::mem::replace(&mut *current, Some(next))
    };
    drop(preparation_fence);
    drop(observation_fence);
    if let Some(sample) = scalar_sample {
        crate::queue_current_live_realtime_scalar_sample(state.as_ref(), sample).await?;
    }
    drop(transition);
    if let Some(previous) = previous {
        let _ = tokio::task::spawn_blocking(move || drop(previous));
    }
    if run_just_finished {
        crate::run_result_preview::spawn(state, context.run_id.clone());
    }
    if terminal && projection.latest_state.as_ref().is_some_and(|output| output.accepted_state_ref.is_some()) {
        // Terminal CAS adoption has its own documented transition-fence
        // requirement. Reacquire only around its exact final-state check and
        // adoption, never around the preceding artifact/field construction.
        let terminal_transition = state.current_live_session_transition.lock().await;
        {
            let current = state.current_live_state.read().await;
            let snapshot = current
                .as_ref()
                .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
            ensure_projection_context(state, context, snapshot)?;
            if ProjectionPublicationFence::capture(snapshot)? != published_fence {
                return Err(ApiError::conflict_with_code(
                    "accepted_projection_current_state_changed",
                    "current live state changed before terminal observation adoption",
                ));
            }
        }
        let adoption = crate::accepted_field_materialization::adopt_terminal_bundle(state).await;
        drop(terminal_transition);
        match adoption {
            Ok(()) => {
                let published = state.current_live_state.read().await.as_ref().cloned();
                if let Some(published) = published {
                    let display_revision = state.current_display_selection.read().await.revision;
                    realtime_state = crate::current_live_realtime_state_from_snapshot(
                        state,
                        &published,
                        display_revision,
                    )
                    .await;
                }
            }
            Err(error) => tracing::warn!(code = ?error.code, error = %error,
                "accepted terminal observation bundle unavailable; final magnetization remains valid"),
        }
    }
    crate::router_v2::handlers::sessions::status::record_current_live_heartbeat(state).await;
    let mut changes = crate::current_live_realtime_changes_since(
        &realtime_state,
        Some(&previous_revisions),
    );
    if table_columns_changed {
        changes.push(crate::schemas::realtime::RealtimeResourceChange {
            resource: crate::schemas::realtime::RealtimeResourceName::Scalars,
            revision: realtime_state.revisions.scalars_revision,
            resource_id: Some("table:default:columns".into()),
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/data/tables/default/columns".into()),
        });
    }
    crate::publish_current_live_realtime_resource_changes(
        state,
        realtime_state.session_id,
        realtime_state.run_id,
        changes,
        true,
        100,
    ).await
}

// Both callers propagate failure before swapping their private snapshot.
fn install_verified_output_m(
    snapshot: &mut SessionStateResponse,
    context: &ProjectionContext,
    output: &VerifiedOutput,
    state_output: &fullmag_application::MagnetizationStateArtifact,
    artifact_revision: u64,
) -> Result<(), ApiError> {
    let frame = accepted_output_frame(snapshot, state_output.step, state_output.time_s)?;
    let (display_count, display_layout) = display_trace(&state_output.layout, state_output.values.len())?;
    let mut fields = crate::types::LatestFields::default();
    fields.insert(
        "m".to_string(),
        json!({
            "source_step": state_output.step,
            "source_time_seconds": state_output.time_s,
            "solver_dt": state_output.solver_dt_s,
            "source_revision": artifact_revision,
            "carrier_fingerprint": state_output.space_fingerprint.clone(),
            "accepted_state_ref": output.accepted_state_ref,
            "state_object_ref": output.object_ref,
            "values": &state_output.values[..display_count],
            "layout": display_layout,
            "provenance": state_output.provenance.clone(),
            "observation_frame": frame,
        }),
    );
    let final_generation = snapshot.terminal_field_generations.get(&context.run_id)
        .copied().unwrap_or_default().saturating_add(1);
    crate::session::apply_current_live_field_frame_to_candidate(
        snapshot,
        CurrentLiveFieldFrameRequest {
            session_id: context.session_id.clone(),
            latest_fields: Some(fields),
            // Final m supersedes every intermediate field. The
            // verified CAS bundle is adopted below as one source;
            // no earlier live H may remain falsely current.
            replace_latest_fields: true,
            field_generation: Some(CurrentLiveFieldGeneration {
                run_id: context.run_id.clone(),
                sequence: final_generation,
            }),
            preview_fields: None,
            clear_preview_cache: true,
        },
        Some(&frame),
    )?;
    Ok(())
}

fn accepted_output_frame(
    snapshot: &SessionStateResponse,
    source_step: u64,
    source_time_seconds: f64,
) -> Result<crate::schemas::common::AcceptedObservationFrameRef, ApiError> {
    if !source_time_seconds.is_finite() || source_time_seconds < 0.0 {
        return Err(ApiError::conflict(
            "accepted output has invalid observation time",
        ));
    }
    Ok(crate::session::accepted_observation_frame_ref(
        snapshot,
        source_step,
        Some(source_time_seconds),
    ))
}

async fn complete_bound_command(
    state: &AppState,
    snapshot: &SessionStateResponse,
    command_id: Option<&str>,
    preclaim_cancellations: &[(String, String)],
    status: &str,
    pending_failure: Option<&(String, String)>,
) -> Result<(), ApiError> {
    let run_id = snapshot.run.as_ref().map(|run| run.run_id.as_str());
    let completion = match status {
        "completed" => crate::types::CommandCompletionState::Completed,
        "cancelled" => crate::types::CommandCompletionState::Cancelled,
        "failed" => crate::types::CommandCompletionState::Failed,
        _ => return Ok(()),
    };
    let failure_message = (completion == crate::types::CommandCompletionState::Failed)
        .then(|| accepted_command_failure_message(snapshot.stage_execution.as_ref()));
    let completed_at = unix_time_millis_now();
    crate::live_command_journal::mutate(state, snapshot, |records| {
        let mut changed = false;
        for record in records.iter_mut() {
            let bound_execution = command_id.is_some_and(|id| record.command.command_id == id)
                || (record.command.kind == "mesh_build"
                    && command_id.is_some_and(|id| id == format!("live-preparation-{}", record.command.command_id)));
            let bound_stop = status == "cancelled" && record.command.kind == "stop"
                && !preclaim_cancellations.is_empty()
                && preclaim_cancellations.iter().all(|(task_id, cancellation_id)| {
                    *cancellation_id == format!("cancel-live-{}", fullmag_session::hex_sha256(
                        format!("{}\0{}\0{}", record.command.command_id, snapshot.session.run_id, task_id).as_bytes(),
                    ))
                });
            // Releasing a held startup Study does not rewrite its immutable
            // RunIntent command_id. Complete the exact run-bound Solve too,
            // otherwise its Accepted ledger entry blocks future commands.
            let targets_this_run = matches!(
                record.command.target.as_ref(),
                Some(crate::schemas::commands::RuntimeCommandTarget::Run {
                    run_id: Some(target_run_id),
                }) if Some(target_run_id.as_str()) == run_id
            );
            let releases_this_run = targets_this_run && matches!(
                record.command.kind.as_str(), "solve" | "run" | "relax" | "resume"
            );
            // A durable cancellation confirms that the run-bound Stop action
            // succeeded. A run that failed first also retires its exact Stop as failed.
            let stops_this_run = targets_this_run
                && record.command.kind == "stop"
                && matches!(status, "cancelled" | "failed");
            if !bound_execution && !bound_stop && !releases_this_run && !stops_this_run {
                continue;
            }
            if record.status == crate::types::CommandLifecycleState::Failed
                && record.completion_status == Some(crate::types::CommandCompletionState::Failed)
                && failure_message.is_some() && record.error != failure_message
                && pending_failure.is_some_and(|(id, prior)| {
                    id == &record.command.command_id && record.error.as_ref() == Some(prior)
                })
            {
                // Enrich the message only. Completion and its timestamp are final.
                record.error = failure_message.clone();
                changed = true;
            }
            if matches!(
                    record.status,
                    crate::types::CommandLifecycleState::Completed
                        | crate::types::CommandLifecycleState::Failed
                        | crate::types::CommandLifecycleState::Rejected
                )
            {
                continue;
            }
            record.status = match completion {
                crate::types::CommandCompletionState::Failed => {
                    crate::types::CommandLifecycleState::Failed
                }
                _ => crate::types::CommandLifecycleState::Completed,
            };
            record.completed_at_unix_ms = Some(completed_at);
            record.completion_status = Some(if stops_this_run && status == "cancelled" {
                crate::types::CommandCompletionState::Completed
            } else {
                completion
            });
            record.error = failure_message.clone();
            changed = true;
        }
        Ok(((), changed))
    })
    .await
}

fn accepted_command_failure_message(execution: Option<&crate::types::StageExecutionState>) -> String {
    let failed_stage = execution.and_then(|execution| {
        execution.stages.iter().enumerate().find(|(_, stage)| {
            stage.status == crate::types::StageLifecycleState::Failed
        })
    });
    let detail = failed_stage.map(|(index, stage)| {
        let stage_id = stage.stage_id.as_deref().filter(|id| !id.trim().is_empty())
            .map(|id| id.chars().take(128).collect::<String>())
            .unwrap_or_else(|| format!("stage {}", index + 1));
        let cause = stage.state_transition_reason.as_deref()
            .filter(|reason| !reason.trim().is_empty())
            .unwrap_or("no verified failure detail is available");
        let cause = cause.split_whitespace().collect::<Vec<_>>().join(" ");
        format!("Stage {stage_id} failed: {}", cause.chars().take(768).collect::<String>())
    }).unwrap_or_else(|| "Accepted Study execution failed. No verified stage detail is available.".into());
    detail
}

fn unix_time_millis_now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p2_display_trace_preserves_source_and_never_treats_edge_controls_as_samples() {
        let mut layout = serde_json::json!({
            "backend": "fem", "geometry_node_count": 4, "n_nodes": 10, "fe_order": 2,
            "p2_magnetization": {"vertex_count": 4, "edge_count": 6,
                "ordering": "vertices_then_mfem_edges", "basis": "bernstein"},
        });
        let (count, trace) = super::display_trace(&layout, 10).unwrap();
        assert_eq!(count, 4);
        assert_eq!(trace["source_coefficient_count"], 10);
        assert_eq!(layout["n_nodes"], 10);
        assert!(super::display_trace(&layout, 9).is_err());
        layout["p2_magnetization"]["schema_version"] = json!("fullmag.fem.lagrange-magnetization.v1");
        layout["p2_magnetization"]["basis"] = json!("lagrange");
        assert!(super::display_trace(&layout, 10).is_err());
        layout["p2_magnetization"]["p2_formulation"] = json!("lagrange_consistent");
        assert_eq!(super::display_trace(&layout, 10).unwrap().0, 4);
        layout["p2_magnetization"]["basis"] = json!("bernstein");
        assert!(super::display_trace(&layout, 10).is_err());
        layout["p2_magnetization"]["basis"] = json!("lagrange");
        layout["p2_magnetization"]["ordering"] = serde_json::json!("unknown");
        assert!(super::display_trace(&layout, 10).is_err());
        let p1 = serde_json::json!({"backend": "fem", "fe_order": 1, "n_nodes": 4});
        assert_eq!(super::display_trace(&p1, 4).unwrap().1.as_ref(), &p1);
    }

    #[test]
    fn retryable_store_contention_keeps_the_normal_live_poll_period() {
        let busy = ApiError::with_status_and_code(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "accepted_projection_store_pending",
            "writer holds the session store",
        );
        assert_eq!(projection_deferral_backoff(&busy, 20), Duration::ZERO);
        let publication = crate::live_scene_preparation::preparation_publication_error(
            anyhow::Error::new(fullmag_session::StoreWriterBusy),
        );
        assert_eq!(projection_deferral_backoff(&publication, 20), Duration::ZERO);

        let awaiting_preparation = ApiError::with_status_and_code(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "accepted_preparation_pending",
            "preparation has not published its receipt",
        );
        assert_eq!(projection_deferral_backoff(&awaiting_preparation, 20), MAX_DEFERRAL_BACKOFF);
        let invalid = ApiError::conflict("invalid field carrier");
        assert_eq!(projection_deferral_backoff(&invalid, 20), MAX_DEFERRAL_BACKOFF);
    }

    #[tokio::test]
    async fn stage_recovery_retry_projection_wake_targets_the_exact_registered_run_and_coalesces_revisions() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let session_epoch = state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire);
        let (session_id, run_id, task_id) = {
            let mut current = state.current_live_state.write().await;
            let snapshot = current.as_mut().expect("live snapshot");
            let session_id = snapshot.session.session_id.clone();
            let run_id = "run-retry-projection".to_owned();
            let stage_id = "step:retry";
            let task_id = fullmag_session::task_id_for_study_step(&run_id, stage_id)
                .unwrap()
                .as_str()
                .to_owned();
            snapshot.run = Some(serde_json::from_value(json!({
                "run_id": run_id,
                "session_id": session_id,
                "status": "failed",
                "total_steps": 1,
                "artifact_dir": ""
            }))
            .unwrap());
            snapshot.scene_document = Some(fullmag_authoring::SceneDocument::default());
            // A previous successful stage can remain the display carrier after
            // a later stage fails. It must not be rewritten for retry routing.
            snapshot.mesh_workspace = Some(json!({
                "accepted_run_id": run_id,
                "accepted_step_id": "relax",
                "accepted_task_id": "task-relax",
                "accepted_artifact_ids": ["artifact-relax-anchor"]
            }).into());
            snapshot.stage_execution = Some(crate::session::accepted_stage_execution_state(
                vec![crate::session::accepted_stage_record(
                    stage_id,
                    None,
                    crate::types::StageLifecycleState::Failed,
                )],
                crate::types::RuntimeLifecycleState::Failed,
            ));
            (session_id, run_id, task_id)
        };
        state.insert_live_session(
            session_id.clone(),
            state.bound_session.clone(),
            true,
        );
        let snapshot = state.current_live_state.read().await.clone().unwrap();
        assert_eq!(
            snapshot.stage_execution.as_ref().unwrap().stages[0].command_id,
            None,
            "accepted failed stages need no user command ID to rearm projection"
        );
        let predecessor_workspace = snapshot.mesh_workspace.clone();
        let target = retry_projection_wake_for_snapshot(
            &snapshot,
            &session_id,
            state.bound_session.context_id,
            session_epoch,
            &run_id,
            &task_id,
            8,
        )
        .expect("exact live run must produce a revision-fenced wake");
        assert_eq!(snapshot.mesh_workspace, predecessor_workspace);

        let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
        state.register_session_projector(
            session_id.clone(),
            state.bound_session.context_id,
            cancel_tx.clone(),
        );
        let registration = register_retry_projection_waker(
            session_id.clone(),
            state.bound_session.context_id,
            cancel_tx,
        );
        assert!(wake_after_exact_retry(
            &state,
            &run_id,
            &task_id,
            8,
        )
        .await);
        cancel_rx.changed().await.unwrap();
        assert!(!*cancel_rx.borrow());
        assert_eq!(
            pending_retry_projection_wake(&registration),
            Some(target.clone())
        );
        assert!(wake_after_exact_retry(&state, &run_id, &task_id, 10).await);
        assert!(wake_after_exact_retry(&state, &run_id, &task_id, 9).await);
        state.current_live_state.write().await.as_mut().unwrap().stage_execution = None;
        assert!(wake_after_exact_retry(&state, &run_id, &task_id, 11).await);
        let coalesced = pending_retry_projection_wake(&registration).unwrap();
        assert_eq!(coalesced.catalog_revision, 11);
        assert!(!wake_after_exact_retry(
            &state,
            "run-unrelated",
            &task_id,
            11,
        )
        .await);
        assert_eq!(pending_retry_projection_wake(&registration), Some(coalesced.clone()));

        let context = capture_context(&state)
            .await
            .expect("current projection context")
            .expect("live run context");
        assert!(retry_projection_wake_matches_context(
            &state,
            &context,
            &None,
            &coalesced
        ));
        let mut wrong_context = coalesced.clone();
        wrong_context.context_id = wrong_context.context_id.wrapping_add(1);
        assert!(!retry_projection_wake_matches_context(
            &state,
            &context,
            &None,
            &wrong_context
        ));
        assert!(retry_projection_wake_is_stale(&state, &wrong_context).await);

        clear_observed_retry_projection_wake(&registration, &coalesced, 10);
        assert_eq!(
            pending_retry_projection_wake(&registration),
            Some(coalesced.clone()),
            "observing less than the requested catalog revision must retain the wake"
        );
        clear_observed_retry_projection_wake(&registration, &coalesced, 11);
        assert!(pending_retry_projection_wake(&registration).is_none());

        assert!(wake_after_exact_retry(&state, &run_id, &task_id, 12).await);
        let stale_run_wake = pending_retry_projection_wake(&registration).unwrap();
        state.current_live_state.write().await.as_mut().unwrap().run = Some(
            serde_json::from_value(json!({
                "run_id": "run-replaced",
                "session_id": session_id,
                "status": "running",
                "total_steps": 1,
                "artifact_dir": ""
            }))
            .unwrap(),
        );
        assert!(retry_projection_wake_is_stale(&state, &stale_run_wake).await);
        clear_stale_retry_projection_wake(&registration, &stale_run_wake);
        assert!(pending_retry_projection_wake(&registration).is_none());

        assert_eq!(snapshot.mesh_workspace, predecessor_workspace);
        state.cancel_session_projector(&session_id);
        drop(registration);
    }

    #[test]
    fn warning_throttle_admits_each_key_once_per_interval_and_counts_repeats() {
        let start = Instant::now();
        let mut throttle = WarningThrottle::default();
        assert_eq!(throttle.admit("poll", start), Some(0));
        assert_eq!(throttle.admit("poll", start + Duration::from_secs(1)), None);
        assert_eq!(throttle.admit("poll", start + Duration::from_secs(2)), None);
        // Another key is never hidden by the first one.
        assert_eq!(throttle.admit("durable_load", start + Duration::from_secs(2)), Some(0));
        assert_eq!(throttle.admit("poll", start + REPEATED_WARNING_INTERVAL), Some(2));
        // Expired keys are dropped, so distinct error texts cannot accumulate.
        assert_eq!(throttle.admit("other", start + REPEATED_WARNING_INTERVAL * 3), Some(0));
        assert_eq!(throttle.admitted.len(), 1);
    }

    #[test]
    fn observer_future_keeps_large_operation_on_heap_before_first_poll() {
        let payload = [std::hint::black_box(0x5a_u8); 64 * 1024];
        let operation = async move {
            std::future::pending::<()>().await;
            std::hint::black_box(payload);
        };
        let operation_bytes = std::mem::size_of_val(&operation);
        assert!(operation_bytes >= 64 * 1024, "fixture lost its suspended payload: {operation_bytes}");
        let observed = observe_projection_phase("large_future_size_test", operation);
        let observer_bytes = std::mem::size_of_val(&observed);
        assert!(observer_bytes <= 1024,
            "observer embeds the operation before first poll: operation={operation_bytes}, observer={observer_bytes}");
    }

    #[test]
    fn idle_projection_polls_on_two_mebibyte_tokio_worker_stack() {
        // Keep the idle projection within the low-stack regression budget
        // independently of the test runner's RUST_MIN_STACK.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_stack_size(2 * 1024 * 1024)
            .enable_all()
            .build()
            .unwrap();
        let state = crate::router_v2::tests::test_app_state();
        runtime.block_on(async move {
            tokio::spawn(async move {
                let mut cursor = None;
                let mut study_cache = None;
                let mut published_demand = None;
                observe_projection_phase("idle_stack_test", poll_once(
                    &state, &mut cursor, &mut study_cache, &mut published_demand, None,
                )).await.unwrap();
                assert!(cursor.is_none());
                assert!(study_cache.is_none());
                assert!(published_demand.is_none());
            }).await.unwrap();
        });
    }

    fn task(lifecycle: fullmag_session::FmsTaskLifecycle) -> fullmag_session::FmsTaskCatalogEntry {
        fullmag_session::FmsTaskCatalogEntry {
            task_id: "task".into(),
            input_fingerprint: "a".repeat(64),
            lifecycle,
            readiness: Default::default(),
            observation: None,
            attempt_id: None,
            ownership_epoch: None,
            resolved_input_fingerprint: None,
            artifact_ids: Vec::new(),
            resource_id: None,
            coordinator_watermark: None,
            coordinator_genesis: None,
        }
    }

    #[test]
    fn terminal_completion_requires_one_exact_successful_attempt_and_state() {
        use crate::accepted_field_materialization_worker::completion_tests::fixture;
        let directory = tempfile::tempdir().unwrap();
        let store = fullmag_session::SessionStore::open(directory.path().join("store")).unwrap();
        for (reason, converged) in [(fullmag_ir::StageStopReason::Torque, true),
            (fullmag_ir::StageStopReason::Energy, true), (fullmag_ir::StageStopReason::MaxSteps, false)] {
            let (record, entry) = fixture(reason, converged);
            store.cas().put(&serde_json::to_vec(&record).unwrap()).unwrap();
            let mut producer = task(fullmag_session::FmsTaskLifecycle::Succeeded);
            producer.attempt_id = Some(record.attempt_id.clone());
            producer.ownership_epoch = Some(record.ownership_epoch);
            producer.resolved_input_fingerprint = record.resolved_input_fingerprint.clone();
            producer.artifact_ids = vec![entry.artifact_id.clone()];
            let run = fullmag_session::FmsRunCatalog {
                schema_version: "fms.run_catalog.v1".into(), run_id: record.run_id.clone(),
                revision: 1, updated_at: chrono::Utc::now(), tasks: vec![producer],
            };
            let catalog = fullmag_session::FmsArtifactCatalog {
                schema_version: "fms.artifact_catalog.v1".into(), run_id: record.run_id.clone(),
                revision: 1, updated_at: chrono::Utc::now(), entries: vec![entry],
            };
            let final_state = fullmag_application::MagnetizationStateArtifact {
                step: 7, time_s: 0.0, solver_dt_s: 0.0, space_fingerprint: "layout".into(),
                layout: json!({"grid_cells": [1,1,1]}), provenance: json!({}),
                values: vec![[0.0,0.0,1.0]], native_state_snapshot: None, native_node_map: None,
            };
            let output = VerifiedOutput {
                task_id: "task".into(), attempt_id: "attempt".into(), ownership_epoch: 1,
                task_order: 0, step_id: record.step_id.clone(), case_id: "default".into(), object_ref: record.state_object_ref.clone(),
                data_kind: "state".into(), accepted_state_ref: Some(record.source.clone()),
                decoded: fullmag_application::DecodedStudyArtifact::MagnetizationState(final_state.clone()), completion: None,
            };
            let order = std::collections::BTreeMap::from([("task".into(), 0)]);
            assert_eq!(terminal_completion_from_pinned_artifact(&store, &run, &catalog, &order,
                &output, &final_state), Some(record.completion));
            for change in 0..10 {
                let mut run = run.clone();
                let mut catalog = catalog.clone();
                let mut output = output.clone();
                match change {
                    0 => catalog.entries.clear(), // legacy absence
                    1 => catalog.entries.push(catalog.entries[0].clone()), // ambiguous
                    2 => run.tasks[0].attempt_id = Some("foreign".into()),
                    3 => run.tasks[0].ownership_epoch = Some(2),
                    4 => output.object_ref = "f".repeat(64),
                    5 => run.tasks[0].lifecycle = fullmag_session::FmsTaskLifecycle::Running,
                    6 => run.tasks[0].lifecycle = fullmag_session::FmsTaskLifecycle::Cancelled,
                    7 => run.tasks[0].lifecycle = fullmag_session::FmsTaskLifecycle::Failed,
                    8 => run.tasks[0].resolved_input_fingerprint = Some("f".repeat(64)),
                    _ => output.accepted_state_ref.as_mut().unwrap().id.clock_digest = format!("sha256:{}", "f".repeat(64)),
                }
                assert!(terminal_completion_from_pinned_artifact(&store, &run, &catalog, &order,
                    &output, &final_state).is_none(), "change {change} must fail closed");
            }
        }
    }

    #[test]
    fn accepted_run_lifecycle_keeps_the_live_workspace_open() {
        for status in ["completed", "failed", "cancelled", "waiting_for_solve"] {
            assert_eq!(session_status_after_projection(status), "awaiting_command");
        }
        for status in ["running", "waiting_for_compute"] {
            assert_eq!(session_status_after_projection(status), status);
        }
    }

    #[test]
    fn catalog_status_is_fail_closed_for_failed_or_cancelled_tasks() {
        assert_eq!(
            catalog_status(&[task(fullmag_session::FmsTaskLifecycle::Running)]),
            "running"
        );
        assert_eq!(
            catalog_status(&[task(fullmag_session::FmsTaskLifecycle::Cancelled)]),
            "cancelled"
        );
        assert_eq!(
            catalog_status(&[task(fullmag_session::FmsTaskLifecycle::Failed)]),
            "failed"
        );
        assert_eq!(
            catalog_status(&[task(fullmag_session::FmsTaskLifecycle::Succeeded)]),
            "completed"
        );
    }

    fn preclaim_cancelled_fixture() -> (
        tempfile::TempDir,
        fullmag_session::SessionStore,
        ProjectionContext,
        fullmag_session::FmsRunCatalog,
    ) {
        preclaim_cancelled_scene_fixture(None)
    }

    fn preclaim_cancelled_scene_fixture(authored: Option<&fullmag_authoring::SceneDocument>) -> (
        tempfile::TempDir,
        fullmag_session::SessionStore,
        ProjectionContext,
        fullmag_session::FmsRunCatalog,
    ) {
        accepted_projection_fixture(authored, &["step:run", "step:run-2"], true)
    }

    fn prelaunch_failed_fixture() -> (
        tempfile::TempDir,
        fullmag_session::SessionStore,
        ProjectionContext,
        fullmag_session::FmsRunCatalog,
        std::path::PathBuf,
        String,
    ) {
        prelaunch_failed_fixture_with_chain(true)
    }

    fn prelaunch_failed_fixture_with_chain(serial_completion_chain: bool) -> (
        tempfile::TempDir,
        fullmag_session::SessionStore,
        ProjectionContext,
        fullmag_session::FmsRunCatalog,
        std::path::PathBuf,
        String,
    ) {
        use fullmag_application::{
            AttemptId, OwnershipEpoch, ResourceBudget, ResourceKind, ResourceLease, RunId,
            TaskClaim, TaskId, WorkerCommand, WorkerCommandEnvelope, WorkerCommandInbox,
        };

        let (directory, store, context, mut catalog) = accepted_projection_fixture_with_chain(
            None,
            &["step:run", "step:run-2", "step:run-3"],
            false,
            serial_completion_chain,
            "run-cancel",
        );
        let task = &mut catalog.tasks[0];
        task.lifecycle = fullmag_session::FmsTaskLifecycle::Failed;
        task.observation = Some(fullmag_session::FmsObservationState::Disconnected);
        task.attempt_id = Some("attempt-prelaunch".into());
        task.ownership_epoch = Some(1);
        task.resource_id = Some("resource-prelaunch".into());
        catalog.revision += 1;
        store.commit_run_catalog(&catalog).unwrap();

        let claim = TaskClaim {
            run_id: RunId::parse(context.run_id.clone()).unwrap(),
            task_id: TaskId::parse(catalog.tasks[0].task_id.clone()).unwrap(),
            attempt_id: AttemptId::parse("attempt-prelaunch").unwrap(),
            ownership_epoch: OwnershipEpoch::INITIAL,
            lease: ResourceLease::new(
                "resource-prelaunch",
                ResourceKind::Cpu,
                ResourceBudget {
                    cpu_millis: 1,
                    memory_bytes: 1,
                    gpu_memory_bytes: 0,
                    storage_bytes: 1,
                },
            )
            .unwrap(),
        };
        let start = WorkerCommandEnvelope {
            schema_version: fullmag_application::TERMINAL_WORKER_PROTOCOL_SCHEMA.into(),
            message_id: "start-prelaunch".into(),
            sequence: 1,
            claim: claim.identity(),
            command: WorkerCommand::Start,
        };
        let mut inbox = WorkerCommandInbox::new(&claim);
        inbox.receive(&start, |_| Ok(())).unwrap();
        let record = fullmag_session::FmsWorkerInboxRecord::new(
            serde_json::to_value(inbox.checkpoint()).unwrap(),
        )
        .unwrap();
        let inbox_path = record.relative_path().unwrap();
        let inbox_absolute = store.root().join(&inbox_path);
        std::fs::create_dir_all(inbox_absolute.parent().unwrap()).unwrap();
        std::fs::write(&inbox_absolute, serde_json::to_vec_pretty(&record).unwrap()).unwrap();

        let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &claim.run_id,
            &fullmag_application::ProjectId::parse("project-cancel").unwrap(),
        )
        .unwrap();
        let plan = accepted.lowered.steps[0].execution_plan.as_ref().unwrap();
        let identity = json!({
            "schema_version": "fullmag.accepted_worker_execution.v1",
            "claim": claim,
            "start_message_id": start.message_id,
            "start_sequence": start.sequence,
            "case_id": "default",
            "plan_fingerprint": fullmag_session::canonical_json_sha256(
                &serde_json::to_value(plan).unwrap(),
            ),
        });
        let attempt = store
            .root()
            .join("runs")
            .join(&context.run_id)
            .join("worker-attempts")
            .join(&catalog.tasks[0].task_id)
            .join("attempt-prelaunch")
            .join("epoch-1");
        std::fs::create_dir_all(&attempt).unwrap();
        std::fs::write(
            attempt.join("worker_execution_started.v1.json"),
            serde_json::to_vec(&json!({ "identity": identity.clone() })).unwrap(),
        )
        .unwrap();
        std::fs::write(
            attempt.join("worker_prelaunch_failed.v1.json"),
            serde_json::to_vec(&json!({
                "identity": identity,
                "error": "project storage preparation failed",
            }))
            .unwrap(),
        )
        .unwrap();

        (directory, store, context, catalog, attempt, inbox_path)
    }

    fn accepted_projection_fixture(
        authored: Option<&fullmag_authoring::SceneDocument>, step_ids: &[&str], cancel: bool,
    ) -> (tempfile::TempDir, fullmag_session::SessionStore, ProjectionContext, fullmag_session::FmsRunCatalog) {
        accepted_projection_fixture_with_chain(authored, step_ids, cancel, false, "run-cancel")
    }

    fn accepted_projection_fixture_with_chain(
        authored: Option<&fullmag_authoring::SceneDocument>,
        step_ids: &[&str],
        cancel: bool,
        serial_completion_chain: bool,
        run_id: &str,
    ) -> (
        tempfile::TempDir,
        fullmag_session::SessionStore,
        ProjectionContext,
        fullmag_session::FmsRunCatalog,
    ) {
        use fullmag_application::{ProjectEnvelope, ProjectId, ProjectSnapshot, RequestedExecution,
            RequestedResourceBudget, RunId, RunIntent, RunSpecification, StudyId, StudyReference};
        use fullmag_authoring::{PrimitiveStageNode, StudyDiscretizationReference,
            StudyExecutionProfileReference, StudyModelReference, StudyPipelineDocument,
            StudyPipelineNode, StudyPipelineNodeSource, StudyPlan, StudyPlanMigrationDefaults,
            StudyPrimitiveStageKind, StudySolverConfigReference};
        use fullmag_plan::{StudyProblemCatalog, StudyProblemCatalogEntry};

        let directory = tempfile::tempdir().unwrap();
        let store = fullmag_session::SessionStore::open(directory.path().join("store")).unwrap();
        let mut definition = ProjectEnvelope::blank(ProjectId::parse("project-cancel").unwrap(), "Cancel").unwrap();
        if let Some(authored) = authored {
            // Reproduce the historical writer: immutable definition contains
            // the derived profile, while RunIntent pins the authored scene.
            let mut effective = authored.clone();
            effective.study.execution_profile = Some(fullmag_application::legacy_live_execution_profile());
            definition.replace_scene(fullmag_application::RawJsonEnvelope::from_value(
                serde_json::to_value(effective).unwrap()).unwrap()).unwrap();
            definition.definition.revision = authored.revision;
            definition.rewrite_known_fields().unwrap();
        }
        let mut study = StudyPlan::from_pipeline("study-cancel", 1, &StudyPipelineDocument {
            version: "study_pipeline.v2".into(),
            nodes: step_ids.iter().map(|id|
                StudyPipelineNode::Primitive(PrimitiveStageNode {
                    id: (*id).into(), label: "Run".into(), enabled: true, notes: None,
                    source: Some(StudyPipelineNodeSource::UiAuthored),
                    stage_kind: StudyPrimitiveStageKind::Run,
                    payload: [("until_seconds".into(), json!("1e-9"))].into_iter().collect(),
                })).collect(),
        }, &StudyPlanMigrationDefaults {
            model: StudyModelReference { model_id: "model:one".into(), version: "v1".into() },
            solver_config: StudySolverConfigReference { preset_id: "solver:default".into(), version: "v1".into() },
            discretization: StudyDiscretizationReference { recipe_id: "mesh:default".into(), version: "v1".into() },
            execution_profile: StudyExecutionProfileReference { profile_id: "exec:auto".into(), version: "v1".into() },
        }).unwrap();
        if serial_completion_chain {
            study.schema_version = fullmag_authoring::STUDY_PLAN_SCHEMA_VERSION.into();
            for index in 1..study.steps.len() {
                study.steps[index].completion_dependencies =
                    vec![study.steps[index - 1].step_id.clone()];
            }
            study.validate().unwrap();
        }
        if !cancel {
            // Declare the scalar port before the immutable Study/RunIntent is
            // hashed. Run's legacy authored default has no explicit outputs.
            for step in &mut study.steps {
                step.outputs.push(fullmag_authoring::StudyOutputPort {
                    port_id: "energy".into(), data_kind: fullmag_authoring::StudyPortDataKind::Scalar,
                });
            }
            study.validate().unwrap();
        }
        let problem_catalog = StudyProblemCatalog::from_entries(&study, study.steps.iter().map(|step| {
            let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
            if serial_completion_chain {
                // Keep the prelaunch regression at a tiny, exact 2x2x2 = 8 cell domain.
                problem.backend_policy.discretization_hints.as_mut().unwrap()
                    .fdm.as_mut().unwrap().cell = [100e-9, 10e-9, 3e-9];
            }
            StudyProblemCatalogEntry::from_step(step, problem)
        }).collect()).unwrap();
        let context = ProjectionContext {
            session_id: "session-cancel".into(), run_id: run_id.into(), session_epoch: 4,
            scene_revision: authored.map_or(9, |scene| scene.revision),
            execution_input: authored.map(|scene| crate::live_execution_binding::input_identity(scene).unwrap()),
            api_instance_id: "api-cancel".into(),
            allow_api_instance_rebind: false,
        };
        let mut specification = RunSpecification::new(
            ProjectSnapshot::from_envelope(&definition).unwrap(),
            StudyReference {
                study_id: StudyId::parse("study-cancel").unwrap(), plan_version: study.schema_version.clone(),
                plan_sha256: study.canonical_sha256().unwrap(),
            }, fullmag_session::canonical_json_sha256(&serde_json::to_value(&problem_catalog).unwrap()),
            json!({"live_workspace": {"api_instance_id": context.api_instance_id, "session_id": context.session_id,
                "session_epoch": context.session_epoch, "scene_revision": context.scene_revision,
                "command_id": "live-preparation-mesh-command"}}),
            RequestedExecution { backend: "fdm".into(), device: "cpu".into(), precision: "double".into(),
                mode: "strict".into(), minimum_resources: Some(RequestedResourceBudget {
                    cpu_millis: 100, memory_bytes: 1, gpu_memory_bytes: 0, storage_bytes: 1,
                }) },
        );
        specification.run_id = RunId::parse(context.run_id.clone()).unwrap();
        if let Some(identity) = context.execution_input.as_ref() {
            specification.parameters["live_workspace"]["execution_input"] = serde_json::to_value(identity).unwrap();
        }
        crate::run_intent_persistence::commit_validated_run_intent(&store,
            &RunIntent::new("submit-cancel", specification), &definition, &study, &problem_catalog,
            &std::collections::BTreeMap::new()).unwrap();
        let catalog = crate::run_intent_persistence::materialize_accepted_run_catalog(
            &store, &context.run_id, &ProjectId::parse("project-cancel").unwrap()).unwrap();
        let application_root = directory.path().join("application-state");
        std::fs::create_dir(&application_root).unwrap();
        let ledger = fullmag_session::host_resource_ledger::HostResourceLedger::initialize_for_application(&application_root,
            directory.path().join("host-ledger"), fullmag_session::host_resource_ledger::HostResourceLedgerPolicy {
                schema_version: fullmag_session::host_resource_ledger::HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1.into(),
                host_id: "host-cancel".into(), topology_sha256: "a".repeat(64), revision: 1, owner_epoch: 1,
                total_budget: fullmag_session::FmsResourceBudget {
                    cpu_millis: 1000, memory_bytes: 1024, gpu_memory_bytes: 0, storage_bytes: 1024,
                }, gpu_vram_bytes_by_uuid: Default::default(), allowed_cpu_ids: Default::default(),
            }).unwrap();
        for task in catalog.tasks.iter().filter(|_| cancel) {
            let revision = store.read_run_catalog(&context.run_id).unwrap().unwrap().revision;
            let cancellation_id = format!("cancel-live-{}", fullmag_session::hex_sha256(
                format!("stop-command\0{}\0{}", context.run_id, task.task_id).as_bytes(),
            ));
            store.request_task_cancellation_intent(&context.run_id, &task.task_id,
                &cancellation_id, revision, "operator cancelled before claim").unwrap();
            assert!(ledger.project_unclaimed_task_cancellation(&store, &context.run_id, &task.task_id).unwrap());
        }
        let catalog = store.read_run_catalog(&context.run_id).unwrap().unwrap();
        if cancel { assert_eq!(catalog.revision, 5); }
        (directory, store, context, catalog)
    }

    fn pending_cursor(context: &ProjectionContext, projection: &DurableProjection) -> ProjectionCursor {
        ProjectionCursor {
            preparation_key: projection.preparation_key.clone(),
            api_instance_id: context.api_instance_id.clone(), session_id: context.session_id.clone(),
            session_epoch: context.session_epoch, scene_revision: context.scene_revision,
            execution_input_sha256: context.execution_input.as_ref().map(|v| v.sha256.clone()),
            run_id: context.run_id.clone(), run_revision: projection.run_catalog_revision,
            artifact_revision: projection.artifact_catalog_revision, status: projection.status,
            solver_profile_identity: projection.solver_profile.as_ref().map(profile_content_identity).transpose().unwrap(),
            solver_profile_provenance_key: projection.solver_profile_meta.as_ref().map(|meta| {
                (
                    meta.task_id.clone(),
                    meta.attempt_id.clone(),
                    meta.ownership_epoch,
                    meta.stage_sequence,
                )
            }),
            active_limit_approval: projection.active_limit_approval.clone(),
            latest_state_order: projection.latest_state_order,
            latest_output_identity: projection.latest_output_identity.clone(),
            live_observation_identity: projection.live_observation_identity.clone(),
            live_observation_sequence: projection.live_observation_sequence,
            live_magnetization_sequence: projection.live_magnetization_sequence,
            live_field_sequence: projection.live_field_sequence,
            live_modal_progress_identity: projection.live_modal_progress_identity.clone(),
            live_modal_progress_sequence: projection.live_modal_progress_sequence,
            stage_execution: projection.pending_stages.as_ref().unwrap_or(&projection.stage_execution).clone(),
            stage_journal_details: projection.stage_journal_details.clone(),
            stage_journal_pending: projection.stage_journal_pending, stage_journal_identity: projection.stage_journal_identity.clone(),
            stage_journal_retry_after: Some(Instant::now() + Duration::from_secs(30)),
            stage_journal_retry_delay: Duration::from_secs(30),
            recovered_modal_solution_set_id: projection.recovered_modal_solution_set_id.clone(),
            solutions_commit_revision: projection.solutions_commit_revision.clone(),
        }
    }

    fn succeeded_projection_fixture() -> (tempfile::TempDir, fullmag_session::SessionStore, ProjectionContext,
        fullmag_session::FmsRunCatalog) {
        use fullmag_session::*;
        let (directory, store, context, mut catalog) = accepted_projection_fixture(None,
            &["step:run", "step:run-2", "step:run-3"], false);
        let mut artifacts = FmsArtifactCatalog { schema_version: FMS_ARTIFACT_CATALOG_SCHEMA.into(),
            run_id: context.run_id.clone(), revision: 1, updated_at: chrono::Utc::now(), entries: vec![] };
        for (index, task) in catalog.tasks.iter_mut().enumerate() {
            let step_id = ["step:run", "step:run-2", "step:run-3"][index];
            task.lifecycle = FmsTaskLifecycle::Succeeded;
            task.attempt_id = Some(format!("attempt-{index}")); task.ownership_epoch = Some(1);
            let bytes = fullmag_application::encode_study_scalar_artifact("E_total", "J", index as f64, 4, 4e-12).unwrap();
            let digest = store.cas().put(&bytes).unwrap();
            let output_id = format!("energy-{index}"); let manifest_id = format!("manifest-{index}");
            let manifest = FmsStudyOutputManifest { schema_version: FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V1.into(),
                run_id: context.run_id.clone(), task_id: task.task_id.clone(), step_id: step_id.into(),
                attempt_id: task.attempt_id.clone().unwrap(), ownership_epoch: 1,
                accepted_state_ref: None, observation_source: None,
                outputs: vec![FmsStudyOutputManifestEntry { port_id: "energy".into(), case_id: "default".into(),
                    data_kind: "scalar".into(), codec_id: fullmag_application::STUDY_SCALAR_CODEC_ID.into(),
                    codec_version: fullmag_application::STUDY_SCALAR_CODEC_VERSION.into(), artifact_id: output_id.clone(),
                    object_ref: digest.clone(), content_sha256: digest.clone() }] };
            manifest.validate().unwrap();
            let manifest_digest = store.cas().put(&serde_json::to_vec(&manifest).unwrap()).unwrap();
            for (artifact_id, kind, object_ref, study_output) in [
                (output_id.clone(), "scalar", digest, Some(FmsStudyArtifactOutput {
                    step_id: step_id.into(), port_id: "energy".into(), case_id: "default".into() })),
                (manifest_id.clone(), "study_output_manifest", manifest_digest, None),
            ] {
                artifacts.entries.push(FmsArtifactCatalogEntry { logical_path: format!("outputs/{artifact_id}.json"),
                    artifact_id, task_id: task.task_id.clone(), attempt_id: task.attempt_id.clone().unwrap(),
                    ownership_epoch: 1, artifact_type: kind.into(), content_sha256: object_ref.clone(),
                    object_ref: Some(object_ref), status: FmsArtifactStatus::Published, required: true, study_output });
            }
            task.artifact_ids = vec![output_id, manifest_id];
        }
        catalog.revision += 1; store.commit_run_catalog(&catalog).unwrap();
        artifacts.validate().unwrap();
        // Static published fixture, like the exact-step continuation tests.
        std::fs::write(store.root().join(format!("runs/{}/artifact_catalog.json", context.run_id)),
            serde_json::to_vec(&artifacts).unwrap()).unwrap();
        let accepted = fullmag_runtime_control::load_accepted_study_snapshot(&store,
            &fullmag_application::RunId::parse(context.run_id.clone()).unwrap(),
            &fullmag_application::ProjectId::parse("project-cancel").unwrap()).unwrap();
        assert!(accepted.lowered.steps.iter().all(|step| step.outputs.iter().any(|port|
            port.port_id == "energy" && port.data_kind == fullmag_authoring::StudyPortDataKind::Scalar)));
        (directory, store, context, catalog)
    }

    #[tokio::test]
    async fn accepted_terminal_stats_override_or_fill_typed_total_energy_summary() {
        let (_directory, store, context, catalog) = succeeded_projection_fixture();
        let projection = load_durable_projection_with_journal(
            store.root(),
            &context,
            None,
            &mut None,
            &mut |store, catalog, previous| {
                let _writer = store.write_transaction().unwrap();
                load_stage_journal_details(store, catalog, previous)
            },
        )
        .unwrap()
        .unwrap();
        assert!(projection.latest_total_energy.is_some());

        let stats = fullmag_runner::StepStats {
            step: 1,
            time: 0.0,
            dt: 0.0,
            e_ex: 1.2e-22,
            e_demag: -2.2e-22,
            e_ext: 3.2e-23,
            e_ani: 4.2e-23,
            e_dmi: -5.2e-23,
            e_rotated_dmi: 6.2e-23,
            e_total: -8.45818845777564e-22,
            ..Default::default()
        };
        let final_task_id =
            fullmag_session::task_id_for_study_step(&context.run_id, "step:run-3").unwrap();
        let final_task = catalog
            .tasks
            .iter()
            .find(|task| task.task_id == final_task_id)
            .unwrap();
        let identity = crate::types::AcceptedLiveScalarIdentity {
            run_id: context.run_id.clone(),
            task_id: final_task.task_id.clone(),
            step_id: "step:run-3".into(),
            case_id: "default".into(),
            attempt_id: final_task.attempt_id.clone().unwrap(),
            ownership_epoch: final_task.ownership_epoch.unwrap(),
        };

        for keep_typed_energy in [false, true] {
            let mut candidate = projection.clone();
            if !keep_typed_energy {
                candidate.latest_total_energy = None;
            }
            candidate.terminal_stats = Some((stats.clone(), identity.clone()));

            let state = projection_workspace(&context).await;
            apply_projection(&state, &context, candidate).await.unwrap();
            let current = state.current_live_state.read().await;
            let run = current.as_ref().unwrap().run.as_ref().unwrap();
            assert_eq!(run.final_time, Some(0.0));
            assert_eq!(run.final_e_ex, Some(stats.e_ex));
            assert_eq!(run.final_e_demag, Some(stats.e_demag));
            assert_eq!(run.final_e_ext, Some(stats.e_ext));
            assert_eq!(run.final_e_ani, Some(stats.e_ani));
            assert_eq!(run.final_e_dmi, Some(stats.e_dmi));
            assert_eq!(run.final_e_rotated_dmi, Some(stats.e_rotated_dmi));
            assert_eq!(run.final_e_total, Some(stats.e_total));
        }
    }

    fn terminal_scalar_stats_entry(
        store: &fullmag_session::SessionStore,
        record: &crate::accepted_field_materialization_worker::TerminalScalarStatsRecord,
    ) -> fullmag_session::FmsArtifactCatalogEntry {
        let artifact_id = format!(
            "accepted-terminal-scalar-{}",
            fullmag_session::canonical_json_sha256(&json!({
                "run": &record.run_id,
                "task": &record.task_id,
                "step": &record.step_id,
                "attempt": &record.attempt_id,
                "epoch": record.ownership_epoch,
                "source": &record.source,
                "state": &record.state_object_ref,
            }))
        );
        let bytes = serde_json::to_vec(record).unwrap();
        let object_ref = store.cas().put(&bytes).unwrap();
        fullmag_session::FmsArtifactCatalogEntry {
            logical_path: format!(
                "outputs/{}/{}/accepted-terminal-scalar-stats.v1.json",
                record.task_id, record.attempt_id
            ),
            artifact_id,
            task_id: record.task_id.clone(),
            attempt_id: record.attempt_id.clone(),
            ownership_epoch: record.ownership_epoch,
            artifact_type: crate::accepted_field_materialization_worker::TERMINAL_SCALAR_ARTIFACT_TYPE.into(),
            content_sha256: object_ref.clone(),
            object_ref: Some(object_ref),
            status: fullmag_session::FmsArtifactStatus::Published,
            required: false,
            study_output: None,
        }
    }

    fn terminal_scalar_pin_fixture() -> (
        tempfile::TempDir,
        fullmag_session::SessionStore,
        fullmag_session::FmsRunCatalog,
        fullmag_session::FmsArtifactCatalog,
        std::collections::BTreeMap<String, usize>,
        VerifiedOutput,
        fullmag_application::MagnetizationStateArtifact,
        crate::accepted_field_materialization_worker::TerminalScalarStatsRecord,
    ) {
        use fullmag_session::*;

        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let (completion, _) =
            crate::accepted_field_materialization_worker::completion_tests::fixture(
                fullmag_ir::StageStopReason::Torque,
                true,
            );
        let stats = fullmag_runner::StepStats {
            step: completion.clock.accepted_step,
            time: completion.clock.time_seconds,
            dt: completion.solver_dt_s,
            e_total: -1.0e-22,
            ..Default::default()
        };
        let record = crate::accepted_field_materialization_worker::TerminalScalarStatsRecord {
            schema_version: "accepted_terminal_scalar_stats.v1".into(),
            run_id: completion.run_id.clone(),
            task_id: completion.task_id.clone(),
            step_id: completion.step_id.clone(),
            attempt_id: completion.attempt_id.clone(),
            ownership_epoch: completion.ownership_epoch,
            source: completion.source.clone(),
            state_object_ref: completion.state_object_ref.clone(),
            stats,
        };
        let entry = terminal_scalar_stats_entry(&store, &record);

        let mut producer = task(FmsTaskLifecycle::Succeeded);
        producer.attempt_id = Some(record.attempt_id.clone());
        producer.ownership_epoch = Some(record.ownership_epoch);
        producer.artifact_ids = vec![entry.artifact_id.clone()];
        let run_catalog = FmsRunCatalog {
            schema_version: FMS_RUN_CATALOG_SCHEMA.into(),
            run_id: record.run_id.clone(),
            revision: 1,
            updated_at: chrono::Utc::now(),
            tasks: vec![producer],
        };
        let artifact_catalog = FmsArtifactCatalog {
            schema_version: FMS_ARTIFACT_CATALOG_SCHEMA.into(),
            run_id: record.run_id.clone(),
            revision: 1,
            updated_at: chrono::Utc::now(),
            entries: vec![entry],
        };
        let task_order = std::collections::BTreeMap::from([(record.task_id.clone(), 0)]);
        let final_state = fullmag_application::MagnetizationStateArtifact {
            step: record.stats.step,
            time_s: record.stats.time,
            solver_dt_s: record.stats.dt,
            space_fingerprint: "layout".into(),
            layout: json!({}),
            provenance: json!({}),
            values: vec![[0.0, 0.0, 1.0]],
            native_state_snapshot: None,
            native_node_map: None,
        };
        let output = VerifiedOutput {
            task_id: "task".into(), attempt_id: "attempt".into(), ownership_epoch: 1,
            task_order: 0,
            step_id: record.step_id.clone(),
            case_id: "default".into(),
            object_ref: record.state_object_ref.clone(),
            data_kind: "state".into(),
            accepted_state_ref: Some(record.source.clone()),
            decoded: fullmag_application::DecodedStudyArtifact::MagnetizationState(
                final_state.clone(),
            ),
            completion: None,
        };
        (
            directory,
            store,
            run_catalog,
            artifact_catalog,
            task_order,
            output,
            final_state,
            record,
        )
    }

    #[test]
    fn terminal_stats_pin_requires_the_exact_succeeded_attempt_and_final_state() {
        let (
            _directory,
            store,
            run_catalog,
            artifact_catalog,
            task_order,
            output,
            final_state,
            record,
        ) = terminal_scalar_pin_fixture();
        let qualified = terminal_stats_from_pinned_artifact(
            &store,
            &run_catalog,
            &artifact_catalog,
            &task_order,
            &output,
            &final_state,
        )
        .expect("exact terminal stats record must be accepted");
        assert_eq!(qualified.0.e_total, record.stats.e_total);
        assert_eq!(qualified.1.attempt_id, record.attempt_id);

        let mutations = [
            "missing pin",
            "duplicate pin",
            "foreign task attempt",
            "foreign task epoch",
            "foreign state object",
            "foreign source clock",
            "wrong stats clock",
            "nonphysical stats",
        ];
        for (mutation, label) in mutations.into_iter().enumerate() {
            let mut run = run_catalog.clone();
            let mut artifacts = artifact_catalog.clone();
            let mut candidate_output = output.clone();
            match mutation {
                0 => artifacts.entries.clear(),
                1 => {
                    let duplicate = artifacts.entries[0].clone();
                    artifacts.entries.push(duplicate);
                }
                2 => run.tasks[0].attempt_id = Some("foreign-attempt".into()),
                3 => run.tasks[0].ownership_epoch = Some(record.ownership_epoch + 1),
                4 => candidate_output.object_ref = "f".repeat(64),
                5 => candidate_output
                    .accepted_state_ref
                    .as_mut()
                    .unwrap()
                    .id
                    .clock_digest = format!("sha256:{}", "e".repeat(64)),
                6 => {
                    let mut malformed = record.clone();
                    malformed.stats.step += 1;
                    artifacts.entries[0] = terminal_scalar_stats_entry(&store, &malformed);
                }
                _ => {
                    let mut malformed = record.clone();
                    malformed.stats.kind = fullmag_quantities::StepDataKind::SolverProgress;
                    artifacts.entries[0] = terminal_scalar_stats_entry(&store, &malformed);
                }
            }
            assert!(
                terminal_stats_from_pinned_artifact(
                    &store,
                    &run,
                    &artifacts,
                    &task_order,
                    &candidate_output,
                    &final_state,
                )
                .is_none(),
                "{label} mutation must fail closed"
            );
        }
    }

    #[test]
    fn journal_busy_does_not_block_three_qualified_completed_stages_and_same_cursor_enrichment() {
        let (_directory, store, context, catalog) = succeeded_projection_fixture();
        let mut cache = None;
        let projection = load_durable_projection_with_journal(store.root(), &context, None, &mut cache,
            &mut |store, catalog, previous| {
                let _writer = store.write_transaction().unwrap();
                load_stage_journal_details(store, catalog, previous)
            }).unwrap().unwrap();
        assert_eq!(projection.status, "completed");
        assert_eq!(session_status_after_projection(projection.status), "awaiting_command");
        assert_eq!(projection.latest_total_energy.as_ref().unwrap().value_si, 2.0);
        assert!(projection.stage_journal_pending);
        assert_eq!(projection.stage_execution.stages.len(), 3);
        assert!(projection.stage_execution.stages.iter().all(|stage|
            stage.status == crate::types::StageLifecycleState::Completed && stage.completed_at_unix_ms.is_none()));
        let mut cursor = pending_cursor(&context, &projection);
        assert!(load_durable_projection_with_journal(store.root(), &context, Some(&cursor), &mut cache,
            &mut |_, _, _| panic!("metadata backoff must be respected")).unwrap().is_none());
        cursor.stage_journal_retry_after = Some(Instant::now());
        let enriched = load_durable_projection_with_journal(store.root(), &context, Some(&cursor), &mut cache,
            &mut |_, catalog, _| Ok(StageJournalCapture { pending: false,
                details: catalog.tasks.iter().map(|task| (task.task_id.clone(), CachedStageJournalDetails {
                    resource_id: task.resource_id.clone(),
                    genesis_digest: task.coordinator_genesis.as_ref().map(|g| g.checkpoint_sha256.clone()),
                    run_id: catalog.run_id.clone(), input_fingerprint: task.input_fingerprint.clone(),
                    attempt_id: task.attempt_id.clone(), ownership_epoch: task.ownership_epoch,
                    lifecycle: task.lifecycle, watermark: task.coordinator_watermark,
                    details: StageJournalDetails { started_at_unix_ms: Some(1000), completed_at_unix_ms: Some(2000), reason: None },
                })).collect() })).unwrap().unwrap();
        assert!(!enriched.stage_journal_pending);
        assert_eq!(enriched.run_catalog_revision, catalog.revision);
        assert!(enriched.stage_execution.stages.iter().all(|stage| stage.completed_at_unix_ms == Some(2000)));
        assert_eq!(enriched.status, "completed");
    }

    #[test]
    fn projected_problem_borrows_the_cached_run_and_exact_step() {
        let (_directory, store, context, _catalog) =
            accepted_projection_fixture(None, &["step:first", "step:second"], false);
        let mut cache = None;
        load_durable_projection(store.root(), &context, None, &mut cache).unwrap().unwrap();
        let study = cache.as_deref().unwrap();
        let entry = study.catalog.entries().iter()
            .find(|entry| entry.step_id() == "step:second").unwrap();
        let lookup = |run: &str, step: &str| accepted_runtime_problem(Some(study), run, step);
        assert!(std::ptr::eq(
            lookup(&context.run_id, "step:second").unwrap(),
            entry.problem(),
        ));
        assert!(lookup("another-run", "step:second").is_none());
        assert!(lookup(&context.run_id, "step:missing").is_none());
        assert!(accepted_runtime_problem(None, &context.run_id, "step:second").is_none());
    }

    #[test]
    fn metadata_backoff_keeps_active_same_catalog_live_sequence_fresh() {
        let (_directory, store, context, mut catalog) = accepted_projection_fixture(None, &["step:run"], false);
        let task = &mut catalog.tasks[0]; task.lifecycle = fullmag_session::FmsTaskLifecycle::Running;
        task.attempt_id = Some("attempt-live".into()); task.ownership_epoch = Some(1);
        catalog.revision += 1; store.commit_run_catalog(&catalog).unwrap();
        let task = &catalog.tasks[0];
        let dir = store.root().join("runs").join(&context.run_id).join("worker-attempts")
            .join(&task.task_id).join("attempt-live/epoch-1");
        std::fs::create_dir_all(&dir).unwrap();
        let write_header = |sequence| std::fs::write(dir.join(crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_FILE),
            serde_json::to_vec(&crate::accepted_study_worker::AcceptedLiveObservationHeader {
                schema_version: crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_SCHEMA.into(),
                run_id: context.run_id.clone(), task_id: task.task_id.clone(), step_id: "step:run".into(),
                attempt_id: "attempt-live".into(), ownership_epoch: 1, realization: "fdm_cpu".into(),
                sequence, written_at_unix_ms: 1000 + sequence,
                stats: Some(fullmag_runner::StepStats { step: sequence, time: sequence as f64 * 1e-12,
                    dt: 1e-12, ..Default::default() }), hysteresis_progress: None, operation_progress: None, magnetization: None,
            }).unwrap()).unwrap();
        write_header(1);
        let mut cache = None;
        let first = load_durable_projection_with_journal(store.root(), &context, None, &mut cache,
            &mut |store, catalog, previous| {
                let _writer = store.write_transaction().unwrap(); load_stage_journal_details(store, catalog, previous)
            }).unwrap().unwrap();
        assert_eq!(first.live_observation_sequence, Some(1));
        let cursor = pending_cursor(&context, &first);
        write_header(2);
        let second = load_durable_projection_with_journal(store.root(), &context, Some(&cursor), &mut cache,
            &mut |_, _, _| panic!("metadata reader must not run before its deadline")).unwrap().unwrap();
        assert_eq!(second.run_catalog_revision, first.run_catalog_revision);
        assert_eq!(second.live_observation_sequence, Some(2));
        assert_eq!(second.stage_execution.stages[0].applied_step, Some(2));
        assert!(second.stage_journal_pending);
        assert!(!second.stage_journal_attempted);
    }

    async fn projection_workspace(context: &ProjectionContext) -> Arc<AppState> {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        state.current_live_session_epoch.store(context.session_epoch, std::sync::atomic::Ordering::Release);
        let mut scene = crate::router_v2::handlers::sessions::create::create_empty_scene_document(
            &serde_json::from_value(json!({"name":"Projection", "backend":"fdm", "device":"cpu", "precision":"double"})).unwrap(),
        ).unwrap();
        scene.revision = context.scene_revision; scene.scene.id = context.session_id.clone();
        {
            let mut current = state.current_live_state.write().await;
            let snapshot = current.as_mut().unwrap();
            snapshot.session.session_id = context.session_id.clone(); snapshot.session.run_id = context.run_id.clone();
            snapshot.session.status = "running".into(); snapshot.scene_document = Some(scene);
            snapshot.run = Some(serde_json::from_value(json!({"run_id":context.run_id,
                "session_id":context.session_id,"status":"running","total_steps":3,"artifact_dir":""})).unwrap());
        }
        state
    }

    #[test]
    fn live_view_continuity_retry_rejects_cached_workspace_for_prior_attempt() {
        let current = json!({
            "accepted_task_id": "task", "accepted_attempt_id": "new", "accepted_ownership_epoch": 2
        });
        assert!(workspace_matches_projection_attempt(&current, "task", "new", 2));
        assert!(!workspace_matches_projection_attempt(&current, "task", "old", 2));
        assert!(!workspace_matches_projection_attempt(&current, "task", "new", 1));
        assert!(!workspace_matches_projection_attempt(&current, "other", "new", 2));
        assert!(!workspace_matches_projection_attempt(&json!({}), "task", "new", 2));
    }

    #[test]
    fn live_view_continuity_retains_only_the_admitted_inputs_own_attempt_and_domain() {
        let header: crate::accepted_study_worker::AcceptedLiveObservationHeader =
            serde_json::from_value(json!({
                "schema_version": crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_SCHEMA,
                "run_id": "run", "task_id": "task", "step_id": "dynamics", "attempt_id": "second",
                "ownership_epoch": 2, "realization": "fdm_gpu", "sequence": 1, "written_at_unix_ms": 1
            })).unwrap();
        let workspace = json!({"preparation_id": "prep", "plan_fingerprint": "plan"});
        let field = json!({
            "provenance": {"source_kind": "accepted_step_output_initial_state",
                "target_attempt": {"run_id": "run", "task_id": "task", "step_id": "dynamics",
                                   "attempt_id": "second", "ownership_epoch": 2},
                "preparation_id": "prep", "plan_fingerprint": "plan"},
            "observation_frame": {"domain_generation_id": "grid"}
        });
        assert!(displays_current_step_input(&field, &workspace, &header, "grid"));
        assert!(!displays_current_step_input(&field, &workspace, &header, "other-grid"));
        for (pointer, value) in [
            ("/provenance/target_attempt/run_id", json!("other")),
            ("/provenance/target_attempt/task_id", json!("other")),
            ("/provenance/target_attempt/step_id", json!("other")),
            ("/provenance/target_attempt/attempt_id", json!("first")),
            ("/provenance/target_attempt/ownership_epoch", json!(1)),
            ("/provenance/preparation_id", json!("other")),
            ("/provenance/plan_fingerprint", json!("other")),
        ] {
            let mut wrong = field.clone();
            *wrong.pointer_mut(pointer).unwrap() = value;
            assert!(!displays_current_step_input(&wrong, &workspace, &header, "grid"), "{pointer}");
        }
    }

    #[tokio::test]
    async fn live_view_continuity_busy_preparation_publication_keeps_m_but_invalid_proof_clears_it() {
        let (_directory, store, context, _catalog) =
            accepted_projection_fixture(None, &["step:run"], false);
        let state = projection_workspace(&context).await;
        let field = json!({"values": [[1.0, 0.0, 0.0]], "provenance": {"source": "prepared"}});
        state.current_live_state.write().await.as_mut().unwrap()
            .latest_fields.insert("m".into(), field.clone());
        let reader = store.read_transaction().unwrap();
        let conflict = store.write_transaction().err().unwrap().context("commit stage receipt");
        let pending = crate::live_scene_preparation::preparation_publication_error(conflict);
        assert_eq!(pending.code.as_deref(), Some("accepted_projection_store_pending"));
        assert_eq!(pending.status, axum::http::StatusCode::SERVICE_UNAVAILABLE);
        drop(reader);
        invalidate_rejected_preparation(&state, &context, &pending).await.unwrap();
        assert_eq!(state.current_live_state.read().await.as_ref().unwrap().latest_fields.get("m"),
                   Some(&field));
        let io = crate::live_scene_preparation::preparation_publication_error(
            anyhow::Error::new(std::io::Error::from_raw_os_error(12)),
        );
        assert_eq!(io.code.as_deref(), Some("accepted_projection_store_pending"));
        invalidate_rejected_preparation(&state, &context, &io).await.unwrap();
        assert_eq!(state.current_live_state.read().await.as_ref().unwrap().latest_fields.get("m"),
                   Some(&field));
        let corrupt = crate::live_scene_preparation::preparation_publication_error(
            anyhow::anyhow!("session store writer is busy"),
        );
        assert_eq!(corrupt.status, axum::http::StatusCode::CONFLICT);
        invalidate_rejected_preparation(&state, &context, &corrupt).await.unwrap();
        assert!(state.current_live_state.read().await.as_ref().unwrap().latest_fields.get("m").is_none());
    }

    #[tokio::test]
    async fn live_view_continuity_keeps_prepared_m_only_on_transient_receipt_read_failure() {
        let (_directory, _store, context, _catalog) =
            accepted_projection_fixture(None, &["step:run"], false);
        let state = projection_workspace(&context).await;
        let field = json!({"values": [[1.0, 0.0, 0.0]], "provenance": {"source": "prepared"}});
        state.current_live_state.write().await.as_mut().unwrap()
            .latest_fields.insert("m".into(), field.clone());
        for (failure, keep) in [
            (std::io::Error::from_raw_os_error(12), true),
            (std::io::Error::from(std::io::ErrorKind::InvalidData), false),
        ] {
            let error = cached_domain_read_error(anyhow::Error::new(failure).context("reading receipt"),
                axum::http::StatusCode::CONFLICT, "accepted_projection_stage_receipt_invalid",
                "stage preparation receipt");
            invalidate_rejected_preparation(&state, &context, &error).await.unwrap();
            let current = state.current_live_state.read().await;
            assert_eq!(current.as_ref().unwrap().latest_fields.get("m"), keep.then_some(&field));
        }
    }

    #[tokio::test]
    async fn live_view_continuity_keeps_chart_rows_until_the_new_accepted_sample() {
        use fullmag_session::*;
        let (_directory, store, context, mut catalog) =
            accepted_projection_fixture(None, &["step:run"], false);
        let task = &mut catalog.tasks[0];
        task.lifecycle = fullmag_session::FmsTaskLifecycle::Running;
        task.readiness = FmsTaskReadiness::Ready;
        task.attempt_id = Some("attempt-live".into());
        task.ownership_epoch = Some(1);
        task.resource_id = Some("worker-cpu".into());
        let now = chrono::Utc::now();
        let lease = FmsResourceLease {
            schema_version: FMS_RESOURCE_LEASE_SCHEMA.into(), resource_id: "worker-cpu".into(),
            kind: FmsResourceKind::Cpu,
            budget: FmsResourceBudget { cpu_millis: 100, memory_bytes: 1024, gpu_memory_bytes: 0, storage_bytes: 1024 },
            run_id: context.run_id.clone(), task_id: task.task_id.clone(), attempt_id: "attempt-live".into(),
            ownership_epoch: 1, lease_token: "lease-live".into(), state: FmsResourceLeaseState::Active,
            acquired_at: now, heartbeat_at: now, heartbeat_sequence: 0, released_at: None, host_launch_binding: None,
        };
        catalog.revision += 1;
        store.commit_run_catalog(&catalog).unwrap();
        store.commit_resource_lease(&lease).unwrap();
        let projection = load_durable_projection(store.root(), &context, None, &mut None)
            .unwrap().unwrap();
        let successor = projection.active_scalar_series.as_ref().unwrap().clone();
        let previous = crate::types::AcceptedLiveScalarIdentity {
            task_id: "task-previous".into(),
            step_id: "step:previous".into(),
            attempt_id: "attempt-previous".into(),
            ..successor.clone()
        };
        let mut state = projection_workspace(&context).await;
        Arc::get_mut(&mut state).unwrap().submit_store_root = Some(store.root().to_owned());
        let previous_revision = {
            let mut current = state.current_live_state.write().await;
            let snapshot = current.as_mut().unwrap();
            assert!(crate::session::select_current_accepted_scalar_series(
                snapshot, &context.run_id, Some(&previous),
            ));
            let stats = fullmag_runner::StepStats { step: 8, time: 8e-12, dt: 1e-12, ..Default::default() };
            crate::session::apply_current_live_accepted_scalar_row(snapshot, &previous,
                crate::types::ScalarRow::from_accepted_stats(&stats)).unwrap();
            snapshot.scalar_revision
        };
        apply_projection(&state, &context, projection).await.unwrap();
        {
            let current = state.current_live_state.read().await;
            let snapshot = current.as_ref().unwrap();
            assert_eq!(snapshot.scalar_revision, previous_revision);
            assert_eq!(snapshot.scalar_rows[0].step, 8);
            assert_eq!(snapshot.latest_scalar_source.as_ref().unwrap().series.as_ref().unwrap().identity, previous);
        }

        let dir = store.root().join("runs").join(&context.run_id).join("worker-attempts")
            .join(&successor.task_id).join("attempt-live/epoch-1");
        std::fs::create_dir_all(&dir).unwrap();
        let plan = fullmag_plan::plan(&fullmag_ir::ProblemIR::bootstrap_example()).unwrap();
        let layout = fullmag_runner::study_magnetization_layout_for_plan(&plan).unwrap();
        let fullmag_ir::BackendPlanIR::Fdm(fdm) = &plan.backend_plan else {
            panic!("the projection fixture must use a regular FDM domain");
        };
        let count = fdm.grid.cells.iter().map(|axis| *axis as usize).product::<usize>();
        let field = [0.0_f64, 1.0, 0.0].into_iter().flat_map(f64::to_le_bytes)
            .collect::<Vec<_>>().repeat(count);
        let field_name = "live_observation_m.2.f64le";
        std::fs::write(dir.join(field_name), &field).unwrap();
        let header = crate::accepted_study_worker::AcceptedLiveObservationHeader {
            schema_version: crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_SCHEMA.into(),
            run_id: context.run_id.clone(), task_id: successor.task_id.clone(),
            step_id: successor.step_id.clone(), attempt_id: successor.attempt_id.clone(),
            ownership_epoch: successor.ownership_epoch, realization: "fdm_cpu".into(),
            sequence: 2, written_at_unix_ms: 1001,
            stats: Some(fullmag_runner::StepStats { step: 1, time: 9e-12, dt: 1e-12, ..Default::default() }),
            hysteresis_progress: None,
            operation_progress: None,
            magnetization: Some(crate::accepted_study_worker::AcceptedLiveMagnetizationRef {
                sequence: 2,
                source_step: 1,
                source_time_s: 9e-12,
                solver_dt_s: 1e-12,
                sample_count: count as u64,
                file_name: field_name.into(),
                content_sha256: fullmag_application::study_artifact_content_sha256(&field),
                space_fingerprint: fullmag_application::study_state_layout_sha256(&layout).unwrap(),
                layout,
                active_support_mask: None,
                fem_local_node_map: None,
                fields: Vec::new(),
            }),
        };
        // The API's first poll happens after a newer magnetization-only frame
        // has already replaced the ordinary observation header.
        let mut retained = header.clone();
        retained.sequence = 1;
        retained.written_at_unix_ms = 1000;
        retained.stats.as_mut().unwrap().step = 0;
        retained.stats.as_mut().unwrap().time = 8e-12;
        let retained_reference = retained.magnetization.as_mut().unwrap();
        retained_reference.sequence = 1;
        retained_reference.source_step = 0;
        retained_reference.source_time_s = 8e-12;
        retained_reference.file_name = "live_observation_m.1.f64le".into();
        let mut retained_bytes = field.repeat(3);
        retained_bytes[..8].copy_from_slice(&1.0_f64.to_le_bytes());
        for (index, quantity_id) in ["H_demag", "H_ex"].into_iter().enumerate() {
            retained_reference.fields.push(crate::accepted_study_worker::AcceptedLiveFieldRef {
                quantity_id: quantity_id.into(),
                n_comp: 3,
                value_offset: (count * 3 * (index + 1)) as u64,
                value_count: (count * 3) as u64,
                spatial_kind: None,
            });
        }
        retained_reference.content_sha256 =
            fullmag_application::study_artifact_content_sha256(&retained_bytes);
        std::fs::write(dir.join(&retained_reference.file_name), retained_bytes).unwrap();
        let retained_header_path = dir.join(crate::accepted_study_worker::ACCEPTED_LIVE_FIELDS_FILE);
        std::fs::write(dir.join(crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_FILE),
            serde_json::to_vec(&header).unwrap()).unwrap();
        // A worker may advance the companion after the API reads the main header.
        let mut future = retained.clone();
        future.sequence = 3;
        future.magnetization.as_mut().unwrap().sequence = 3;
        std::fs::write(&retained_header_path, serde_json::to_vec(&future).unwrap()).unwrap();
        let skewed = load_durable_projection(store.root(), &context, None, &mut None)
            .unwrap().unwrap();
        assert!(skewed.retained_live_fields.is_none());
        assert!(skewed.live_field_sequence.is_none());

        std::fs::write(&retained_header_path, serde_json::to_vec(&retained).unwrap()).unwrap();
        let projection = load_durable_projection(store.root(), &context, None, &mut None)
            .unwrap().unwrap();
        // A later completed task wins even while an earlier observation is fresh.
        let mut concurrent = projection.clone();
        let (_, _, _, _, _, mut completed, _, _) = terminal_scalar_pin_fixture();
        completed.task_order = concurrent.live_observation.as_ref().unwrap().0 + 1;
        concurrent.latest_state_order = Some(completed.task_order);
        concurrent.latest_state = Some(completed);
        assert!(concurrent.preferred_live_observation().is_none());
        concurrent.latest_state = None; // unchanged catalog, no artifact decoded
        assert!(concurrent.preferred_live_observation().is_none());
        apply_projection(&state, &context, concurrent).await.unwrap();
        {
            let current = state.current_live_state.read().await;
            let snapshot = current.as_ref().unwrap();
            assert_eq!(snapshot.scalar_revision, previous_revision);
            assert_eq!(snapshot.scalar_rows.last().unwrap().step, 8);
            assert_eq!(snapshot.latest_scalar_source.as_ref().unwrap().series.as_ref().unwrap().identity, previous);
        }
        assert!(projection.preferred_live_observation().is_some());
        {
            // The private candidate already owns this String. A second snapshot
            // clone would allocate a different buffer while the first is live.
            let mut candidate = state.current_live_state.read().await.as_ref().unwrap().clone();
            assert!(!candidate.session.session_id.is_empty());
            let session_id_storage = candidate.session.session_id.as_ptr();
            for (observation, include_m) in [
                (projection.preferred_live_observation().unwrap(), true),
                (projection.retained_live_fields.as_ref().unwrap(), false),
            ] {
                publish_accepted_live_observation_fields(
                    &mut candidate, &context, observation, include_m,
                ).unwrap();
                assert_eq!(candidate.session.session_id.as_ptr(), session_id_storage);
            }
            assert_eq!(candidate.latest_fields.get("m").unwrap()["source_step"], 1);
            assert_eq!(candidate.latest_fields.get("H_demag").unwrap()["source_step"], 0);
        }

        // A scalar-only ordinary header can be the first observation the API
        // reads after the worker has retained a field-bearing frame. Keep the
        // retained quantities when they belong to this attempt and precede
        // the ordinary header's sequence.
        let mut scalar_only_header = header.clone();
        scalar_only_header.sequence += 1;
        scalar_only_header.written_at_unix_ms += 1;
        scalar_only_header.stats.as_mut().unwrap().step = 2;
        scalar_only_header.stats.as_mut().unwrap().time = 10e-12;
        scalar_only_header.magnetization = None;
        std::fs::write(
            dir.join(crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_FILE),
            serde_json::to_vec(&scalar_only_header).unwrap(),
        ).unwrap();
        let mut future_after_scalar_only = retained.clone();
        future_after_scalar_only.sequence = scalar_only_header.sequence + 1;
        future_after_scalar_only.magnetization.as_mut().unwrap().sequence += 1;
        std::fs::write(
            &retained_header_path,
            serde_json::to_vec(&future_after_scalar_only).unwrap(),
        ).unwrap();
        let future_after_scalar_only_projection = load_durable_projection(
            store.root(), &context, None, &mut None,
        ).unwrap().unwrap();
        assert!(future_after_scalar_only_projection.retained_live_fields.is_none());
        assert!(future_after_scalar_only_projection.live_field_sequence.is_none());

        std::fs::write(&retained_header_path, serde_json::to_vec(&retained).unwrap()).unwrap();
        let scalar_only_projection = load_durable_projection(
            store.root(), &context, None, &mut None,
        ).unwrap().unwrap();
        assert_eq!(scalar_only_projection.live_observation_sequence, Some(scalar_only_header.sequence));
        assert!(scalar_only_projection.live_magnetization_sequence.is_none());
        let retained = scalar_only_projection.retained_live_fields.as_ref()
            .expect("the first scalar-only projection keeps the latest retained fields");
        assert_eq!(retained.header.magnetization.as_ref().unwrap().sequence, 1);
        assert_eq!(scalar_only_projection.live_field_sequence, Some(1));

        let mut scalar_only_state = projection_workspace(&context).await;
        Arc::get_mut(&mut scalar_only_state).unwrap().submit_store_root = Some(store.root().to_owned());
        apply_projection(&scalar_only_state, &context, scalar_only_projection).await.unwrap();
        {
            let current = scalar_only_state.current_live_state.read().await;
            let snapshot = current.as_ref().unwrap();
            for quantity_id in ["H_demag", "H_ex"] {
                let field = snapshot.latest_fields.get(quantity_id)
                    .expect("retained field is published on the first scalar-only projection");
                assert_eq!(field["source_step"], 0);
                assert_eq!(field["provenance"]["sequence"], 1);
            }
        }

        std::fs::write(
            dir.join(crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_FILE),
            serde_json::to_vec(&header).unwrap(),
        ).unwrap();

        let writer_store = SessionStore::open_existing(store.root()).unwrap();
        let writer = writer_store.write_transaction().unwrap();
        assert!(store.read_transaction().is_err());
        let release_writer = async {
            // Simulate a durable publisher spanning multiple short contention
            // retries. The API transition must remain usable while it waits.
            tokio::time::sleep(Duration::from_millis(300)).await;
            let transition = tokio::time::timeout(
                Duration::from_millis(500),
                state.current_live_session_transition.lock(),
            ).await.expect("publication must not hold the API transition while waiting for the store");
            let revision = state.current_live_state.read().await.as_ref().unwrap().scalar_revision;
            assert_eq!(revision, previous_revision);
            drop(transition);
            drop(writer);
        };
        let (result, ()) = tokio::join!(apply_projection(&state, &context, projection), release_writer);
        result.unwrap();
        assert!(writer_store.write_transaction().is_ok(), "publication retained the read fence");
        let current = state.current_live_state.read().await;
        let snapshot = current.as_ref().unwrap();
        assert!(snapshot.scalar_revision > previous_revision);
        assert_eq!(snapshot.scalar_rows.len(), 1);
        assert_eq!(snapshot.scalar_rows[0].step, 1);
        let visible_m = snapshot.latest_fields.get("m").unwrap().clone();
        assert_eq!(visible_m["source_step"], 1);
        assert_eq!(visible_m["provenance"]["sequence"], 2);
        assert_eq!(visible_m["values"][0], json!([0.0, 1.0, 0.0]));
        for quantity_id in ["H_demag", "H_ex"] {
            let field = snapshot.latest_fields.get(quantity_id).expect("retained live field");
            assert!(crate::session::latest_field_source_is_qualified(snapshot, quantity_id, field));
            assert_eq!(field["source_step"], 0);
            assert_eq!(field["source_time_seconds"], 8e-12);
            assert_eq!(field["provenance"]["sequence"], 1);
            assert_ne!(field["observation_frame"], visible_m["observation_frame"]);
        }
        assert_eq!(
            visible_m["observation_frame"],
            serde_json::to_value(snapshot.scalar_rows[0].observation_frame.as_ref().unwrap()).unwrap(),
        );
        assert_eq!(snapshot.latest_scalar_source.as_ref().unwrap().series.as_ref().unwrap().identity, successor);
        let visible_revision = snapshot.scalar_revision;
        drop(current);

        // A header read before the worker exits cannot supersede the last
        // verified row if its attempt is no longer active at the final swap.
        let mut newer = header;
        newer.sequence += 1;
        newer.stats = Some(fullmag_runner::StepStats {
            step: 2, time: 10e-12, dt: 1e-12, ..Default::default()
        });
        std::fs::write(dir.join(crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_FILE),
            serde_json::to_vec(&newer).unwrap()).unwrap();
        let stale = load_durable_projection(store.root(), &context, None, &mut None)
            .unwrap().unwrap();
        catalog.tasks[0].lifecycle = FmsTaskLifecycle::Stopping;
        catalog.tasks[0].ownership_epoch = Some(2);
        catalog.revision += 1;
        store.commit_run_catalog(&catalog).unwrap();
        assert!(apply_projection(&state, &context, stale).await.is_err());
        let current = state.current_live_state.read().await;
        assert_eq!(current.as_ref().unwrap().scalar_revision, visible_revision);
        assert_eq!(current.as_ref().unwrap().latest_fields.get("m"), Some(&visible_m));
    }

    #[tokio::test]
    async fn live_view_continuity_terminal_inspection_progress_does_not_require_an_active_worker() {
        let (_directory, store, context, _) = succeeded_projection_fixture();
        let mut projection = load_durable_projection(store.root(), &context, None, &mut None)
            .unwrap().unwrap();
        let progress = fullmag_runner::AntennaOperationProgress {
            phase: fullmag_runner::AntennaOperationPhase::PublishingResult,
            completed_targets: 2, total_targets: 2, source_cells: 1, elapsed_seconds: 1.0,
        };
        projection.live_observation = Some((0, crate::accepted_study_worker::AcceptedLiveObservation {
            header: crate::accepted_study_worker::AcceptedLiveObservationHeader {
                schema_version: crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_SCHEMA.into(),
                run_id: context.run_id.clone(), task_id: "task-inspection".into(), step_id: "step-inspection".into(),
                attempt_id: "attempt-completed".into(), ownership_epoch: 1, realization: "fem_cpu".into(),
                sequence: 1, written_at_unix_ms: 1000, stats: None, hysteresis_progress: None, magnetization: None,
                operation_progress: Some(progress),
            },
            magnetization_values: None, fields: Vec::new(),
        }));
        assert!(projection.preferred_live_observation().is_none());
        let state = projection_workspace(&context).await;
        apply_projection(&state, &context, projection).await.unwrap();
        let current = state.current_live_state.read().await;
        assert_eq!(current.as_ref().unwrap().run.as_ref().unwrap().status, "completed");
    }

    #[tokio::test]
    async fn qualified_terminal_core_publishes_awaiting_command_without_optional_end_times() {
        let (_directory, store, context, _) = succeeded_projection_fixture();
        let projection = load_durable_projection_with_journal(store.root(), &context, None, &mut None,
            &mut |store, catalog, previous| {
                let _writer = store.write_transaction().unwrap(); load_stage_journal_details(store, catalog, previous)
            }).unwrap().unwrap();
        let state = projection_workspace(&context).await;
        apply_projection(&state, &context, projection).await.unwrap();
        let current = state.current_live_state.read().await;
        let snapshot = current.as_ref().unwrap();
        assert_eq!(snapshot.run.as_ref().unwrap().status, "completed");
        assert_eq!(snapshot.session.status, "awaiting_command");
        assert_eq!(snapshot.runtime_status.code, "awaiting_command");
        let stages = snapshot.stage_execution.as_ref()
            .expect("terminal projection publishes stage execution");
        assert_eq!(stages.stages.len(), 3);
        assert!(stages.stages.iter().all(|stage|
            stage.status == crate::types::StageLifecycleState::Completed && stage.completed_at_unix_ms.is_none()));
    }

    #[tokio::test]
    async fn optional_journal_pending_does_not_bypass_publication_resource_cas() {
        let (_directory, store, context, _) = succeeded_projection_fixture();
        let projection = load_durable_projection_with_journal(store.root(), &context, None, &mut None,
            &mut |store, catalog, previous| {
                let _writer = store.write_transaction().unwrap(); load_stage_journal_details(store, catalog, previous)
            }).unwrap().unwrap();
        let state = projection_workspace(&context).await;
        // Pause deterministically at the first await AFTER publication_fence
        // capture. No global hook, scheduling race, sleeps, or fake fence.
        let display = state.current_display_selection.write().await;
        let mut publish = Box::pin(apply_projection(&state, &context, projection));
        std::future::poll_fn(|cx| {
            assert!(std::future::Future::poll(publish.as_mut(), cx).is_pending());
            std::task::Poll::Ready(())
        }).await;
        state.current_live_state.write().await.as_mut().unwrap().state_version += 1;
        drop(display);
        let error = publish.await.unwrap_err();
        assert_eq!(error.code.as_deref(), Some("accepted_projection_current_state_changed"));
        assert_eq!(state.current_live_state.read().await.as_ref().unwrap().run.as_ref().unwrap().status, "running");
    }

    #[test]
    fn journal_retry_is_bounded_and_identity_scoped() {
        let (_directory, store, context, _) = succeeded_projection_fixture();
        let projection = load_durable_projection_with_journal(store.root(), &context, None, &mut None,
            &mut |store, catalog, previous| {
                let _writer = store.write_transaction().unwrap(); load_stage_journal_details(store, catalog, previous)
            }).unwrap().unwrap();
        let cursor = pending_cursor(&context, &projection);
        let now = Instant::now();
        assert!(!journal_retry_due(&cursor, &cursor.stage_journal_identity, now));
        assert!(journal_retry_due(&cursor, "new-attempt-watermark", now));
        assert_eq!(journal_retry_schedule(Some(&cursor), &cursor.stage_journal_identity, true, true, now).1,
            Duration::from_secs(30));
        assert_eq!(journal_retry_schedule(Some(&cursor), "new-attempt-watermark", true, true, now).1,
            Duration::from_secs(1));
        assert_eq!(journal_retry_schedule(Some(&cursor), &cursor.stage_journal_identity, false, true, now),
            (None, Duration::ZERO));
    }

    #[tokio::test]
    async fn optional_snapshot_advance_publishes_prior_valid_fenced_core() {
        let (_directory, store, context, mut catalog) = accepted_projection_fixture(None, &["step:run"], false);
        catalog.tasks[0].lifecycle = fullmag_session::FmsTaskLifecycle::Running;
        catalog.tasks[0].attempt_id = Some("attempt-advancing".into());
        catalog.tasks[0].ownership_epoch = Some(1);
        catalog.revision += 1; store.commit_run_catalog(&catalog).unwrap();
        let projection = load_durable_projection_with_journal(store.root(), &context, None, &mut None,
            &mut |store, expected, previous| {
                let mut advanced = expected.clone(); advanced.revision += 1;
                advanced.tasks[0].lifecycle = fullmag_session::FmsTaskLifecycle::Stopping;
                store.commit_run_catalog(&advanced).unwrap();
                load_stage_journal_details(store, expected, previous)
            }).unwrap().unwrap();
        assert!(projection.stage_journal_pending);
        assert_eq!(projection.run_catalog_revision, catalog.revision);
        assert_eq!(projection.status, "running");
        let state = projection_workspace(&context).await;
        apply_projection(&state, &context, projection).await.unwrap();
        assert_eq!(state.current_live_state.read().await.as_ref().unwrap().run.as_ref().unwrap().status, "running");
    }

    #[test]
    fn successful_but_incomplete_or_corrupt_journal_is_not_optional_busy() {
        let (_directory, store, _context, mut catalog) = succeeded_projection_fixture();
        catalog.tasks[0].coordinator_watermark = Some(fullmag_session::FmsCoordinatorWatermark {
            command_sequence: 1, event_sequence: 1,
        });
        catalog.revision += 1; store.commit_run_catalog(&catalog).unwrap();
        // A successful empty scan cannot mark advertised history complete.
        assert!(load_stage_journal_details(&store, &catalog, None).is_err());
        let event_root = store.root().join(format!("runs/{}/coordinator_journal/event", catalog.run_id));
        std::fs::create_dir_all(&event_root).unwrap();
        std::fs::write(event_root.join("corrupt-event.json"), b"{}").unwrap();
        assert!(load_stage_journal_details(&store, &catalog, None).is_err());
    }

    #[test]
    fn mandatory_core_busy_is_not_optional_journal_pending() {
        let (_directory, store, context, _) = succeeded_projection_fixture();
        let _writer = store.write_transaction().unwrap();
        let result = load_durable_projection_with_journal(store.root(), &context, None, &mut None,
            &mut |_, _, _| panic!("optional reader cannot run without the mandatory core fence"));
        assert!(result.is_err());
    }

    #[test]
    fn accepted_stage_projection_counts_only_catalog_backed_execution_tasks() {
        let (_directory, store, context, mut catalog) =
            accepted_projection_fixture(None, &["step:run", "step:run-2"], false);
        let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &fullmag_application::RunId::parse(context.run_id.clone()).unwrap(),
            &fullmag_application::ProjectId::parse("project-cancel").unwrap(),
        )
        .unwrap();
        assert_eq!(accepted.lowered.steps.len(), 2);
        let step_id = accepted.lowered.steps[0].step_id.clone();
        let task_id = fullmag_session::task_id_for_study_step(&context.run_id, &step_id).unwrap();
        catalog.tasks.retain(|task| task.task_id == task_id);
        assert_eq!(catalog.tasks.len(), 1);
        catalog.tasks[0].lifecycle = fullmag_session::FmsTaskLifecycle::Running;

        let execution = build_stage_execution(
            &accepted,
            &catalog.tasks,
            None,
            &[],
            &StageJournalDetailsCache::new(),
            "running",
        )
        .unwrap();

        assert_eq!(execution.total_stages, 1);
        assert_eq!(execution.active_stage_index, Some(0));
        assert_eq!(execution.stages.len(), 1);
        assert_eq!(execution.stages[0].stage_id.as_deref(), Some(step_id.as_str()));
    }

    #[test]
    fn accepted_frequency_response_stage_is_visible_to_progress_reader() {
        use crate::types::StageLifecycleState;
        use fullmag_authoring::{StudyPrimitiveStageKind, StudyStepKind};
        use fullmag_session::FmsTaskLifecycle;

        let (_directory, store, context, mut catalog) = preclaim_cancelled_fixture();
        let mut accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &fullmag_application::RunId::parse(context.run_id).unwrap(),
            &fullmag_application::ProjectId::parse("project-cancel").unwrap(),
        )
        .unwrap();
        let step = &mut accepted.lowered.steps[0];
        step.kind = StudyStepKind::Primitive {
            stage_kind: StudyPrimitiveStageKind::FrequencyResponse,
        };
        let step_id = step.step_id.clone();
        let task_id = fullmag_session::task_id_for_study_step(&catalog.run_id, &step_id).unwrap();
        let task_index = catalog
            .tasks
            .iter()
            .position(|task| task.task_id == task_id)
            .unwrap();

        for (task_status, run_status, expected) in [
            (
                FmsTaskLifecycle::Running,
                "running",
                StageLifecycleState::Running,
            ),
            (
                FmsTaskLifecycle::Cancelled,
                "cancelled",
                StageLifecycleState::Cancelled,
            ),
        ] {
            catalog.tasks[task_index].lifecycle = task_status;
            let execution = build_stage_execution(
                &accepted,
                &catalog.tasks,
                None,
                &[],
                &StageJournalDetailsCache::new(),
                run_status,
            )
            .unwrap();
            let response = execution
                .stages
                .iter()
                .find(|stage| stage.kind.as_deref() == Some("frequency_response"))
                .expect("frequency response must match the public progress reader");
            assert_eq!(response.stage_id.as_deref(), Some(step_id.as_str()));
            assert_eq!(response.status, expected);
            assert_eq!(execution.stages.len(), 2);
            assert_eq!(execution.stages[1].kind, None);
        }
    }

    #[test]
    fn accepted_modal_stage_keeps_its_owner_kind_after_terminal_projection() {
        use crate::types::StageLifecycleState;
        use fullmag_authoring::{StudyPortDataKind, StudyPrimitiveStageKind, StudyStepKind};

        let (_directory, store, context, catalog) = succeeded_projection_fixture();
        let mut accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &fullmag_application::RunId::parse(context.run_id.as_str()).unwrap(),
            &fullmag_application::ProjectId::parse("project-cancel").unwrap(),
        )
        .unwrap();
        let step = &mut accepted.lowered.steps[0];
        step.kind = StudyStepKind::Primitive {
            stage_kind: StudyPrimitiveStageKind::Eigenmodes,
        };
        step.outputs = vec![fullmag_authoring::StudyOutputPort {
            port_id: fullmag_application::MODAL_EIGEN_OUTPUT_PORT.into(),
            data_kind: StudyPortDataKind::Artifact,
        }];
        let step_id = step.step_id.clone();

        let execution = build_stage_execution(
            &accepted,
            &catalog.tasks,
            None,
            &[],
            &StageJournalDetailsCache::new(),
            "completed",
        )
        .unwrap();

        let modal = execution
            .stages
            .iter()
            .find(|stage| stage.stage_id.as_deref() == Some(step_id.as_str()))
            .expect("accepted eigenmodes step must remain in the stage projection");
        assert_eq!(modal.kind.as_deref(), Some("eigenmodes"));
        assert_eq!(modal.status, StageLifecycleState::Completed);
        assert_eq!(execution.active_stage_index, None);
    }

    #[test]
    fn completed_modal_projection_selects_only_the_attempt_owned_generation() {
        use fullmag_authoring::{StudyPortDataKind, StudyPrimitiveStageKind, StudyStepKind};
        use fullmag_session::*;

        let (_directory, store, context, mut run) = succeeded_projection_fixture();
        let mut accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &fullmag_application::RunId::parse(context.run_id.clone()).unwrap(),
            &fullmag_application::ProjectId::parse("project-cancel").unwrap(),
        )
        .unwrap();
        let step = &mut accepted.lowered.steps[0];
        step.kind = StudyStepKind::Primitive {
            stage_kind: StudyPrimitiveStageKind::Eigenmodes,
        };
        step.outputs = vec![fullmag_authoring::StudyOutputPort {
            port_id: fullmag_application::MODAL_EIGEN_OUTPUT_PORT.into(),
            data_kind: StudyPortDataKind::Artifact,
        }];
        let step_id = step.step_id.clone();
        let task_id = task_id_for_study_step(&context.run_id, &step_id).unwrap();
        let task = run
            .tasks
            .iter_mut()
            .find(|task| task.task_id == task_id)
            .unwrap();
        task.artifact_ids.clear();
        let attempt_id = task.attempt_id.clone().unwrap();
        let epoch = task.ownership_epoch.unwrap();

        let attempt_root = store.root().join(format!(
            "runs/{}/worker-attempts/{}/{}/epoch-{epoch}",
            context.run_id, task_id, attempt_id,
        ));
        std::fs::create_dir_all(&attempt_root).unwrap();
        let analysis_root = attempt_root.join("analysis");
        let runtime_id = format!("runtime:modal:{attempt_id}:epoch-{epoch}");
        let payloads = std::collections::BTreeMap::from([
            (
                "eigen/dispersion.csv".to_owned(),
                b"sample_index,k_x_rad_per_m,frequency_hz\n0,0,1.0\n".to_vec(),
            ),
            (
                "eigen/dispersion/path.json".to_owned(),
                br#"{"schema_version":"eigen_dispersion_path.v1","samples":[]}"#.to_vec(),
            ),
            (
                "eigen/spectrum.v2.json".to_owned(),
                br#"{"schema_version":"eigen_spectrum.v2","samples":[]}"#.to_vec(),
            ),
            (
                "frequency_domain/manifest.v1.json".to_owned(),
                serde_json::to_vec(&json!({
                    "schema_version": "frequency_domain_manifest.v1",
                    "study_product": "modal_eigen",
                    "session_id": context.session_id,
                    "run_id": context.run_id,
                    "stage_id": step_id,
                    "stage_kind": "eigenmodes",
                    "scope_id": "scope:modal-eigen",
                    "runtime_id": runtime_id,
                    "requested_execution": {
                        "backend": "fem",
                        "device": "cpu",
                        "precision": "double",
                        "execution_mode": "strict",
                        "operator": "full_2x2"
                    }
                }))
                .unwrap(),
            ),
        ]);
        let owner = fullmag_runner::artifact_generation::PublicationOwner {
            run_id: context.run_id.clone(),
            stage_id: step_id.clone(),
            stage_kind: "eigenmodes".into(),
        };
        let commit = fullmag_runner::artifact_generation::publish_immutable(
            &analysis_root,
            Some(owner),
            payloads.clone(),
        )
        .unwrap();
        let commit_bytes = serde_json::to_vec_pretty(&commit).unwrap();
        let bundle_bytes = fullmag_application::encode_modal_eigen_bundle(
            &commit_bytes,
            &payloads,
            fullmag_application::MODAL_EIGEN_BUNDLE_MAX_BYTES,
        )
        .unwrap();
        let bundle_ref = store.cas().put(&bundle_bytes).unwrap();
        let output_id = "modal-output-0";
        let output_manifest_id = "modal-manifest-0";
        let output_manifest = FmsStudyOutputManifest {
            schema_version: FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V1.into(),
            run_id: context.run_id.clone(),
            task_id: task_id.clone(),
            step_id: step_id.clone(),
            attempt_id: attempt_id.clone(),
            ownership_epoch: epoch,
            accepted_state_ref: None,
            observation_source: None,
            outputs: vec![FmsStudyOutputManifestEntry {
                port_id: fullmag_application::MODAL_EIGEN_OUTPUT_PORT.into(),
                case_id: "default".into(),
                data_kind: "artifact".into(),
                codec_id: fullmag_application::MODAL_EIGEN_BUNDLE_CODEC_ID.into(),
                codec_version: fullmag_application::MODAL_EIGEN_BUNDLE_CODEC_VERSION.into(),
                artifact_id: output_id.into(),
                object_ref: bundle_ref.clone(),
                content_sha256: bundle_ref.clone(),
            }],
        };
        output_manifest.validate().unwrap();
        let output_manifest_bytes = serde_json::to_vec(&output_manifest).unwrap();
        let output_manifest_ref = store.cas().put(&output_manifest_bytes).unwrap();
        let artifacts = FmsArtifactCatalog {
            schema_version: FMS_ARTIFACT_CATALOG_SCHEMA.into(),
            run_id: context.run_id.clone(),
            revision: 1,
            updated_at: chrono::Utc::now(),
            entries: vec![
                FmsArtifactCatalogEntry {
                    logical_path: format!("outputs/{output_id}.bin"),
                    artifact_id: output_id.into(),
                    task_id: task_id.clone(),
                    attempt_id: attempt_id.clone(),
                    ownership_epoch: epoch,
                    artifact_type: "artifact".into(),
                    content_sha256: bundle_ref.clone(),
                    object_ref: Some(bundle_ref),
                    status: FmsArtifactStatus::Published,
                    required: true,
                    study_output: Some(FmsStudyArtifactOutput {
                        step_id: step_id.clone(),
                        port_id: fullmag_application::MODAL_EIGEN_OUTPUT_PORT.into(),
                        case_id: "default".into(),
                    }),
                },
                FmsArtifactCatalogEntry {
                    logical_path: format!("outputs/{output_manifest_id}.json"),
                    artifact_id: output_manifest_id.into(),
                    task_id: task_id.clone(),
                    attempt_id,
                    ownership_epoch: epoch,
                    artifact_type: "study_output_manifest".into(),
                    content_sha256: output_manifest_ref.clone(),
                    object_ref: Some(output_manifest_ref),
                    status: FmsArtifactStatus::Published,
                    required: true,
                    study_output: None,
                },
            ],
        };
        artifacts.validate().unwrap();
        run.tasks
            .iter_mut()
            .find(|task| task.task_id == task_id)
            .unwrap()
            .artifact_ids = artifacts.entries.iter().map(|entry| entry.artifact_id.clone()).collect();

        let store = Arc::new(store);
        let projected = completed_modal_eigen_root(
            &store,
            &accepted,
            &context,
            &run,
            Some(&artifacts),
            Some((fullmag_application::MODAL_EIGEN_BUNDLE_MAX_BYTES as u64) * 8),
        )
        .unwrap()
        .expect("succeeded accepted modal output should expose its attempt generation");
        assert_eq!(projected.analysis_root(), Some(analysis_root.as_path()));

        // Live runs record `minimum_resources.memory_bytes = 1` as a scheduler
        // floor while the worker lease carries the actual admitted RAM budget.
        {
            let task = run
                .tasks
                .iter_mut()
                .find(|task| task.task_id == task_id)
                .unwrap();
            task.coordinator_genesis = Some(fullmag_session::FmsCoordinatorGenesis {
                run_id: context.run_id.clone(),
                task_id: task_id.clone(),
                attempt_id: task.attempt_id.clone().unwrap(),
                ownership_epoch: epoch,
                lease_token: "lease-test-token".into(),
                lease_heartbeat_sequence: 0,
                checkpoint_sha256: "0".repeat(64),
                checkpoint: json!({
                    "claim": {
                        "lease": {
                            "budget": {
                                "memory_bytes": (fullmag_application::MODAL_EIGEN_BUNDLE_MAX_BYTES as u64) * 8
                            }
                        }
                    }
                }),
            });
        }
        let projected_with_sentinel_floor = completed_modal_eigen_root(
            &store,
            &accepted,
            &context,
            &run,
            Some(&artifacts),
            Some(1),
        )
        .unwrap()
        .expect("leased worker memory budget should satisfy projection reserve when minimum_resources is 1 byte");
        assert_eq!(
            projected_with_sentinel_floor.analysis_root(),
            Some(analysis_root.as_path())
        );

        let mut stage_execution = build_stage_execution(
            &accepted,
            &run.tasks,
            None,
            &[],
            &StageJournalDetailsCache::new(),
            "completed",
        )
        .unwrap();
        associate_completed_modal_manifest_ref(&mut stage_execution, &projected).unwrap();
        let modal_stage = stage_execution
            .stages
            .iter()
            .find(|stage| stage.stage_id.as_deref() == Some(step_id.as_str()))
            .expect("the verified modal owner must remain in the stage projection");
        assert_eq!(modal_stage.kind.as_deref(), Some("eigenmodes"));
        assert_eq!(modal_stage.status, crate::types::StageLifecycleState::Completed);
        assert_eq!(
            modal_stage.artifact_refs,
            vec![MODAL_FREQUENCY_DOMAIN_MANIFEST_PATH.to_owned()]
        );
    }

    #[tokio::test]
    async fn accepted_frequency_progress_reads_current_attempt_with_bootstrap_artifact_dir() {
        use crate::accepted_study_worker::frequency_response_lifecycle::PROGRESS_FILE;
        use crate::types::StageLifecycleState;
        use fullmag_session::FmsTaskLifecycle;

        let step_id = "step-response";
        let run_id = "run-live-response-progress";
        let (_directory, store, context, mut catalog) =
            accepted_projection_fixture_with_chain(None, &[step_id], false, false, run_id);
        let task_id = catalog.tasks[0].task_id.clone();
        catalog.tasks[0].attempt_id = Some("attempt-response".into());
        catalog.tasks[0].ownership_epoch = Some(2);
        let attempt_dir = store.root().join(format!(
            "runs/{run_id}/worker-attempts/{task_id}/attempt-response/epoch-2"
        ));
        std::fs::create_dir_all(&attempt_dir).unwrap();
        let frame_path = attempt_dir.join(PROGRESS_FILE);
        let mut frame = json!({
            "schema_version": "fullmag.accepted_frequency_response_progress.v1",
            "run_id": run_id, "task_id": task_id, "step_id": step_id,
            "attempt_id": "attempt-response", "ownership_epoch": 2,
            "sequence": 1, "frequency_count": 64, "metrics": {
                "completed_frequency_count": 5.0, "total_frequency_count": 64.0,
                "frequency_index": 5.0, "frequency_hz": 2e9,
                "iteration": 12.0, "relative_residual_l2_norm": 0.125
            }
        });
        std::fs::write(&frame_path, serde_json::to_vec(&frame).unwrap()).unwrap();

        let mut state = projection_workspace(&context).await;
        Arc::get_mut(&mut state).unwrap().submit_store_root = Some(store.root().to_owned());
        {
            let mut current = state.current_live_state.write().await;
            let snapshot = current.as_mut().unwrap();
            snapshot.run.as_mut().unwrap().artifact_dir =
                "/opt/fullmag/runtime-control/local-live/current/runs/run-docker-startup-test"
                    .into();
            let stage = crate::session::accepted_stage_record(
                step_id,
                Some("frequency_response".into()),
                StageLifecycleState::Running,
            );
            snapshot.stage_execution = Some(crate::session::accepted_stage_execution_state(
                vec![stage],
                crate::session::accepted_runtime_lifecycle_state("running"),
            ));
        }

        for (lifecycle, expected) in [
            (FmsTaskLifecycle::Running, "running"),
            (FmsTaskLifecycle::Cancelled, "cancelled"),
        ] {
            catalog.tasks[0].lifecycle = lifecycle;
            catalog.revision += 1;
            store.commit_run_catalog(&catalog).unwrap();
            let progress = read_current_accepted_frequency_progress(&state)
                .await
                .unwrap()
                .expect("bootstrap artifact path must preserve accepted progress");
            assert_eq!(progress.status, expected);
            assert_eq!(progress.total_frequency_count, 64);
            assert_eq!(progress.completed_frequency_count, 5);
            assert_eq!(progress.current_frequency_hz, Some(2e9));
        }

        frame["attempt_id"] = json!("attempt-stale");
        std::fs::write(&frame_path, serde_json::to_vec(&frame).unwrap()).unwrap();
        assert!(read_current_accepted_frequency_progress(&state)
            .await
            .is_err());

        catalog.tasks[0].lifecycle = FmsTaskLifecycle::Succeeded;
        catalog.revision += 1;
        store.commit_run_catalog(&catalog).unwrap();
        assert!(read_current_accepted_frequency_progress(&state)
            .await
            .unwrap()
            .is_none());
    }

    #[test]
    fn accepted_projection_preserves_compiled_stage_owner() {
        let (_directory, store, context, mut catalog) = preclaim_cancelled_fixture();
        let mut accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &fullmag_application::RunId::parse(context.run_id).unwrap(),
            &fullmag_application::ProjectId::parse("project-cancel").unwrap(),
        ).unwrap();
        let runtime_id = accepted.lowered.steps[0].step_id.clone();
        accepted.authored_stage_ids.insert(runtime_id.clone(), "authored-node".into());
        catalog.tasks.iter_mut().find(|task| {
            task.task_id == fullmag_session::task_id_for_study_step(
                accepted.run.specification.run_id.as_str(), &runtime_id,
            ).unwrap()
        }).unwrap().lifecycle = fullmag_session::FmsTaskLifecycle::Running;

        let projected = build_stage_execution(
            &accepted, &catalog.tasks, None, &[], &StageJournalDetailsCache::new(), "running",
        ).unwrap();
        assert_eq!(projected.active_stage_index, Some(0));
        assert_eq!(projected.stages[0].stage_id.as_deref(), Some(runtime_id.as_str()));
        assert_eq!(projected.stages[0].authored_stage_id.as_deref(), Some("authored-node"));
        assert!(projected.stages[1].authored_stage_id.is_none());
    }

    #[test]
    fn accepted_antenna_linkage_keeps_closed_loop_authored_and_runtime_ids_separate() {
        let (_directory, store, context, mut catalog) = preclaim_cancelled_fixture();
        let mut accepted = fullmag_runtime_control::load_accepted_study_snapshot(&store,
            &fullmag_application::RunId::parse(context.run_id).unwrap(),
            &fullmag_application::ProjectId::parse("project-cancel").unwrap()).unwrap();
        let step = &mut accepted.lowered.steps[0];
        let runtime_id = step.step_id.clone();
        step.kind = fullmag_authoring::StudyStepKind::ClosedLoopInspection {
            stage_id: "inspect_loop".into(), port_mode_id: "loop_port".into(), output_id: "loop_output".into(),
        };
        // Closed-loop linkage comes from its typed operation, without assuming
        // the runtime ID, label or a magnetic backend plan is the authored ID.
        step.execution_plan = None;
        for task in &mut catalog.tasks { task.lifecycle = fullmag_session::FmsTaskLifecycle::Succeeded; }
        let projected = build_stage_execution(&accepted, &catalog.tasks, None, &[],
            &std::collections::BTreeMap::new(), "completed").unwrap();
        assert_eq!(projected.stages[0].stage_id.as_deref(), Some(runtime_id.as_str()));
        assert_eq!(projected.stages[0].antenna_solve_stage_id.as_deref(), Some("inspect_loop"));
        assert_eq!(projected.stages[0].status, crate::types::StageLifecycleState::Completed);
        assert!(projected.stages[0].artifact_refs.is_empty());
        assert!(projected.stages[1].antenna_solve_stage_id.is_none());
        accepted.lowered.steps[0].kind = fullmag_authoring::StudyStepKind::RetainedCurrentFieldInspection {
            stage_id: "retained_h".into(), port_mode_id: "retained_port".into(), output_id: "retained_output".into(),
        };
        let retained = build_stage_execution(&accepted, &catalog.tasks, None, &[],
            &std::collections::BTreeMap::new(), "completed").unwrap();
        assert_eq!(retained.stages[0].stage_id.as_deref(), Some(runtime_id.as_str()));
        assert_eq!(retained.stages[0].antenna_solve_stage_id.as_deref(), Some("retained_h"));
        assert!(retained.stages[0].artifact_refs.is_empty());
        assert!(retained.stages[0].antenna_progress.is_none());
    }

    #[test]
    fn accepted_antenna_linkage_requires_primitive_kind_and_selected_typed_plan() {
        let (_directory, store, context, catalog) = preclaim_cancelled_fixture();
        let mut accepted = fullmag_runtime_control::load_accepted_study_snapshot(&store,
            &fullmag_application::RunId::parse(context.run_id).unwrap(),
            &fullmag_application::ProjectId::parse("project-cancel").unwrap()).unwrap();
        let step = &mut accepted.lowered.steps[0];
        step.kind = fullmag_authoring::StudyStepKind::Primitive {
            stage_kind: fullmag_authoring::StudyPrimitiveStageKind::AntennaFieldSolve,
        };
        let before = build_stage_execution(&accepted, &catalog.tasks, None, &[],
            &std::collections::BTreeMap::new(), "cancelled").unwrap();
        assert!(before.stages[0].antenna_solve_stage_id.is_none());
        accepted.lowered.steps[0].execution_plan.as_mut().unwrap().backend_plan =
            fullmag_ir::BackendPlanIR::AntennaFieldOnly(fullmag_ir::AntennaFieldOnlyPlanIR {
                schema_version: "antenna_field_only_plan.v1".into(), stage_id: "authored-inspection".into(),
                port_mode_id: "port".into(), source_object_id: "antenna".into(),
                source_mesh: fullmag_ir::MeshIR::default(), source_object_segments: Vec::new(), source_mesh_parts: Vec::new(),
                field_sampling: fullmag_ir::AntennaFieldSamplingPlanIR {
                    domain: fullmag_ir::FieldTargetIR::Global {}, carrier_kind: "fem_domain_mesh_asset".into(),
                    location: "node".into(), topology_digest: "a".repeat(64), positions_xyz_m: Vec::new(),
                    cells: fullmag_ir::FemConnectivityIR::empty(),
                },
            });
        let projected = build_stage_execution(&accepted, &catalog.tasks, None, &[],
            &std::collections::BTreeMap::new(), "cancelled").unwrap();
        assert_eq!(projected.stages[0].antenna_solve_stage_id.as_deref(), Some("authored-inspection"));
        accepted.lowered.steps[0].kind = fullmag_authoring::StudyStepKind::Primitive {
            stage_kind: fullmag_authoring::StudyPrimitiveStageKind::Run,
        };
        let unrelated = build_stage_execution(&accepted, &catalog.tasks, None, &[],
            &std::collections::BTreeMap::new(), "cancelled").unwrap();
        assert!(unrelated.stages[0].antenna_solve_stage_id.is_none());
    }

    #[test]
    fn accepted_stage_records_copy_only_current_attempt_journal_times() {
        let (_directory, store, context, mut catalog) = preclaim_cancelled_fixture();
        let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &fullmag_application::RunId::parse(context.run_id).unwrap(),
            &fullmag_application::ProjectId::parse("project-cancel").unwrap(),
        )
        .unwrap();
        let task = &mut catalog.tasks[0];
        task.lifecycle = fullmag_session::FmsTaskLifecycle::Succeeded;
        task.attempt_id = Some("attempt-timing".into());
        task.ownership_epoch = Some(1);
        let cached = CachedStageJournalDetails {
            resource_id: task.resource_id.clone(),
            genesis_digest: task.coordinator_genesis.as_ref().map(|g| g.checkpoint_sha256.clone()),
            run_id: catalog.run_id.clone(),
            input_fingerprint: task.input_fingerprint.clone(),
            attempt_id: task.attempt_id.clone(),
            ownership_epoch: task.ownership_epoch,
            lifecycle: task.lifecycle,
            watermark: task.coordinator_watermark,
            details: StageJournalDetails {
                reason: None,
                started_at_unix_ms: Some(2000),
                completed_at_unix_ms: Some(4000),
            },
        };
        let mut cache = [(task.task_id.clone(), cached)]
            .into_iter()
            .collect::<StageJournalDetailsCache>();
        let projected =
            build_stage_execution(&accepted, &catalog.tasks, None, &[], &cache, "completed")
                .unwrap();
        assert_eq!(projected.stages[0].started_at_unix_ms, Some(2000));
        assert_eq!(projected.stages[0].completed_at_unix_ms, Some(4000));
        assert!(projected.stages[1].started_at_unix_ms.is_none());
        cache.values_mut().next().unwrap().attempt_id = Some("old-attempt".into());
        let stale =
            build_stage_execution(&accepted, &catalog.tasks, None, &[], &cache, "completed")
                .unwrap();
        assert!(stale.stages[0].started_at_unix_ms.is_none());
        assert!(stale.stages[0].completed_at_unix_ms.is_none());
    }

    // Focused parser fixtures; production reads also validate the complete
    // journal stream and capture its exact catalog under a native shared fence.
    fn timing_task(
        lifecycle: fullmag_session::FmsTaskLifecycle,
    ) -> (
        fullmag_application::TaskRecord,
        fullmag_session::FmsTaskCatalogEntry,
    ) {
        use fullmag_application::{ResourceBudget, ResourceKind, ResourceLease, RunId, TaskRecord};
        let mut application =
            TaskRecord::new(RunId::parse("run-timing").unwrap(), "a".repeat(64)).unwrap();
        application.queue().unwrap();
        let claim = application
            .claim(
                ResourceLease::new(
                    "cpu-timing",
                    ResourceKind::Cpu,
                    ResourceBudget {
                        cpu_millis: 1000,
                        memory_bytes: 1024,
                        gpu_memory_bytes: 0,
                        storage_bytes: 1024,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        application.begin_running(&claim).unwrap();
        let mut catalog = task(lifecycle);
        catalog.task_id = application.task_id.as_str().into();
        catalog.attempt_id = Some(claim.attempt_id.as_str().into());
        catalog.ownership_epoch = Some(claim.ownership_epoch.value());
        (application, catalog)
    }

    fn timing_event(
        application: &fullmag_application::TaskRecord,
        event: fullmag_application::WorkerEvent,
        sequence: u64,
        timestamp_ms: i64,
    ) -> fullmag_session::FmsCoordinatorJournalEntry {
        use chrono::TimeZone;
        use fullmag_application::{
            CoordinatorCheckpoint, CoordinatorMessage, CoordinatorTransition, TaskLifecycle,
            WorkerEvent, WorkerEventEnvelope,
        };
        let claim = application.claim.as_ref().unwrap().clone();
        let mut task = application.clone();
        task.lifecycle = match &event {
            WorkerEvent::Completed { .. } => TaskLifecycle::Succeeded,
            WorkerEvent::Failed { .. } | WorkerEvent::Rejected { .. } => TaskLifecycle::Failed,
            WorkerEvent::Stopped => TaskLifecycle::Cancelled,
            _ => TaskLifecycle::Running,
        };
        let terminal = matches!(
            &event,
            WorkerEvent::Completed { .. }
                | WorkerEvent::Failed { .. }
                | WorkerEvent::Rejected { .. }
        );
        let message_id = format!("event-{sequence}");
        let transition = CoordinatorTransition {
            schema_version: fullmag_application::COORDINATOR_TRANSITION_SCHEMA.into(),
            checkpoint: CoordinatorCheckpoint {
                schema_version: fullmag_application::COORDINATOR_CHECKPOINT_SCHEMA.into(),
                task,
                claim: claim.clone(),
                command_sequence: 2,
                event_sequence: sequence,
            },
            message: CoordinatorMessage::Event(WorkerEventEnvelope {
                schema_version: fullmag_application::WORKER_PROTOCOL_SCHEMA.into(),
                message_id: message_id.clone(),
                sequence,
                claim: claim.identity(),
                event,
            }),
        };
        let payload = serde_json::to_value(transition).unwrap();
        fullmag_session::FmsCoordinatorJournalEntry {
            schema_version: fullmag_session::FMS_COORDINATOR_JOURNAL_SCHEMA.into(),
            entry_id: message_id,
            run_id: claim.run_id.as_str().into(),
            task_id: claim.task_id.as_str().into(),
            attempt_id: claim.attempt_id.as_str().into(),
            ownership_epoch: claim.ownership_epoch.value(),
            lease_token: claim.lease.lease_token.as_str().into(),
            direction: fullmag_session::FmsCoordinatorJournalDirection::Event,
            sequence,
            terminal,
            payload_sha256: fullmag_session::canonical_json_sha256(&payload),
            payload,
            created_at: chrono::Utc
                .timestamp_millis_opt(timestamp_ms)
                .single()
                .unwrap(),
        }
    }

    fn timing_command(
        application: &fullmag_application::TaskRecord,
        command: fullmag_application::WorkerCommand,
    ) -> fullmag_session::FmsCoordinatorJournalEntry {
        let mut entry = timing_event(
            application,
            fullmag_application::WorkerEvent::Started,
            2,
            1000,
        );
        let claim = application.claim.as_ref().unwrap();
        entry.direction = fullmag_session::FmsCoordinatorJournalDirection::Command;
        entry.entry_id = "command-2".into();
        entry.payload["checkpoint"]["task"]["lifecycle"] = serde_json::to_value(match &command {
            fullmag_application::WorkerCommand::Start => {
                fullmag_application::TaskLifecycle::Preparing
            }
            fullmag_application::WorkerCommand::Stop { .. } => {
                fullmag_application::TaskLifecycle::Stopping
            }
            _ => application.lifecycle,
        })
        .unwrap();
        entry.payload["message"] =
            serde_json::to_value(fullmag_application::CoordinatorMessage::Command(
                fullmag_application::WorkerCommandEnvelope {
                    schema_version: fullmag_application::WORKER_PROTOCOL_SCHEMA.into(),
                    message_id: entry.entry_id.clone(),
                    sequence: 2,
                    claim: claim.identity(),
                    command,
                },
            ))
            .unwrap();
        entry.payload_sha256 = fullmag_session::canonical_json_sha256(&entry.payload);
        entry
    }

    #[test]
    fn accepted_stage_times_use_started_event_and_matching_terminal_not_start_command() {
        use fullmag_application::{ScientificAssessment, WorkerCommand, WorkerEvent};
        let (application, mut task) = timing_task(fullmag_session::FmsTaskLifecycle::Running);
        let command = timing_command(&application, WorkerCommand::Start);
        let pending =
            stage_journal_details_for_task("run-timing", &task, &[command.clone()]).unwrap();
        assert_eq!(pending.started_at_unix_ms, None);
        let started = timing_event(&application, WorkerEvent::Started, 2, 2000);
        let running = stage_journal_details_for_task(
            "run-timing",
            &task,
            &[command.clone(), started.clone()],
        )
        .unwrap();
        assert_eq!(running.started_at_unix_ms, Some(2000));
        assert_eq!(running.completed_at_unix_ms, None);
        task.lifecycle = fullmag_session::FmsTaskLifecycle::Succeeded;
        let completed = timing_event(
            &application,
            WorkerEvent::Completed {
                assessment: ScientificAssessment::Unassessed,
            },
            3,
            4000,
        );
        let journal = [command, started, completed];
        let done = stage_journal_details_for_task("run-timing", &task, &journal).unwrap();
        assert_eq!(
            (done.started_at_unix_ms, done.completed_at_unix_ms),
            (Some(2000), Some(4000))
        );
        // A fresh reader of the same durable entries reconstructs the same times.
        assert_eq!(
            done,
            stage_journal_details_for_task("run-timing", &task, &journal).unwrap()
        );
    }

    #[test]
    fn accepted_stage_times_preserve_failure_and_stop_reasons_without_inventing_start() {
        use fullmag_application::{WorkerCommand, WorkerEvent};
        let (application, mut task) = timing_task(fullmag_session::FmsTaskLifecycle::Failed);
        let failure = timing_event(
            &application,
            WorkerEvent::Failed {
                retryable: false,
                reason: "native failure".into(),
            },
            3,
            4000,
        );
        let failed =
            stage_journal_details_for_task("run-timing", &task, &[failure.clone()]).unwrap();
        assert_eq!(failed.reason.as_deref(), Some("native failure"));
        assert_eq!(
            (failed.started_at_unix_ms, failed.completed_at_unix_ms),
            (None, Some(4000))
        );
        task.lifecycle = fullmag_session::FmsTaskLifecycle::Interrupted;
        let interrupted = stage_journal_details_for_task("run-timing", &task, &[failure]).unwrap();
        assert_eq!(interrupted.reason.as_deref(), Some("native failure"));
        assert_eq!(interrupted.completed_at_unix_ms, None);
        task.lifecycle = fullmag_session::FmsTaskLifecycle::Cancelled;
        let stop = timing_command(
            &application,
            WorkerCommand::Stop {
                reason: "operator stop".into(),
            },
        );
        let stopped = timing_event(&application, WorkerEvent::Stopped, 3, 5000);
        let cancelled =
            stage_journal_details_for_task("run-timing", &task, &[stop, stopped]).unwrap();
        assert_eq!(cancelled.reason.as_deref(), Some("operator stop"));
        assert_eq!(
            (cancelled.started_at_unix_ms, cancelled.completed_at_unix_ms),
            (None, Some(5000))
        );
    }

    #[test]
    fn accepted_stage_rejects_a_self_consistent_event_from_another_resource_or_genesis() {
        let (application, mut task) = timing_task(fullmag_session::FmsTaskLifecycle::Failed);
        let entry = timing_event(&application, fullmag_application::WorkerEvent::Failed {
            retryable: false, reason: "worker: RunError: solver error".into(),
        }, 3, 4000);
        let parse = |task: &fullmag_session::FmsTaskCatalogEntry| {
            stage_journal_details_for_task("run-timing", task, std::slice::from_ref(&entry))
        };
        task.resource_id = Some("cpu-timing".into());
        assert_eq!(parse(&task).unwrap().reason.as_deref(), Some("solver error"));
        task.resource_id = Some("foreign-resource".into());
        assert!(parse(&task).is_err());
        task.resource_id = Some("cpu-timing".into());
        let owner = json!({
            "run_id": "run-timing", "task_id": task.task_id,
            "attempt_id": entry.attempt_id, "ownership_epoch": entry.ownership_epoch,
            "lease": {"lease_token": "foreign-lease", "heartbeat_sequence": 0}
        });
        task.coordinator_genesis = Some(fullmag_session::FmsCoordinatorGenesis::new(
            "run-timing", &task.task_id, &entry.attempt_id, entry.ownership_epoch,
            "foreign-lease", 0,
            json!({"schema_version":"coordinator_checkpoint.v1", "command_sequence":0,
                "event_sequence":0, "claim":owner, "task":owner}),
        ).unwrap());
        assert!(parse(&task).is_err());
    }

    #[test]
    fn accepted_stage_times_reject_crossed_envelope_checkpoint_and_journal_fences() {
        let (application, task) = timing_task(fullmag_session::FmsTaskLifecycle::Running);
        let entry = timing_event(
            &application,
            fullmag_application::WorkerEvent::Started,
            2,
            2000,
        );
        for (pointer, value) in [
            ("/checkpoint/claim/run_id", json!("foreign-run")),
            ("/checkpoint/task/attempt_id", json!("foreign-attempt")),
            (
                "/message/envelope/claim/attempt_id",
                json!("foreign-attempt"),
            ),
            ("/message/envelope/claim/ownership_epoch", json!(2)),
            (
                "/message/envelope/claim/lease_token",
                json!("foreign-lease"),
            ),
            ("/message/envelope/message_id", json!("foreign-message")),
            ("/message/envelope/sequence", json!(3)),
        ] {
            let mut corrupt = entry.clone();
            *corrupt.payload.pointer_mut(pointer).unwrap() = value;
            corrupt.payload_sha256 = fullmag_session::canonical_json_sha256(&corrupt.payload);
            assert!(
                stage_journal_details_for_task("run-timing", &task, &[corrupt]).is_err(),
                "{pointer}"
            );
        }
        let mut foreign_run = entry.clone();
        foreign_run.run_id = "foreign-run".into();
        assert!(stage_journal_details_for_task("run-timing", &task, &[foreign_run]).is_err());
        let mut foreign_lease = entry.clone();
        foreign_lease.lease_token = "foreign-lease".into();
        assert!(stage_journal_details_for_task("run-timing", &task, &[foreign_lease]).is_err());
        let mut crossed = entry;
        crossed.direction = fullmag_session::FmsCoordinatorJournalDirection::Command;
        assert!(stage_journal_details_for_task("run-timing", &task, &[crossed]).is_err());
    }

    #[test]
    fn accepted_stage_times_ignore_old_attempts_and_reject_wrong_terminal_lifecycle() {
        use fullmag_application::{ScientificAssessment, WorkerEvent};
        let (application, task) = timing_task(fullmag_session::FmsTaskLifecycle::Running);
        let mut old = timing_event(&application, WorkerEvent::Started, 2, 1000);
        old.attempt_id = "old-attempt".into();
        let details = stage_journal_details_for_task("run-timing", &task, &[old]).unwrap();
        assert_eq!(details, StageJournalDetails::default());
        let completed = timing_event(
            &application,
            WorkerEvent::Completed {
                assessment: ScientificAssessment::Unassessed,
            },
            3,
            4000,
        );
        assert!(stage_journal_details_for_task("run-timing", &task, &[completed]).is_err());
        let started = timing_event(&application, WorkerEvent::Started, 2, 2000);
        assert!(
            stage_journal_details_for_task("run-timing", &task, &[started.clone(), started])
                .is_err()
        );
    }

    #[test]
    fn accepted_stage_times_omit_invalid_utc_and_backwards_completion() {
        use fullmag_application::{ScientificAssessment, WorkerEvent};
        let (application, task) = timing_task(fullmag_session::FmsTaskLifecycle::Succeeded);
        for start in [0, -1] {
            let details = stage_journal_details_for_task(
                "run-timing",
                &task,
                &[timing_event(&application, WorkerEvent::Started, 2, start)],
            )
            .unwrap();
            assert_eq!(details.started_at_unix_ms, None);
        }
        let details = stage_journal_details_for_task(
            "run-timing",
            &task,
            &[
                timing_event(&application, WorkerEvent::Started, 2, 4000),
                timing_event(
                    &application,
                    WorkerEvent::Completed {
                        assessment: ScientificAssessment::Unassessed,
                    },
                    3,
                    2000,
                ),
            ],
        )
        .unwrap();
        assert_eq!(
            (details.started_at_unix_ms, details.completed_at_unix_ms),
            (Some(4000), None)
        );
    }

    #[test]
    fn accepted_stage_journal_cache_reuses_heartbeat_but_invalidates_exact_identity() {
        let (_directory, store, _context, mut catalog) = preclaim_cancelled_fixture();
        let task = &mut catalog.tasks[0];
        task.lifecycle = fullmag_session::FmsTaskLifecycle::Running;
        task.attempt_id = Some("attempt-timing".into());
        task.ownership_epoch = Some(1);
        let cached = CachedStageJournalDetails {
            resource_id: task.resource_id.clone(),
            genesis_digest: task.coordinator_genesis.as_ref().map(|g| g.checkpoint_sha256.clone()),
            run_id: catalog.run_id.clone(),
            input_fingerprint: task.input_fingerprint.clone(),
            attempt_id: task.attempt_id.clone(),
            ownership_epoch: task.ownership_epoch,
            lifecycle: task.lifecycle,
            watermark: task.coordinator_watermark,
            details: StageJournalDetails {
                started_at_unix_ms: Some(2000),
                ..Default::default()
            },
        };
        let previous = [(task.task_id.clone(), cached)]
            .into_iter()
            .collect::<StageJournalDetailsCache>();
        catalog.revision += 100; // A heartbeat revision alone must not reacquire any store fence.
        let _writer = store.write_transaction().unwrap();
        let reused = load_stage_journal_details(&store, &catalog, Some(&previous)).unwrap();
        assert_eq!(
            reused.details[&catalog.tasks[0].task_id].details.started_at_unix_ms,
            Some(2000)
        );
        let pending = load_stage_journal_details(&store, &catalog, None).unwrap();
        assert!(pending.pending && pending.details.is_empty());
        for key in ["run", "fingerprint", "attempt", "epoch", "resource", "lifecycle", "watermark"] {
            let mut changed = catalog.clone();
            match key {
                "run" => changed.run_id = "different-run".into(),
                "fingerprint" => changed.tasks[0].input_fingerprint = "b".repeat(64),
                "attempt" => changed.tasks[0].attempt_id = Some("next-attempt".into()),
                "epoch" => changed.tasks[0].ownership_epoch = Some(2),
                "resource" => changed.tasks[0].resource_id = Some("foreign-resource".into()),
                "watermark" => changed.tasks[0].coordinator_watermark = Some(fullmag_session::FmsCoordinatorWatermark {
                    command_sequence: 1, event_sequence: 1 }),
                _ => changed.tasks[0].lifecycle = fullmag_session::FmsTaskLifecycle::Succeeded,
            }
            let invalidated = load_stage_journal_details(&store, &changed, Some(&previous)).unwrap();
            assert!(invalidated.pending && invalidated.details.is_empty(), "{key}");
        }
    }

    #[tokio::test]
    async fn failed_native_preparation_surfaces_and_retries_without_a_catalog_change() {
        use fullmag_application::{ProjectEnvelope, ProjectId, ProjectSnapshot, RunIntent};
        use fullmag_session::{FmsPreparationRetryDecision, FMS_PREPARATION_RETRY_DECISION_SCHEMA};
        use crate::types::StageLifecycleState;

        use fullmag_ir::{FemConnectivityIR, FemFacetConnectivityIR, FemMeshAssetIR, GeometryAssetsIR, MeshIR};
        let mut fixture: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/runtime/accepted-fem-preparation-run-v2.json"
        ))).unwrap();
        // Inline structural mesh; no file reads, runtime session, or solver execution.
        fixture["study_problem_catalog"]["entries"][0]["problem"]["geometry_assets"] =
            serde_json::to_value(GeometryAssetsIR {
                fem_mesh_assets: vec![FemMeshAssetIR {
                    geometry_name: "strip".into(),
                    mesh_source: None,
                    mesh: Some(MeshIR {
                        mesh_name: "identity-fixture".into(),
                        nodes: vec![
                            [0.0, 0.0, 0.0],
                            [1e-9, 0.0, 0.0],
                            [0.0, 1e-9, 0.0],
                            [0.0, 0.0, 1e-9],
                        ],
                        cells: FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                        element_markers: vec![1],
                        facets: FemFacetConnectivityIR::empty(),
                        ..Default::default()
                    }),
                }],
                ..Default::default()
            })
            .unwrap();
        // Keep this structural identity fixture below the inline mesh exchange limit.
        fixture["study_problem_catalog"]["entries"][0]["problem"]["study"]["dynamics"]
            ["fixed_timestep"] = serde_json::json!(1e-15);
        let study: fullmag_authoring::StudyPlan =
            serde_json::from_value(fixture["study_plan"].clone()).unwrap();
        let problems: fullmag_plan::StudyProblemCatalog =
            serde_json::from_value(fixture["study_problem_catalog"].clone()).unwrap();
        let mut intent: RunIntent = serde_json::from_value(fixture["run_intent"].clone()).unwrap();
        let project_id = ProjectId::parse("project-submit").unwrap();
        let definition = ProjectEnvelope::blank(project_id.clone(), "Fixture").unwrap();
        let spec = &mut intent.specification;
        spec.snapshot = ProjectSnapshot::from_envelope(&definition).unwrap();
        spec.study.plan_sha256 = study.canonical_sha256().unwrap();
        spec.study_catalog_sha256 =
            fullmag_session::canonical_json_sha256(&serde_json::to_value(&problems).unwrap());
        let context = ProjectionContext {
            api_instance_id: "api-prep".into(), session_id: "session-prep".into(),
            session_epoch: 2, scene_revision: 3, execution_input: None,
            run_id: spec.run_id.as_str().into(), allow_api_instance_rebind: false,
        };
        spec.parameters = json!({"live_workspace": {
            "api_instance_id": context.api_instance_id, "session_id": context.session_id,
            "session_epoch": context.session_epoch, "scene_revision": context.scene_revision,
            "command_id": "compute-exact",
        }});
        let directory = tempfile::tempdir().unwrap();
        let store = fullmag_session::SessionStore::open(directory.path().join("store")).unwrap();
        crate::run_intent_persistence::commit_validated_run_intent(
            &store, &intent, &definition, &study, &problems, &Default::default(),
        ).unwrap();
        let run_id = context.run_id.as_str();
        let catalog = crate::run_intent_persistence::materialize_accepted_run_catalog(
            &store, run_id, &project_id,
        ).unwrap();
        let task = &catalog.tasks[0];
        let mut cache = None;
        let pending = load_durable_projection(store.root(), &context, None, &mut cache)
            .unwrap().unwrap();
        let before = pending_cursor(&context, &pending);
        assert_eq!(before.stage_execution.stage_statuses, [StageLifecycleState::Pending]);
        crate::development_accepted_restore::tests::commit_failed_preparation(
            &store, run_id, &task.task_id,
        );
        assert_eq!(store.read_run_catalog(run_id).unwrap().as_ref(), Some(&catalog));
        let owner = std::fs::read(store.root().join("WRITER.owner.json")).unwrap();
        let failed = load_durable_projection(store.root(), &context, Some(&before), &mut cache)
            .unwrap().expect("a finalized preparation failure changes an otherwise idle projection");
        assert_eq!(failed.status, pending.status);
        assert_eq!(failed.command_id.as_deref(), Some("compute-exact"));
        assert_eq!(failed.stage_execution.stage_statuses, [StageLifecycleState::Failed]);
        let stage = &failed.stage_execution.stages[0];
        assert_eq!(stage.stage_id.as_deref(), Some(study.steps[0].step_id.as_str()));
        assert!(stage.state_transition_reason.as_deref().unwrap().contains("fixture failure"));
        assert!(stage.applied_step.is_none() && stage.completed_step.is_none());
        let observed = pending_cursor(&context, &failed);
        assert_eq!(observed.stage_execution.stage_statuses, [StageLifecycleState::Pending]);
        let mut state = projection_workspace(&context).await;
        Arc::get_mut(&mut state).unwrap().submit_store_root = Some(store.root().to_path_buf());
        state.current_command_ledger.lock().await.push_back(serde_json::from_value(json!({
            "command":{"seq":1,"command_id":"compute-exact","kind":"solve","created_at_unix_ms":1},
            "status":"accepted"
        })).unwrap());
        apply_projection(&state, &context, failed.clone()).await.unwrap();
        use crate::router_v2::handlers::simulation::runtime::{get_simulation_preparation, get_solver_status};
        let prep = get_simulation_preparation(axum::extract::State(state.clone())).await.unwrap().0;
        assert_eq!(prep.preparation_id, "prep-attempt-r0-first");
        assert!(prep.receipt.is_none());
        assert_eq!(prep.failure.unwrap().error_code, "accepted_preparation_process_failed");
        let solver = get_solver_status(axum::extract::State(state.clone())).await.unwrap().0;
        assert!(solver.warnings.iter().any(|message| message.contains("Preparation failed")));
        assert_eq!(state.current_command_ledger.lock().await.back().unwrap().status,
            crate::types::CommandLifecycleState::Accepted);
        assert!(load_durable_projection(store.root(), &context, Some(&observed), &mut cache)
            .unwrap().is_none());
        assert_eq!(std::fs::read(store.root().join("WRITER.owner.json")).unwrap(), owner);

        store.commit_preparation_retry_decision(&FmsPreparationRetryDecision {
            schema_version: FMS_PREPARATION_RETRY_DECISION_SCHEMA.into(),
            decision_id: "retry-exact".into(), run_id: run_id.into(), task_id: task.task_id.clone(),
            failed_preparation_attempt_id: "prep-attempt-r0-first".into(),
            retry_sequence: 1, max_attempts: 2, reason: "operator approved retry".into(),
            created_at: chrono::Utc::now(),
        }).unwrap();
        assert_eq!(store.read_run_catalog(run_id).unwrap().as_ref(), Some(&catalog));
        let retried = load_durable_projection(store.root(), &context, Some(&observed), &mut cache)
            .unwrap().expect("an explicit retry clears the previous attempt without a new run");
        assert_eq!(retried.status, pending.status);
        assert_eq!(retried.stage_execution.stage_statuses, [StageLifecycleState::Pending]);
        // A delayed poll must not put the old attempt back after retry.
        let stale = apply_projection(&state, &context, failed).await.unwrap_err();
        assert_eq!(stale.code.as_deref(), Some("accepted_projection_store_pending"));
        apply_projection(&state, &context, retried.clone()).await.unwrap();
        let solver = get_solver_status(axum::extract::State(state.clone())).await.unwrap().0;
        assert!(!solver.warnings.iter().any(|message| message.contains("Preparation failed")));
        assert_eq!(retried.stage_execution.stages[0].state_transition_reason,
            pending.stage_execution.stages[0].state_transition_reason);
        // A retry can itself fail before the observer publishes its prior
        // clear. Both transitions leave RunCatalog and artifacts unchanged.
        let after_retry = pending_cursor(&context, &retried);
        crate::development_accepted_restore::tests::fail_preparation_attempt(
            &store, run_id, &task.task_id, 1,
        );
        let second = load_durable_projection(store.root(), &context, Some(&after_retry), &mut cache)
            .unwrap().expect("observe the next failed preparation");
        apply_projection(&state, &context, second).await.unwrap();
        let stale_clear = apply_projection(&state, &context, retried).await.unwrap_err();
        assert_eq!(stale_clear.code.as_deref(), Some("accepted_projection_store_pending"));
        let live = state.current_live_state.read().await;
        let live = live.as_ref().unwrap();
        assert_eq!(live.simulation_preparation.as_ref().unwrap().preparation_id,
            "prep-attempt-r1-second");
        assert_eq!(live.stage_execution.as_ref().unwrap().stage_statuses, [StageLifecycleState::Failed]);
    }

    #[test]
    fn preclaim_cancellation_projects_terminal_metadata_without_creating_artifacts() {
        let (_directory, store, context, catalog) = preclaim_cancelled_fixture();
        assert!(preclaim_cancelled_without_artifacts(&store, &catalog).unwrap());
        assert!(store.read_artifact_catalog(&context.run_id).unwrap().is_none());
        let before = std::fs::read(store.root().join(format!("runs/{}/run_catalog.json", context.run_id))).unwrap();
        let projection = load_durable_projection(store.root(), &context, None, &mut None).unwrap().unwrap();
        assert_eq!(projection.status, "cancelled");
        assert_eq!(projection.command_id.as_deref(), Some("live-preparation-mesh-command"));
        assert_eq!(projection.artifact_catalog_revision, None);
        assert!(projection.latest_state.is_none());
        assert!(projection.latest_total_energy.is_none());
        assert!(projection.latest_output_identity.is_none());
        assert!(projection.live_observation.is_none());
        assert!(projection.stage_execution.stages.iter().all(|stage|
            stage.status == crate::types::StageLifecycleState::Cancelled));
        assert!(store.read_artifact_catalog(&context.run_id).unwrap().is_none());
        assert_eq!(before, std::fs::read(store.root().join(format!("runs/{}/run_catalog.json", context.run_id))).unwrap());
    }

    #[tokio::test]
    async fn preclaim_cancellation_completes_bound_command_and_keeps_workspace_open() {
        let (directory, store, context, _catalog) = preclaim_cancelled_fixture();
        let projection = load_durable_projection(store.root(), &context, None, &mut None).unwrap().unwrap();
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let journal_root = directory.path().join("live-journal");
        Arc::get_mut(&mut state).unwrap().current_command_journal_store_root = Some(journal_root.clone());
        state.current_live_session_epoch.store(context.session_epoch, std::sync::atomic::Ordering::Release);
        let mut scene = crate::router_v2::handlers::sessions::create::create_empty_scene_document(
            &serde_json::from_value(json!({"name":"Cancel", "backend":"fdm", "device":"cpu", "precision":"double"})).unwrap(),
        ).unwrap();
        scene.revision = context.scene_revision;
        scene.scene.id = context.session_id.clone();
        {
            let mut current = state.current_live_state.write().await;
            let snapshot = current.as_mut().unwrap();
            snapshot.session.session_id = context.session_id.clone();
            snapshot.session.run_id = context.run_id.clone();
            snapshot.session.status = "waiting_for_compute".into();
            snapshot.scene_document = Some(scene);
            snapshot.run = Some(serde_json::from_value(json!({
                "run_id":context.run_id, "session_id":context.session_id, "status":"waiting_for_compute",
                "total_steps":2, "artifact_dir":""
            })).unwrap());
        }
        state.current_command_ledger.lock().await.push_back(serde_json::from_value(json!({
            "command":{"seq":1,"command_id":"mesh-command","kind":"mesh_build","created_at_unix_ms":1},
            "status":"accepted"
        })).unwrap());
        for (seq, id, kind) in [
            (2, "stop-command", "stop"),
            (3, "unrelated-mesh", "mesh_build"),
            (4, "unrelated-stop", "stop"),
            (5, "live-preparation-mesh-command-extra", "mesh_build"),
        ] {
            state.current_command_ledger.lock().await.push_back(serde_json::from_value(json!({
                "command":{"seq":seq,"command_id":id,"kind":kind,"created_at_unix_ms":1},
                "status":"accepted"
            })).unwrap());
        }
        // apply_projection owns its publication transition fence.
        apply_projection(&state, &context, projection).await.unwrap();
        let current = state.current_live_state.read().await;
        let snapshot = current.as_ref().unwrap();
        assert_eq!(snapshot.session.status, "awaiting_command");
        assert_eq!(snapshot.run.as_ref().unwrap().status, "cancelled");
        assert_eq!(
            snapshot.preclaim_cancelled_run_id.as_deref(),
            Some(context.run_id.as_str())
        );
        assert_eq!(snapshot.runtime_status.code, "awaiting_command");
        assert_eq!(snapshot.session.finished_at_unix_ms, 0);
        let ledger = state.current_command_ledger.lock().await;
        assert_eq!(ledger[0].status, crate::types::CommandLifecycleState::Completed);
        assert_eq!(ledger[0].completion_status, Some(crate::types::CommandCompletionState::Cancelled));
        assert_eq!(ledger[1].completion_status, Some(crate::types::CommandCompletionState::Cancelled));
        assert!(ledger.iter().skip(2).all(|record|
            record.status == crate::types::CommandLifecycleState::Accepted));
        let journal = fullmag_session::SessionStore::open_existing(journal_root).unwrap()
            .read_live_command_journal(&context.session_id).unwrap().unwrap();
        let journal: Value = serde_json::from_slice(&journal).unwrap();
        assert_eq!(journal["records"][0]["completion_status"], "cancelled");
        assert!(store.read_artifact_catalog(&context.run_id).unwrap().is_none());
    }

    #[tokio::test]
    async fn recovered_legacy_profile_completes_stop_in_snapshot_and_durable_journal() {
        let mut authored = fullmag_authoring::SceneDocument::default();
        authored.revision = 9;
        authored.scene.id = "session-cancel".into();
        assert!(authored.study.execution_profile.is_none());
        let (directory, store, mut context, _) = preclaim_cancelled_scene_fixture(Some(&authored));
        let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &fullmag_application::RunId::parse(context.run_id.clone()).unwrap(),
            &fullmag_application::ProjectId::parse("project-cancel").unwrap(),
        ).unwrap();
        let restored = crate::development_accepted_restore::scene_from_definition(
            &accepted.run.definition_bytes, &accepted.run.specification,
        ).unwrap();
        assert_eq!(restored, authored);
        context.execution_input = Some(crate::live_execution_binding::input_identity(&restored).unwrap());
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let journal_root = directory.path().join("recovered-journal");
        Arc::get_mut(&mut state).unwrap().current_command_journal_store_root = Some(journal_root.clone());
        context.api_instance_id = state.request_scope_instance_id.clone();
        context.allow_api_instance_rebind = true;
        state.current_live_session_epoch.store(context.session_epoch, std::sync::atomic::Ordering::Release);
        {
            let mut current = state.current_live_state.write().await;
            let snapshot = current.as_mut().unwrap();
            snapshot.session.session_id = context.session_id.clone();
            snapshot.session.run_id = context.run_id.clone();
            snapshot.session.status = "stopping".into();
            snapshot.scene_document = Some(restored);
            snapshot.run = Some(serde_json::from_value(json!({
                "run_id":context.run_id, "session_id":context.session_id,
                "status":"stopping", "total_steps":2, "artifact_dir":""
            })).unwrap());
        }
        state.current_command_ledger.lock().await.push_back(serde_json::from_value(json!({
            "command":{"seq":1,"command_id":"stop-command","kind":"stop","created_at_unix_ms":1,
                "target":{"kind":"run","run_id":context.run_id}},
            "status":"accepted"
        })).unwrap());
        let catalog_before = std::fs::read(store.root().join(format!("runs/{}/run_catalog.json", context.run_id))).unwrap();
        let projection = load_durable_projection(store.root(), &context, None, &mut None).unwrap().unwrap();
        apply_projection(&state, &context, projection).await.unwrap();
        {
            let current = state.current_live_state.read().await;
            let snapshot = current.as_ref().unwrap();
            assert_eq!(snapshot.session.status, "awaiting_command");
            assert_eq!(snapshot.run.as_ref().unwrap().status, "cancelled");
        }
        let ledger = state.current_command_ledger.lock().await;
        assert_eq!(ledger[0].status, crate::types::CommandLifecycleState::Completed);
        assert_eq!(ledger[0].completion_status, Some(crate::types::CommandCompletionState::Completed));
        drop(ledger);
        let journal = fullmag_session::SessionStore::open_existing(journal_root).unwrap()
            .read_live_command_journal(&context.session_id).unwrap().unwrap();
        let journal: Value = serde_json::from_slice(&journal).unwrap();
        assert_eq!(journal["records"][0]["status"], "completed");
        assert_eq!(journal["records"][0]["completion_status"], "completed");
        assert_eq!(catalog_before, std::fs::read(store.root().join(format!("runs/{}/run_catalog.json", context.run_id))).unwrap());
        assert!(store.read_artifact_catalog(&context.run_id).unwrap().is_none());
    }

    #[test]
    fn task_failure_preserves_each_native_armijo_reason_and_hides_unknown_values() {
        // Keep this vocabulary aligned with backends/fem/src/armijo_failure.hpp.
        for reason in ["unchanged", "nonfinite", "zero_threshold", "non_descent", "uncertain", "insufficient"] {
            let code = format!("armijo_reason={reason}");
            assert_eq!(stage_failure_summary(&code, "private-lease"), code);
        }
        assert_eq!(stage_failure_summary("armijo_reason=secret", "private-lease"), "[redacted]");
    }

    #[test]
    fn task_failure_keeps_numeric_armijo_evidence_but_hides_unrelated_parameters() {
        let message = stage_failure_summary(
            "worker: RunError: PG-BB failed armijo_device=cpu accepted_step=22 armijo_reason=non_descent current_torque_apm=0.0277 torque_tolerance_apm=3e-3 raw_gradient_restart=1 rejected_attempts=42 renormalized_nodes=13454 renormalized_nodes=private secret=value file=/private",
            "lease-current",
        );
        assert_eq!(message, "PG-BB failed armijo_device=cpu accepted_step=22 armijo_reason=non_descent current_torque_apm=0.0277 torque_tolerance_apm=3e-3 raw_gradient_restart=1 rejected_attempts=42 renormalized_nodes=13454 [redacted] [redacted] [redacted]");
    }

    #[test]
    fn task_failure_verified_journal_suppresses_private_worker_evidence() {
        let (application, task) = timing_task(fullmag_session::FmsTaskLifecycle::Failed);
        let token = application.claim.as_ref().unwrap().lease.lease_token.as_str();
        let event = timing_event(&application, fullmag_application::WorkerEvent::Failed {
            retryable: true,
            reason: format!(
                "private worker preamble: RunError: solver failed {token} /private/input.py | stdout: private output",
            ),
        }, 3, 4000);
        let details = stage_journal_details_for_task("run-timing", &task, &[event]).unwrap();
        assert_eq!(details.reason.as_deref(),
            Some("solver failed [redacted lease token] [redacted]"));
        assert_eq!(details.completed_at_unix_ms, Some(4000));
    }

    #[tokio::test]
    async fn task_failure_pending_journal_uses_only_the_released_current_exit() {
        use fullmag_session::*;
        let (_dir, store, context, mut catalog) =
            accepted_projection_fixture(None, &["step:run"], false);
        let task = &mut catalog.tasks[0];
        task.lifecycle = FmsTaskLifecycle::Failed;
        task.readiness = FmsTaskReadiness::Ready;
        task.attempt_id = Some("attempt-failed".into());
        task.ownership_epoch = Some(2);
        task.resource_id = Some("cpu-1".into());
        task.coordinator_watermark = Some(FmsCoordinatorWatermark {
            command_sequence: 176, event_sequence: 176,
        });
        let owner = json!({
            "run_id": context.run_id, "task_id": task.task_id,
            "attempt_id": "attempt-failed", "ownership_epoch": 2,
            "lease": {"lease_token": "private-lease", "heartbeat_sequence": 0}
        });
        task.coordinator_genesis = Some(FmsCoordinatorGenesis::new(
            &context.run_id, &task.task_id, "attempt-failed", 2, "private-lease", 0,
            json!({"schema_version":"coordinator_checkpoint.v1", "command_sequence":0,
                "event_sequence":0, "claim":owner, "task":owner}),
        ).unwrap());
        catalog.revision += 1;
        let root = store.root().join("runs").join(&context.run_id);
        let exits = root.join("worker_process_exit_receipts");
        let leases = root.join("resource_leases/cpu-1");
        std::fs::create_dir_all(&exits).unwrap();
        std::fs::create_dir_all(&leases).unwrap();
        let now = chrono::Utc::now();
        let lease = FmsResourceLease {
            schema_version: FMS_RESOURCE_LEASE_SCHEMA.into(),
            run_id: context.run_id.clone(), task_id: task.task_id.clone(),
            resource_id: "cpu-1".into(), attempt_id: "attempt-failed".into(),
            ownership_epoch: 2, lease_token: "private-lease".into(),
            kind: FmsResourceKind::Cpu, budget: FmsResourceBudget {
                cpu_millis: 100, memory_bytes: 1024, gpu_memory_bytes: 0, storage_bytes: 1024,
            },
            state: FmsResourceLeaseState::Released, acquired_at: now, heartbeat_at: now,
            heartbeat_sequence: 173, released_at: Some(now), host_launch_binding: None,
        };
        let exit = FmsWorkerProcessExitReceipt {
            schema_version: FMS_WORKER_PROCESS_EXIT_RECEIPT_SCHEMA.into(),
            receipt_id: "worker-process-exit-current".into(), run_id: context.run_id.clone(),
            task_id: task.task_id.clone(), attempt_id: "attempt-failed".into(),
            ownership_epoch: 2, resource_id: "cpu-1".into(), lease_token: "private-lease".into(),
            lease_heartbeat_sequence: 173, process_id: 7, process_start_token: None,
            termination_evidence: Some(FmsWorkerProcessTerminationEvidence::WaitStatus),
            status_success: false, exit_code: Some(1), timed_out: false,
            stop_requested: false, observed_at: now,
            failure_reason: Some(concat!(
                "accepted worker process failed (exit status: 1): private preamble: RunError: ",
                "Poisson demag operator dependencies changed (private-lease)",
                "; native GPU evidence: private evidence | stdout: private output",
            ).into()),
        };
        catalog.validate().unwrap();
        std::fs::write(root.join("run_catalog.json"), serde_json::to_vec(&catalog).unwrap()).unwrap();
        std::fs::write(leases.join("private-lease.json"), serde_json::to_vec(&lease).unwrap()).unwrap();
        let save = |receipt: &FmsWorkerProcessExitReceipt| {
            std::fs::write(exits.join(format!("{}.json", receipt.receipt_id)),
                serde_json::to_vec(receipt).unwrap()).unwrap();
        };
        let load_with_cursor = |cursor: Option<&ProjectionCursor>| load_durable_projection_with_journal(
            store.root(), &context, cursor, &mut None, &mut |store, expected, previous| {
                let _writer = store.write_transaction().unwrap();
                load_stage_journal_details(store, expected, previous)
            }).unwrap().unwrap();
        let load = || load_with_cursor(None);
        for change in 0..5 {
            let mut foreign = exit.clone();
            match change {
                0 => foreign.attempt_id = "earlier-attempt".into(),
                1 => foreign.ownership_epoch = 1,
                2 => foreign.lease_token = "another-lease".into(),
                3 => foreign.lease_heartbeat_sequence -= 1,
                _ => foreign.stop_requested = true,
            }
            save(&foreign);
            assert!(load().stage_execution.stages[0].state_transition_reason.is_none());
        }
        save(&exit);
        let projection = load();
        assert!(projection.stage_journal_pending && projection.stage_journal_details.is_empty());
        assert_eq!(projection.stage_execution.stages[0].completed_at_unix_ms, None);
        let state = projection_workspace(&context).await;
        state.current_command_ledger.lock().await.push_back(serde_json::from_value(json!({
            "command":{"seq":1,"command_id":"live-preparation-mesh-command","kind":"solve",
                "created_at_unix_ms":1}, "status":"running"
        })).unwrap());
        apply_projection(&state, &context, projection).await.unwrap();
        assert_eq!(state.current_command_ledger.lock().await[0].error.as_deref(),
            Some("Stage step:run failed: Poisson demag operator dependencies changed ([redacted lease token])"));
        // The supervisor writes Failed and releases the lease separately.
        // Capture the first snapshot between those transactions.
        let mut active = lease.clone();
        active.state = FmsResourceLeaseState::Active;
        active.released_at = None;
        let path = leases.join("private-lease.json");
        std::fs::write(&path, serde_json::to_vec(&active).unwrap()).unwrap();
        let pending = load();
        let mut cursor = pending_cursor(&context, &pending);
        cursor.stage_journal_retry_after = None;
        let state = projection_workspace(&context).await;
        state.current_command_ledger.lock().await.push_back(serde_json::from_value(json!({
            "command":{"seq":1,"command_id":"live-preparation-mesh-command","kind":"solve",
                "created_at_unix_ms":1}, "status":"running"
        })).unwrap());
        apply_projection(&state, &context, pending).await.unwrap();
        let completed = {
            let ledger = state.current_command_ledger.lock().await;
            assert_eq!(ledger[0].error.as_deref(),
                Some("Stage step:run failed: no verified failure detail is available"));
            ledger[0].completed_at_unix_ms.unwrap()
        };
        std::fs::write(&path, serde_json::to_vec(&lease).unwrap()).unwrap();
        let mut other = cursor.clone();
        other.stage_journal_identity = "another-attempt".into();
        assert!(load_with_cursor(Some(&other)).pending_failure.is_none());
        let enriched = load_with_cursor(Some(&cursor));
        apply_projection(&state, &context, enriched).await.unwrap();
        {
            let ledger = state.current_command_ledger.lock().await;
            assert_eq!(ledger[0].error.as_deref(),
                Some("Stage step:run failed: Poisson demag operator dependencies changed ([redacted lease token])"));
            assert_eq!(ledger[0].completed_at_unix_ms, Some(completed));
            assert_eq!(ledger[0].status, crate::types::CommandLifecycleState::Failed);
        }
        let mut duplicate = exit;
        duplicate.receipt_id = "worker-process-exit-duplicate".into();
        save(&duplicate);
        assert!(load().stage_execution.stages[0].state_transition_reason.is_none());
    }

    #[tokio::test]
    async fn failed_run_without_outputs_completes_only_its_bound_command() {
        let (directory, store, context, mut catalog) = preclaim_cancelled_fixture();
        for task in &mut catalog.tasks {
            task.lifecycle = fullmag_session::FmsTaskLifecycle::Failed;
        }
        std::fs::write(store.root().join(format!("runs/{}/run_catalog.json", context.run_id)),
            serde_json::to_vec(&catalog).unwrap()).unwrap();
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        Arc::get_mut(&mut state).unwrap().current_command_journal_store_root =
            Some(directory.path().join("live-journal"));
        state.current_live_session_epoch.store(context.session_epoch, std::sync::atomic::Ordering::Release);
        let mut scene = crate::router_v2::handlers::sessions::create::create_empty_scene_document(
            &serde_json::from_value(json!({"name":"Failure", "backend":"fdm", "device":"cpu", "precision":"double"})).unwrap(),
        ).unwrap();
        scene.revision = context.scene_revision;
        scene.scene.id = context.session_id.clone();
        {
            let mut current = state.current_live_state.write().await;
            let snapshot = current.as_mut().unwrap();
            snapshot.session.session_id = context.session_id.clone();
            snapshot.session.run_id = context.run_id.clone();
            snapshot.session.status = "running".into();
            snapshot.scene_document = Some(scene);
            snapshot.run = Some(serde_json::from_value(json!({
                "run_id":context.run_id, "session_id":context.session_id, "status":"running",
                "total_steps":2, "artifact_dir":""
            })).unwrap());
        }
        for (seq, id, kind) in [
            (1, "live-preparation-mesh-command", "solve"),
            (2, "unrelated-solve", "solve"),
            (3, "stop-command", "stop"),
        ] {
            state.current_command_ledger.lock().await.push_back(serde_json::from_value(json!({
                "command":{"seq":seq,"command_id":id,"kind":kind,"created_at_unix_ms":1},
                "status":"running"
            })).unwrap());
        }
        // apply_projection owns its publication transition fence.
        let projection = load_durable_projection(store.root(), &context, None, &mut None).unwrap().unwrap();
        assert_eq!(projection.status, "failed");
        assert!(projection.terminal_without_outputs);
        assert!(projection.preclaim_cancellations.is_empty());
        assert!(projection.stage_execution.stages.iter().all(|stage|
            stage.status == crate::types::StageLifecycleState::Failed));
        apply_projection(&state, &context, projection).await.unwrap();
        let completed_at = {
            let ledger = state.current_command_ledger.lock().await;
            assert_eq!(ledger[0].status, crate::types::CommandLifecycleState::Failed);
            assert_eq!(ledger[0].completion_status, Some(crate::types::CommandCompletionState::Failed));
            assert_eq!(ledger[0].error.as_deref(), Some(
                "Stage step:run failed: no verified failure detail is available",
            ));
            assert!(ledger.iter().skip(1).all(|record|
                record.status == crate::types::CommandLifecycleState::Running));
            ledger[0].completed_at_unix_ms.unwrap()
        };
        assert!(completed_at > 0);
        let projection = load_durable_projection(store.root(), &context, None, &mut None).unwrap().unwrap();
        apply_projection(&state, &context, projection).await.unwrap();
        assert_eq!(state.current_command_ledger.lock().await[0].completed_at_unix_ms, Some(completed_at));
        let current = state.current_live_state.read().await;
        let snapshot = current.as_ref().unwrap();
        assert_eq!(snapshot.session.status, "awaiting_command");
        assert_eq!(snapshot.run.as_ref().unwrap().status, "failed");
        assert_eq!(snapshot.runtime_status.code, "awaiting_command");
        assert_eq!(snapshot.session.finished_at_unix_ms, 0);
        assert!(store.read_artifact_catalog(&context.run_id).unwrap().is_none());
    }

    #[tokio::test]
    async fn prelaunch_failed_first_task_projects_terminal_run_without_failing_unstarted_steps() {
        let (directory, store, context, catalog, _attempt, _inbox_path) =
            prelaunch_failed_fixture();
        assert_eq!(catalog.tasks.len(), 3);
        assert_eq!(catalog.tasks[0].lifecycle, fullmag_session::FmsTaskLifecycle::Failed);
        assert_eq!(catalog.tasks[0].observation, Some(fullmag_session::FmsObservationState::Disconnected));
        assert!(catalog.tasks[1..].iter().all(|task|
            task.lifecycle == fullmag_session::FmsTaskLifecycle::Accepted
                && task.attempt_id.is_none()
                && task.observation.is_none()
                && task.artifact_ids.is_empty()));
        assert!(store.read_artifact_catalog(&context.run_id).unwrap().is_none());

        let writer_lock_before = std::fs::read(store.root().join("WRITER.lock")).unwrap();
        let writer_owner_before = std::fs::read(store.root().join("WRITER.owner.json")).unwrap();
        assert!(crate::accepted_study_worker::prelaunch_failure_proves_applied_start(
            &store,
            &catalog,
            &catalog.tasks[0],
        )
        .unwrap());
        assert_eq!(
            std::fs::read(store.root().join("WRITER.lock")).unwrap(),
            writer_lock_before,
        );
        assert_eq!(
            std::fs::read(store.root().join("WRITER.owner.json")).unwrap(),
            writer_owner_before,
        );

        let projection = load_durable_projection(store.root(), &context, None, &mut None)
            .unwrap()
            .unwrap();
        assert_eq!(projection.status, "failed");
        assert!(projection.terminal_without_outputs);
        assert_eq!(projection.artifact_catalog_revision, None);
        assert!(projection.latest_state.is_none());
        assert!(projection.latest_total_energy.is_none());
        assert!(projection.latest_output_identity.is_none());
        assert!(projection.live_observation.is_none());
        assert_eq!(
            projection.stage_execution.stages.iter().map(|stage| stage.status).collect::<Vec<_>>(),
            vec![
                crate::types::StageLifecycleState::Failed,
                crate::types::StageLifecycleState::Pending,
                crate::types::StageLifecycleState::Pending,
            ]
        );

        let mut state = projection_workspace(&context).await;
        Arc::get_mut(&mut state).unwrap().current_command_journal_store_root =
            Some(directory.path().join("live-journal"));
        state.current_command_ledger.lock().await.push_back(
            serde_json::from_value(json!({
                "command":{"seq":1,"command_id":"live-preparation-mesh-command","kind":"solve","created_at_unix_ms":1},
                "status":"running"
            }))
            .unwrap(),
        );
        apply_projection(&state, &context, projection).await.unwrap();

        let current = state.current_live_state.read().await;
        let snapshot = current.as_ref().unwrap();
        assert_eq!(snapshot.session.status, "awaiting_command");
        assert_eq!(snapshot.run.as_ref().unwrap().status, "failed");
        assert_eq!(snapshot.runtime_status.code, "awaiting_command");
        assert_eq!(
            snapshot.stage_execution.as_ref().unwrap().stages.iter()
                .map(|stage| stage.status).collect::<Vec<_>>(),
            vec![
                crate::types::StageLifecycleState::Failed,
                crate::types::StageLifecycleState::Pending,
                crate::types::StageLifecycleState::Pending,
            ]
        );
        drop(current);
        assert_eq!(
            state.current_command_ledger.lock().await[0].status,
            crate::types::CommandLifecycleState::Failed,
        );
        let durable = store.read_run_catalog(&context.run_id).unwrap().unwrap();
        assert!(durable.tasks[1..].iter().all(|task|
            task.lifecycle == fullmag_session::FmsTaskLifecycle::Accepted));
    }

    #[test]
    fn prelaunch_failure_without_either_receipt_keeps_artifact_catalog_required() {
        let (_directory, store, context, _catalog, attempt, _) = prelaunch_failed_fixture();
        std::fs::remove_file(attempt.join("worker_execution_started.v1.json")).unwrap();
        let error = load_durable_projection(store.root(), &context, None, &mut None).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("accepted_projection_artifact_catalog_required"));

        let (_directory, store, context, _catalog, attempt, _) = prelaunch_failed_fixture();
        std::fs::remove_file(attempt.join("worker_prelaunch_failed.v1.json")).unwrap();
        let error = load_durable_projection(store.root(), &context, None, &mut None).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("accepted_projection_artifact_catalog_required"));
    }

    #[test]
    fn prelaunch_failure_rejects_mismatched_applied_start_and_receipt_identity() {
        let (_directory, store, context, _catalog, _attempt, inbox_path) =
            prelaunch_failed_fixture();
        let absolute = store.root().join(inbox_path);
        let mut record: fullmag_session::FmsWorkerInboxRecord = serde_json::from_slice(
            &std::fs::read(&absolute).unwrap(),
        )
        .unwrap();
        record.payload["applied"][0]["message_id"] = json!("foreign-start");
        record.payload_sha256 = fullmag_session::canonical_json_sha256(&record.payload);
        std::fs::write(&absolute, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(load_durable_projection(store.root(), &context, None, &mut None).is_err());

        let (_directory, store, context, _catalog, attempt, _) = prelaunch_failed_fixture();
        let path = attempt.join("worker_prelaunch_failed.v1.json");
        let mut receipt: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        receipt["identity"]["start_message_id"] = json!("foreign-start");
        std::fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        assert!(load_durable_projection(store.root(), &context, None, &mut None).is_err());
    }

    #[test]
    fn prelaunch_failure_rejects_corrupt_receipts_and_output_observations() {
        let (_directory, store, context, _catalog, attempt, _) = prelaunch_failed_fixture();
        std::fs::write(attempt.join("worker_prelaunch_failed.v1.json"), b"{").unwrap();
        assert!(load_durable_projection(store.root(), &context, None, &mut None).is_err());

        let (_directory, store, context, _catalog, attempt, _) = prelaunch_failed_fixture();
        std::fs::write(
            attempt.join(crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_FILE),
            b"output observation present",
        )
        .unwrap();
        assert!(load_durable_projection(store.root(), &context, None, &mut None).is_err());

        let (_directory, store, context, mut catalog, _attempt, _) = prelaunch_failed_fixture();
        catalog.tasks[1].artifact_ids.push("artifact-unexpected".into());
        catalog.revision += 1;
        store.commit_run_catalog(&catalog).unwrap();
        assert!(load_durable_projection(store.root(), &context, None, &mut None).is_err());

        let (_directory, store, context, mut catalog, _attempt, _) = prelaunch_failed_fixture();
        catalog.tasks[1].observation = Some(fullmag_session::FmsObservationState::Live);
        catalog.revision += 1;
        store.commit_run_catalog(&catalog).unwrap();
        assert!(load_durable_projection(store.root(), &context, None, &mut None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn prelaunch_failure_rejects_symlinked_receipts() {
        let (directory, store, context, _catalog, attempt, _) = prelaunch_failed_fixture();
        let target = directory.path().join("receipt-target.json");
        std::fs::write(&target, b"{}").unwrap();
        let proof = attempt.join("worker_prelaunch_failed.v1.json");
        std::fs::remove_file(&proof).unwrap();
        std::os::unix::fs::symlink(target, proof).unwrap();
        assert!(load_durable_projection(store.root(), &context, None, &mut None).is_err());
    }

    #[test]
    fn prelaunch_failure_proof_rejects_catalog_changes_after_the_projection_snapshot() {
        let (_directory, store, _context, catalog, _attempt, _) = prelaunch_failed_fixture();
        let mut changed = catalog.clone();
        changed.tasks[1].lifecycle = fullmag_session::FmsTaskLifecycle::Running;
        changed.tasks[1].attempt_id = Some("attempt-later".into());
        changed.tasks[1].ownership_epoch = Some(1);
        changed.tasks[1].resource_id = Some("resource-later".into());
        changed.revision += 1;
        assert_eq!(changed.tasks[0], catalog.tasks[0]);
        store.commit_run_catalog(&changed).unwrap();

        let error = crate::accepted_study_worker::prelaunch_failure_proves_applied_start(
            &store,
            &catalog,
            &catalog.tasks[0],
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("catalog changed since its projection snapshot"));
    }

    #[test]
    fn prelaunch_failure_requires_exact_study_task_coverage_and_terminal_catalog_evidence() {
        let (_directory, store, context, _catalog, _attempt, _) =
            prelaunch_failed_fixture_with_chain(false);
        let error = load_durable_projection(store.root(), &context, None, &mut None).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("accepted_projection_artifact_catalog_required"));

        let (_directory, store, context, mut catalog, _attempt, _) = prelaunch_failed_fixture();
        catalog.tasks[1].lifecycle = fullmag_session::FmsTaskLifecycle::Running;
        catalog.tasks[1].attempt_id = Some("attempt-later".into());
        catalog.tasks[1].ownership_epoch = Some(1);
        catalog.tasks[1].resource_id = Some("resource-later".into());
        catalog.revision += 1;
        store.commit_run_catalog(&catalog).unwrap();
        let error = load_durable_projection(store.root(), &context, None, &mut None).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("accepted_projection_artifact_catalog_required"));

        let (_directory, store, context, mut catalog, _attempt, _) = prelaunch_failed_fixture();
        catalog.tasks.swap(1, 2);
        catalog.revision += 1;
        store.commit_run_catalog(&catalog).unwrap();
        let error = load_durable_projection(store.root(), &context, None, &mut None).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("accepted_projection_artifact_catalog_required"));

        let (_directory, store, context, mut catalog, _attempt, _) = prelaunch_failed_fixture();
        catalog.tasks[2].input_fingerprint = "f".repeat(64);
        catalog.revision += 1;
        store.commit_run_catalog(&catalog).unwrap();
        assert!(load_durable_projection(store.root(), &context, None, &mut None).is_err());

        let (_directory, store, context, _catalog) = succeeded_projection_fixture();
        std::fs::remove_file(store.root().join(format!(
            "runs/{}/artifact_catalog.json", context.run_id,
        )))
        .unwrap();
        let error = load_durable_projection(store.root(), &context, None, &mut None).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("accepted_projection_artifact_catalog_required"));

        let (_directory, store, context, _) = succeeded_projection_fixture();
        let projection = load_durable_projection(store.root(), &context, None, &mut None)
            .unwrap()
            .unwrap();
        let cursor = pending_cursor(&context, &projection);
        std::fs::remove_file(store.root().join(format!(
            "runs/{}/artifact_catalog.json", context.run_id,
        )))
        .unwrap();
        let error = load_durable_projection(store.root(), &context, Some(&cursor), &mut None)
            .unwrap_err();
        assert_eq!(error.code.as_deref(), Some("accepted_projection_artifact_catalog_disappeared"));
    }

    #[tokio::test]
    async fn failed_run_fails_only_its_bound_stop_command() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mut snapshot = state.current_live_state.read().await.as_ref().unwrap().clone();
        let run_id = snapshot.session.run_id.clone();
        let session_id = snapshot.session.session_id.clone();
        snapshot.run = Some(serde_json::from_value(json!({
            "run_id": run_id,
            "session_id": session_id,
            "status": "failed",
            "total_steps": 0,
            "artifact_dir": ""
        })).unwrap());
        for (seq, id, target) in [
            (1, "stop-current", run_id.as_str()),
            (2, "stop-other", "another-run"),
        ] {
            state.current_command_ledger.lock().await.push_back(serde_json::from_value(json!({
                "command": {
                    "seq": seq, "command_id": id, "kind": "stop", "created_at_unix_ms": 1,
                    "target": {"kind": "run", "run_id": target}
                },
                "status": "accepted"
            })).unwrap());
        }

        complete_bound_command(&state, &snapshot, None, &[], "failed", None).await.unwrap();

        let ledger = state.current_command_ledger.lock().await;
        assert_eq!(ledger[0].status, crate::types::CommandLifecycleState::Failed);
        assert_eq!(ledger[0].completion_status, Some(crate::types::CommandCompletionState::Failed));
        assert!(ledger[0].completed_at_unix_ms.is_some_and(|timestamp| timestamp > 0));
        assert_eq!(ledger[1].status, crate::types::CommandLifecycleState::Accepted);
    }

    #[tokio::test]
    async fn stop_completion_requires_every_task_proof_for_the_current_run() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let snapshot = state.current_live_state.read().await.as_ref().unwrap().clone();
        state.current_command_ledger.lock().await.push_back(serde_json::from_value(json!({
            "command":{"seq":1,"command_id":"stop-command","kind":"stop","created_at_unix_ms":1},
            "status":"accepted"
        })).unwrap());
        let proof = |run_id: &str, task_id: &str| (task_id.to_owned(), format!("cancel-live-{}",
            fullmag_session::hex_sha256(format!("stop-command\0{run_id}\0{task_id}").as_bytes())));
        for proofs in [
            Vec::new(),
            vec![proof("other-run", "task-a")],
            vec![proof(&snapshot.session.run_id, "task-a"), proof("other-run", "task-b")],
        ] {
            complete_bound_command(&state, &snapshot, Some("live-preparation-mesh-command"),
                &proofs, "cancelled", None).await.unwrap();
            assert_eq!(state.current_command_ledger.lock().await[0].status,
                crate::types::CommandLifecycleState::Accepted);
        }
        complete_bound_command(&state, &snapshot, Some("live-preparation-mesh-command"),
            &[proof(&snapshot.session.run_id, "task-a")], "cancelled", None).await.unwrap();
        assert_eq!(state.current_command_ledger.lock().await[0].completion_status,
            Some(crate::types::CommandCompletionState::Cancelled));
    }

    #[test]
    fn preclaim_cancellation_rejects_an_incomplete_study_task_catalog() {
        let (_directory, store, context, mut catalog) = preclaim_cancelled_fixture();
        assert_eq!(catalog.tasks.len(), 2);
        catalog.tasks.pop();
        std::fs::write(store.root().join(format!("runs/{}/run_catalog.json", context.run_id)),
            serde_json::to_vec(&catalog).unwrap()).unwrap();
        assert!(load_durable_projection(store.root(), &context, None, &mut None).is_err());
        assert!(store.read_artifact_catalog(&context.run_id).unwrap().is_none());
    }

    #[test]
    fn missing_artifacts_exception_refuses_every_non_cancelled_or_mixed_catalog() {
        use fullmag_session::FmsTaskLifecycle::*;
        let (_directory, store, _context, catalog) = preclaim_cancelled_fixture();
        for lifecycle in [Accepted, Queued, Preparing, Running, Stopping, Succeeded, Failed, Interrupted] {
            let mut changed = catalog.clone();
            changed.tasks[0].lifecycle = lifecycle;
            assert!(!preclaim_cancelled_without_artifacts(&store, &changed).unwrap());
            changed.tasks.push(catalog.tasks[0].clone());
            assert!(!preclaim_cancelled_without_artifacts(&store, &changed).unwrap());
        }
        let mut empty = catalog.clone();
        empty.tasks.clear();
        assert!(!preclaim_cancelled_without_artifacts(&store, &empty).unwrap());
    }

    #[test]
    fn missing_artifacts_exception_refuses_claimed_state_and_unknown_cancellation_scope() {
        let (_directory, store, context, catalog) = preclaim_cancelled_fixture();
        let mut claimed = catalog.clone();
        claimed.tasks[0].attempt_id = Some("attempt".into());
        claimed.tasks[0].ownership_epoch = Some(1);
        claimed.tasks[0].resource_id = Some("cpu".into());
        assert!(!preclaim_cancelled_without_artifacts(&store, &claimed).unwrap());
        for field in ["ownership_epoch", "resolved_input_fingerprint", "artifact_ids", "coordinator_watermark"] {
            let mut changed = catalog.clone();
            match field {
                "ownership_epoch" => changed.tasks[0].ownership_epoch = Some(1),
                "resolved_input_fingerprint" => changed.tasks[0].resolved_input_fingerprint = Some("b".repeat(64)),
                "artifact_ids" => changed.tasks[0].artifact_ids.push("artifact".into()),
                _ => changed.tasks[0].coordinator_watermark = Some(Default::default()),
            }
            assert!(!preclaim_cancelled_without_artifacts(&store, &changed).unwrap());
        }
        let mut replaced = catalog.clone();
        replaced.tasks[0].input_fingerprint = "b".repeat(64);
        assert!(preclaim_cancelled_without_artifacts(&store, &replaced).is_err());
        std::fs::remove_file(store.root().join(format!("runs/{}/task_cancellation_intents/{}.json",
            context.run_id, catalog.tasks[0].task_id))).unwrap();
        let projection = load_durable_projection(store.root(), &context, None, &mut None).unwrap().unwrap();
        assert!(projection.terminal_without_outputs);
        assert!(projection.preclaim_cancellations.is_empty());
    }

    #[test]
    fn preclaim_cancellation_without_artifacts_keeps_live_binding_fences() {
        let (_directory, store, context, _catalog) = preclaim_cancelled_fixture();
        for field in ["api_instance_id", "session_id", "session_epoch", "scene_revision", "run_id"] {
            let mut stale = context.clone();
            match field {
                "api_instance_id" => stale.api_instance_id = "other-api".into(),
                "session_id" => stale.session_id = "other-session".into(),
                "session_epoch" => stale.session_epoch += 1,
                "scene_revision" => stale.scene_revision += 1,
                _ => stale.run_id = "other-run".into(),
            }
            assert!(!matches!(load_durable_projection(store.root(), &stale, None, &mut None), Ok(Some(_))));
        }
    }

    #[test]
    fn preclaim_exception_does_not_accept_an_invalid_existing_artifact_catalog() {
        let (_directory, store, context, _catalog) = preclaim_cancelled_fixture();
        let path = store.root().join(format!("runs/{}/artifact_catalog.json", context.run_id));
        for (run_id, revision) in [(context.run_id.as_str(), 0), ("other-run", 1)] {
            let catalog = fullmag_session::FmsArtifactCatalog {
                schema_version: fullmag_session::FMS_ARTIFACT_CATALOG_SCHEMA.into(), run_id: run_id.into(),
                revision, updated_at: chrono::Utc::now(), entries: Vec::new(),
            };
            std::fs::write(&path, serde_json::to_vec(&catalog).unwrap()).unwrap();
            assert!(load_durable_projection(store.root(), &context, None, &mut None).is_err());
        }
    }

    #[test]
    fn fdm_output_frame_uses_the_existing_field_admission_revision() {
        let request: crate::types::CurrentLiveSnapshotRequest = serde_json::from_value(json!({
            "session_id": "accepted-fdm-frame",
            "metadata": {"artifact_layout": {"backend": "fdm", "grid_cells": [2, 1, 1]}},
        }))
        .unwrap();
        let mut snapshot = crate::session::default_current_live_state(&request);
        snapshot.mesh_revision = 7;
        let frame = accepted_output_frame(&snapshot, 3, 1e-12).unwrap();
        assert_eq!(frame.topology_revision, "7");
        let mut fields = crate::types::LatestFields::default();
        fields.insert(
            "m".into(),
            json!({
                "values": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                "layout": {"backend": "fdm", "grid_cells": [2, 1, 1]},
                "source_step": 3,
                "source_time_seconds": 1e-12,
                "observation_frame": frame,
            }),
        );
        crate::session::apply_current_live_accepted_field_frame(
            &mut snapshot,
            CurrentLiveFieldFrameRequest {
                session_id: "accepted-fdm-frame".into(),
                latest_fields: Some(fields),
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
            },
            frame,
        )
        .expect("the producer frame must pass the existing FDM field-source admission");
        assert_eq!(
            snapshot.latest_fields.get("m").unwrap()["values"][1],
            json!([0.0, 1.0, 0.0])
        );
        assert!(snapshot.scalar_rows.is_empty());
    }

    #[test]
    fn manual_startup_poll_preserves_wait_gate_until_compute_release() {
        assert_eq!(
            projected_status_for_gate("waiting_for_compute", false),
            "waiting_for_solve"
        );
        assert_eq!(
            projected_status_for_gate("waiting_for_compute", true),
            "waiting_for_compute"
        );
        assert_eq!(projected_status_for_gate("running", false), "running");
    }

    #[test]
    fn canonical_study_order_wins_over_reused_solver_step_numbers() {
        fn state_output(
            task_order: usize,
            object_ref: &str,
            step: u64,
            time_s: f64,
        ) -> VerifiedOutput {
            VerifiedOutput {
                task_id: "task".into(), attempt_id: "attempt".into(), ownership_epoch: 1,
                task_order,
                step_id: "step".into(),
                case_id: "default".into(),
                object_ref: object_ref.into(),
                data_kind: "state".into(),
                accepted_state_ref: None,
                completion: None,
                decoded: fullmag_application::DecodedStudyArtifact::MagnetizationState(
                    fullmag_application::MagnetizationStateArtifact {
                        step,
                        time_s,
                        solver_dt_s: 0.1,
                        space_fingerprint: "layout".into(),
                        layout: json!({"grid_cells": [1, 1, 1]}),
                        provenance: json!({"source": "accepted"}),
                        values: vec![[0.0, 0.0, 1.0]],
                        native_state_snapshot: None,
                        native_node_map: None,
                    },
                ),
            }
        }

        let outputs = [
            state_output(0, "first", 99, 99.0),
            state_output(1, "second", 1, 0.1),
        ];
        let latest = outputs
            .iter()
            .max_by(|left, right| compare_magnetization_outputs(left, right))
            .expect("one accepted state output");
        assert_eq!(latest.object_ref, "second");
    }

    #[test]
    fn live_binding_rejects_stale_session_epoch_or_scene_revision() {
        let context = ProjectionContext {
            api_instance_id: "api".into(),
            session_id: "session".into(),
            session_epoch: 4,
            scene_revision: 9,
            execution_input: None,
            run_id: "run".into(),
            allow_api_instance_rebind: false,
        };
        let specification = json!({
            "parameters": {
                "live_workspace": {
                    "api_instance_id": "api",
                    "session_id": "session",
                    "session_epoch": 4,
                    "scene_revision": 9
                }
            }
        });
        assert!(validate_live_intent(&context, &specification).is_ok());
        let mut stale = specification.clone();
        stale["parameters"]["live_workspace"]["scene_revision"] = json!(10);
        assert!(validate_live_intent(&context, &stale).is_err());
    }

    #[test]
    fn running_capabilities_require_the_worker_realization_of_the_planned_engine() {
        use fullmag_runner::RuntimeEngineId;
        assert_eq!(planned_realization_lane(RuntimeEngineId::FdmCpuReference), Some("fdm_cpu"));
        assert_eq!(planned_realization_lane(RuntimeEngineId::FdmCuda), Some("fdm_gpu"));
        assert_eq!(planned_realization_lane(RuntimeEngineId::FemCpuNative), Some("fem_cpu"));
        assert_eq!(planned_realization_lane(RuntimeEngineId::FemNativeGpu), Some("fem_gpu"));
        // Eigen and frequency-response engines never stream live LLG fields.
        assert_eq!(planned_realization_lane(RuntimeEngineId::FemEigenCpuBaseline), None);
    }

    #[test]
    fn live_binding_rebinds_api_instance_only_for_process_local_reattach() {
        let mut context = ProjectionContext {
            api_instance_id: "new-api".into(),
            session_id: "session".into(),
            session_epoch: 1,
            scene_revision: 4,
        execution_input: None,
            run_id: "run".into(),
            allow_api_instance_rebind: true,
        };
        let specification = json!({
            "parameters": {
                "live_workspace": {
                    "api_instance_id": "old-api",
                    "session_id": "session",
                    "session_epoch": 1,
                    "scene_revision": 4
                }
            }
        });
        assert!(validate_live_intent(&context, &specification).is_ok());
        context.allow_api_instance_rebind = false;
        assert!(validate_live_intent(&context, &specification).is_err());
    }

    #[test]
    fn projection_cursor_cannot_skip_a_new_live_run_with_reused_revisions() {
        let context = ProjectionContext {
            api_instance_id: "instance".into(),
            session_id: "session-b".into(),
            session_epoch: 2,
            scene_revision: 7,
            execution_input: None,
            run_id: "run-b".into(),
            allow_api_instance_rebind: false,
        };
        let previous = ProjectionCursor {
            preparation_key: None,
            api_instance_id: "instance".into(),
            session_id: "session-a".into(),
            session_epoch: 1,
            scene_revision: 7,
            execution_input_sha256: None,
            run_id: "run-a".into(),
            run_revision: 1,
            artifact_revision: Some(1),
            status: "running",
            solver_profile_identity: None,
            solver_profile_provenance_key: None,
            active_limit_approval: None,
            latest_output_identity: None,
            latest_state_order: None,
            live_observation_identity: None,
            live_observation_sequence: None,
            live_magnetization_sequence: None,
            live_field_sequence: None,
            live_modal_progress_identity: None,
            live_modal_progress_sequence: None,
            stage_execution: crate::session::accepted_stage_execution_state(
                Vec::new(),
                crate::types::RuntimeLifecycleState::Unknown,
            ),
            stage_journal_details: StageJournalDetailsCache::new(),
            stage_journal_pending: false,
            stage_journal_identity: String::new(),
            stage_journal_retry_after: None,
            stage_journal_retry_delay: Duration::ZERO,
            recovered_modal_solution_set_id: None,
            solutions_commit_revision: None,
        };
        assert!(!cursor_matches_context(&previous, &context));
    }

    #[test]
    fn fem_domain_rejects_same_node_count_with_different_topology() {
        let topology = format!("sha256:{}", "a".repeat(64));
        let expected = FemProjectionDomainIdentity {
            backend: "fem",
            fe_order: 1,
            node_count: 3,
            topology_fingerprint: topology.clone(),
        };
        let matching = json!({
            "backend": "fem",
            "fe_order": 1,
            "n_nodes": 3,
            "topology_fingerprint": topology,
        });
        assert!(validate_fem_domain(&matching, &expected).is_ok());

        let mut different_topology = matching;
        different_topology["topology_fingerprint"] = json!(format!("sha256:{}", "b".repeat(64)));
        assert!(validate_fem_domain(&different_topology, &expected).is_err());
    }

    #[test]
    fn accepted_projection_requires_durable_stage_for_a_cached_domain() {
        let stage = fullmag_session::FmsAcceptedStagePreparationReceipt {
            schema_version: fullmag_session::FMS_ACCEPTED_STAGE_PREPARATION_RECEIPT_SCHEMA.into(),
            run_id: "run-a".into(),
            step_id: "stage-a".into(),
            task_id: "task-a".into(),
            input_fingerprint: "input-a".into(),
            preparation_id: "prep-a".into(),
            plan_fingerprint: "plan-a".into(),
            task_receipt_payload_sha256: "payload-a".into(),
        };
        assert!(!stage_receipt_matches_projection(
            None,
            Some(&stage),
            "run-a",
            "stage-a",
            "prep-a",
            "plan-a",
        ));
        assert!(stage_receipt_matches_projection(
            Some(&stage),
            Some(&stage),
            "run-a",
            "stage-a",
            "prep-a",
            "plan-a",
        ));
        let mut next_stage = stage.clone();
        next_stage.preparation_id = "prep-b".into();
        assert!(!stage_receipt_matches_projection(
            Some(&next_stage),
            Some(&stage),
            "run-a",
            "stage-a",
            "prep-a",
            "plan-a",
        ));
    }

    #[test]
    fn accepted_state_reference_must_match_run_stage_and_preparation_domain() {
        let domain = format!("sha256:{}", "d".repeat(64));
        let reference = fullmag_quantities::AcceptedStateRef {
            id: fullmag_quantities::AcceptedStateId {
                run_id: "run-1".into(),
                stage_id: Some("stage-2".into()),
                accepted_step: 1,
                clock_digest: format!("sha256:{}", "a".repeat(64)),
                state_digest: format!("sha256:{}", "b".repeat(64)),
                domain_digest: domain.clone(),
                plan_digest: format!("sha256:{}", "c".repeat(64)),
            },
            generation: fullmag_quantities::AcceptedStateGeneration {
                runtime_epoch: 1,
                accepted_revision: 1,
            },
        };
        assert!(accepted_state_ref_matches_plan(
            Some(&reference),
            "run-1",
            "stage-2",
            domain.as_str(),
        ));
        assert!(!accepted_state_ref_matches_plan(
            Some(&reference),
            "run-1",
            "stage-1",
            "sha256:domain",
        ));
        assert!(!accepted_state_ref_matches_plan(
            Some(&reference),
            "run-1",
            "stage-2",
            "sha256:other",
        ));
    }

    #[test]
    fn completed_modal_projection_accepts_v2_manifest_from_cas_when_attempt_dir_is_deleted() {
        use fullmag_application::{
            ModalEigenManifestMember, ModalEigenManifestOwner, ModalEigenManifestV2,
            MODAL_EIGEN_MANIFEST_CODEC_ID, MODAL_EIGEN_MANIFEST_CODEC_VERSION,
            MODAL_EIGEN_MANIFEST_SCHEMA_V2, MODAL_EIGEN_OUTPUT_PORT,
        };
        use fullmag_authoring::{StudyPortDataKind, StudyPrimitiveStageKind, StudyStepKind};
        use fullmag_session::*;

        let (_directory, store, context, mut run) = succeeded_projection_fixture();
        let mut accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &fullmag_application::RunId::parse(context.run_id.clone()).unwrap(),
            &fullmag_application::ProjectId::parse("project-cancel").unwrap(),
        )
        .unwrap();
        let step = &mut accepted.lowered.steps[0];
        step.kind = StudyStepKind::Primitive {
            stage_kind: StudyPrimitiveStageKind::Eigenmodes,
        };
        step.outputs = vec![fullmag_authoring::StudyOutputPort {
            port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
            data_kind: StudyPortDataKind::Artifact,
        }];
        let step_id = step.step_id.clone();
        let task_id = task_id_for_study_step(&context.run_id, &step_id).unwrap();
        let task = run
            .tasks
            .iter_mut()
            .find(|task| task.task_id == task_id)
            .unwrap();
        task.artifact_ids.clear();
        let attempt_id = task.attempt_id.clone().unwrap();
        let epoch = task.ownership_epoch.unwrap();

        let runtime_id = format!("runtime:modal:{attempt_id}:epoch-{epoch}");
        let manifest_v1_bytes = serde_json::to_vec(&json!({
            "schema_version": "frequency_domain_manifest.v1",
            "study_product": "modal_eigen",
            "scope_id": "scope:modal-eigen",
            "session_id": context.session_id,
            "run_id": context.run_id,
            "stage_id": step_id,
            "stage_kind": "eigenmodes",
            "runtime_id": runtime_id,
        }))
        .unwrap();
        let solver_diag_bytes = serde_json::to_vec(&json!({
            "schema_version": "eigen_solver_diagnostics.v1",
            "accepted_mode_count": 3,
            "block_residuals": {
                "certified": true,
                "eps_full": 1.2e-11,
                "certification_tolerance": 1.0e-8
            }
        }))
        .unwrap();
        let spectrum_bytes = serde_json::to_vec(&json!({
            "schema_version": "eigen_spectrum.v2",
            "mode_count": 3,
            "k_point_count": 1,
            "modes": []
        }))
        .unwrap();
        let fd_ref = store.cas().put(&manifest_v1_bytes).unwrap();
        let solver_ref = store.cas().put(&solver_diag_bytes).unwrap();
        let spectrum_ref = store.cas().put(&spectrum_bytes).unwrap();
        let gen_tmp = tempfile::tempdir().unwrap();
        let v2_commit = fullmag_runner::artifact_generation::publish_immutable(
            gen_tmp.path(),
            Some(fullmag_runner::artifact_generation::PublicationOwner {
                run_id: context.run_id.clone(),
                stage_id: step_id.clone(),
                stage_kind: "eigenmodes".into(),
            }),
            vec![
                (
                    "frequency_domain/manifest.v1.json".into(),
                    manifest_v1_bytes.clone(),
                ),
                (
                    "eigen/diagnostics/solver.v1.json".into(),
                    solver_diag_bytes.clone(),
                ),
                ("eigen/spectrum.v2.json".into(), spectrum_bytes.clone()),
            ],
        )
        .unwrap();
        let gen_id = v2_commit.generation_id.clone();
        let total_bytes =
            (manifest_v1_bytes.len() + solver_diag_bytes.len() + spectrum_bytes.len()) as u64;
        let modal_v2 = ModalEigenManifestV2 {
            schema_version: MODAL_EIGEN_MANIFEST_SCHEMA_V2.into(),
            generation_id: gen_id.clone(),
            commit: serde_json::to_value(&v2_commit).unwrap(),
            owner: ModalEigenManifestOwner {
                session_id: context.session_id.clone(),
                run_id: context.run_id.clone(),
                step_id: step_id.clone(),
                stage_kind: "eigenmodes".into(),
                task_id: task_id.clone(),
                attempt_id: attempt_id.clone(),
                ownership_epoch: epoch,
                runtime_id: runtime_id.clone(),
            },
            logical_bytes: total_bytes,
            unique_cas_bytes: total_bytes,
            member_count: 3,
            members: std::collections::BTreeMap::from([
                (
                    "frequency_domain/manifest.v1.json".into(),
                    ModalEigenManifestMember {
                        object_ref: fd_ref,
                        byte_length: manifest_v1_bytes.len() as u64,
                    },
                ),
                (
                    "eigen/diagnostics/solver.v1.json".into(),
                    ModalEigenManifestMember {
                        object_ref: solver_ref,
                        byte_length: solver_diag_bytes.len() as u64,
                    },
                ),
                (
                    "eigen/spectrum.v2.json".into(),
                    ModalEigenManifestMember {
                        object_ref: spectrum_ref,
                        byte_length: spectrum_bytes.len() as u64,
                    },
                ),
            ]),
            recovery: None,
        };
        let modal_v2_bytes =
            fullmag_application::encode_modal_eigen_manifest_v2(&modal_v2).unwrap();
        let modal_v2_ref = store.cas().put(&modal_v2_bytes).unwrap();

        let output_id = "modal-eigen-v2-output";
        let output_manifest = FmsStudyOutputManifest {
            schema_version: FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V1.into(),
            run_id: context.run_id.clone(),
            task_id: task_id.clone(),
            step_id: step_id.clone(),
            attempt_id: attempt_id.clone(),
            ownership_epoch: epoch,
            accepted_state_ref: None,
            observation_source: None,
            outputs: vec![FmsStudyOutputManifestEntry {
                port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
                case_id: "default".into(),
                data_kind: "artifact".into(),
                codec_id: MODAL_EIGEN_MANIFEST_CODEC_ID.into(),
                codec_version: MODAL_EIGEN_MANIFEST_CODEC_VERSION.into(),
                artifact_id: output_id.into(),
                object_ref: modal_v2_ref.clone(),
                content_sha256: modal_v2_ref.clone(),
            }],
        };
        let output_manifest_ref = store
            .cas()
            .put(&serde_json::to_vec(&output_manifest).unwrap())
            .unwrap();
        let artifacts = FmsArtifactCatalog {
            schema_version: FMS_ARTIFACT_CATALOG_SCHEMA.into(),
            run_id: context.run_id.clone(),
            revision: 1,
            updated_at: chrono::Utc::now(),
            entries: vec![
                FmsArtifactCatalogEntry {
                    artifact_id: output_id.into(),
                    task_id: task_id.clone(),
                    attempt_id: attempt_id.clone(),
                    ownership_epoch: epoch,
                    logical_path: "modal_eigen_manifest.v2.json".into(),
                    artifact_type: "artifact".into(),
                    content_sha256: modal_v2_ref.clone(),
                    object_ref: Some(modal_v2_ref),
                    status: FmsArtifactStatus::Published,
                    required: true,
                    study_output: Some(FmsStudyArtifactOutput {
                        step_id: step_id.clone(),
                        port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
                        case_id: "default".into(),
                    }),
                },
                FmsArtifactCatalogEntry {
                    artifact_id: "modal-manifest-v2-entry".into(),
                    task_id: task_id.clone(),
                    attempt_id: attempt_id.clone(),
                    ownership_epoch: epoch,
                    logical_path: "study_outputs.v1.json".into(),
                    artifact_type: "study_output_manifest".into(),
                    content_sha256: output_manifest_ref.clone(),
                    object_ref: Some(output_manifest_ref),
                    status: FmsArtifactStatus::Published,
                    required: true,
                    study_output: None,
                },
            ],
        };
        artifacts.validate().unwrap();
        task.artifact_ids = artifacts
            .entries
            .iter()
            .map(|entry| entry.artifact_id.clone())
            .collect();

        // Notice worker-attempts/ does not exist on disk at all!
        let store = Arc::new(store);
        let projected = completed_modal_eigen_root(
            &store,
            &accepted,
            &context,
            &run,
            Some(&artifacts),
            Some(64 * 1024 * 1024),
        )
        .expect("v2 CAS modal manifest should project without worker-attempts")
        .expect("projected modal output expected");
        assert!(!projected.is_recovered);
        assert_eq!(projected.step_id, step_id);
        assert_eq!(projected.source.generation_id(), Some(gen_id.as_str()));
        assert!(projected.analysis_root().is_none());

        let mut stage_execution = build_stage_execution(
            &accepted,
            &run.tasks,
            None,
            &[],
            &StageJournalDetailsCache::new(),
            "completed",
        )
        .unwrap();
        associate_completed_modal_manifest_ref(&mut stage_execution, &projected).unwrap();
        let modal_stage = stage_execution
            .stages
            .iter()
            .find(|stage| stage.stage_id.as_deref() == Some(step_id.as_str()))
            .unwrap();
        assert_eq!(
            modal_stage.status,
            crate::types::StageLifecycleState::Completed
        );
        assert!(modal_stage.converged);
        assert_eq!(modal_stage.progress_label.as_deref(), Some("3 modes"));
        assert!(modal_stage
            .artifact_refs
            .iter()
            .any(|r| r == MODAL_FREQUENCY_DOMAIN_MANIFEST_PATH));
    }

    #[test]
    fn completed_modal_projection_projects_recovered_failed_run_without_artifact_catalog_or_attempt_dir() {
        use crate::accepted_study_worker::recovered_modal_publication::{
            recover_modal_publication, tests::setup_failed_modal_attempt,
            RecoverModalPublicationRequest,
        };

        let fixture = setup_failed_modal_attempt(false);
        let recovery = recover_modal_publication(
            &fixture.store,
            &fixture.run_id,
            &RecoverModalPublicationRequest {
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                reason: "verify projection of recovered failed run without attempt dir".into(),
            },
        )
        .expect("recover modal publication");

        // Remove BOTH worker-attempts/ AND any artifact_catalog to prove single-stage
        // failed runs without artifact_catalog still project from recovered SolutionSet.
        std::fs::remove_dir_all(&fixture.attempt_dir).expect("delete attempt dir");
        let artifact_catalog_path = fixture
            .store
            .root()
            .join(format!("runs/{}/artifact_catalog.json", fixture.run_id));
        if artifact_catalog_path.exists() {
            std::fs::remove_file(&artifact_catalog_path).unwrap();
        }

        let store = Arc::new(fullmag_session::SessionStore::open_existing(fixture.store.root()).unwrap());
        let run = store.read_run_catalog(&fixture.run_id).unwrap().unwrap();
        let intent = store.read_run_intent(&fixture.run_id).unwrap().unwrap();
        let spec: fullmag_application::RunSpecification =
            serde_json::from_value(intent.specification).unwrap();
        let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &spec.run_id,
            &spec.snapshot.project_id,
        )
        .unwrap();
        let context = ProjectionContext {
            session_id: fixture.session_id.clone(),
            run_id: fixture.run_id.clone(),
            session_epoch: 1,
            scene_revision: 1,
            execution_input: None,
            api_instance_id: "api-recovered".into(),
            allow_api_instance_rebind: true,
        };

        let projected = completed_modal_eigen_root(
            &store,
            &accepted,
            &context,
            &run,
            None,
            None,
        )
        .expect("recovered modal SolutionSet should project even with catalog == None")
        .expect("recovered modal projection expected");

        assert!(projected.is_recovered);
        assert_eq!(projected.step_id, fixture.step_id);
        assert_eq!(
            projected.recovery_solution_set_id.as_deref(),
            Some(recovery.solution_set_id.as_str())
        );
        assert_eq!(
            projected.source.generation_id(),
            Some(fixture.generation_id.as_str())
        );
        assert!(projected.analysis_root().is_none());

        let mut stage_execution = build_stage_execution(
            &accepted,
            &run.tasks,
            None,
            &[],
            &StageJournalDetailsCache::new(),
            "failed",
        )
        .unwrap();
        associate_completed_modal_manifest_ref(&mut stage_execution, &projected).unwrap();
        let modal_stage = stage_execution
            .stages
            .iter()
            .find(|stage| stage.stage_id.as_deref() == Some(fixture.step_id.as_str()))
            .unwrap();
        // Failed lifecycle MUST be preserved while attaching verified recovered manifest refs!
        assert_eq!(modal_stage.status, crate::types::StageLifecycleState::Failed);
        assert_eq!(modal_stage.progress_label.as_deref(), Some("2 modes"));
        assert!(modal_stage
            .artifact_refs
            .iter()
            .any(|r| r == MODAL_FREQUENCY_DOMAIN_MANIFEST_PATH));
    }

    #[tokio::test]
    async fn poll_once_updates_solutions_dir_mtime_for_unrecovered_failed_run_and_projects_later_recovery() {
        use crate::accepted_study_worker::recovered_modal_publication::{
            recover_modal_publication, tests::setup_failed_modal_attempt,
            RecoverModalPublicationRequest,
        };

        let fixture = setup_failed_modal_attempt(false);
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let (session_epoch, scene_revision, execution_input) = {
            let mut guard = state.current_live_state.write().await;
            let snap = guard.as_mut().expect("live snapshot");
            snap.session.session_id = fixture.session_id.clone();
            snap.session.run_id = fixture.run_id.clone();
            snap.run = Some(crate::types::RunManifest {
                run_id: fixture.run_id.clone(),
                session_id: fixture.session_id.clone(),
                status: "running".into(),
                total_steps: 0,
                final_time: None,
                final_e_ex: None,
                final_e_demag: None,
                final_e_ext: None,
                final_e_ani: None,
                final_e_dmi: None,
                final_e_rotated_dmi: None,
                final_e_total: None,
                artifact_dir: String::new(),
            });
            let scene = snap
                .scene_document
                .get_or_insert_with(fullmag_authoring::SceneDocument::default);
            let exec_input = crate::live_execution_binding::input_identity(scene).unwrap();
            (
                state
                    .current_live_session_epoch
                    .load(std::sync::atomic::Ordering::Acquire),
                scene.revision,
                exec_input,
            )
        };
        let state = {
            let mut s = (*state).clone();
            s.submit_store_root = Some(fixture.store.root().to_path_buf());
            Arc::new(s)
        };

        // Bind the fixture RunIntent's live_workspace metadata to this AppState instance/scene.
        let run_intent_path = fixture
            .store
            .root()
            .join(format!("runs/{}/run_intent.json", fixture.run_id));
        let original_intent_bytes = std::fs::read(&run_intent_path).unwrap();
        let mut updated_spec = fixture
            .store
            .read_run_intent(&fixture.run_id)
            .unwrap()
            .unwrap();
        let mut spec_val = updated_spec.specification.clone();
        spec_val["parameters"]["live_workspace"] = serde_json::json!({
            "api_instance_id": state.request_scope_instance_id,
            "session_id": fixture.session_id,
            "session_epoch": session_epoch,
            "scene_revision": scene_revision,
            "execution_input": execution_input,
        });
        let mut rehashed_intent = fullmag_session::FmsRunIntent::new(
            &fixture.run_id,
            &updated_spec.idempotency_key,
            spec_val,
        );
        rehashed_intent.accepted_at = updated_spec.accepted_at;
        rehashed_intent.definition_object_ref = updated_spec.definition_object_ref.take();
        rehashed_intent.study_object_ref = updated_spec.study_object_ref.take();
        rehashed_intent.study_catalog_object_ref = updated_spec.study_catalog_object_ref.take();
        rehashed_intent.asset_object_refs = updated_spec.asset_object_refs;
        let rehashed_intent_bytes = serde_json::to_vec(&rehashed_intent).unwrap();
        std::fs::write(&run_intent_path, &rehashed_intent_bytes).unwrap();

        let mut cursor = None;
        let mut study_cache = None;
        let mut published_demand = None;

        // Tick 1: project initial failed eigenmodes run (unrecovered, no solutions/ dir yet).
        poll_once(&state, &mut cursor, &mut study_cache, &mut published_demand, None)
            .await
            .expect("initial poll_once");
        let c1 = cursor.as_ref().expect("cursor populated after initial poll");
        assert_eq!(c1.status, "failed");
        assert!(c1.recovered_modal_solution_set_id.is_none());
        let initial_rev = c1.solutions_commit_revision.clone();

        // Publish a SolutionSet for an unrelated run, advancing solutions_commit_revision
        // without recovering this run.
        tokio::time::sleep(Duration::from_millis(20)).await;
        let unrelated_ref = fixture.store.cas().put(b"{}").unwrap();
        let unrelated_assessment = fullmag_quantities::ScientificAssessment {
            status: fullmag_quantities::ScientificAssessmentStatus::Unassessed,
            reason: Some("unrelated run solution".into()),
            evidence_artifact_ids: Vec::new(),
        };
        let unrelated_solution = fullmag_quantities::SolutionSet {
            schema_version: fullmag_quantities::SOLUTION_SET_SCHEMA_VERSION.into(),
            solution_set_id: "sol-unrelated-run".into(),
            revision: 1,
            run_id: "run-unrelated-1".into(),
            manifest_state: fullmag_quantities::SolutionSetManifestState::Closed,
            execution_status: fullmag_quantities::SolutionExecutionStatus::Succeeded,
            scientific_assessment: unrelated_assessment.clone(),
            provenance: fullmag_quantities::SolutionSetProvenance {
                run_spec_digest: format!("sha256:{}", "a".repeat(64)),
                model_digest: format!("sha256:{}", "b".repeat(64)),
                physics_digest: format!("sha256:{}", "c".repeat(64)),
                discretization_digest: format!("sha256:{}", "d".repeat(64)),
                resolved_plan_digest: format!("sha256:{}", "e".repeat(64)),
                acquisition_digest: format!("sha256:{}", "f".repeat(64)),
                seed_digest: None,
            },
            members: vec![fullmag_quantities::SolutionMember {
                member_id: "member-unrelated".into(),
                task_id: "task-unrelated".into(),
                attempt_id: "attempt-unrelated".into(),
                ownership_epoch: 1,
                case_id: Some("default".into()),
                stage_id: "stage:relax".into(),
                execution_status: fullmag_quantities::SolutionExecutionStatus::Succeeded,
                scientific_assessment: unrelated_assessment,
                artifacts: vec![fullmag_quantities::SolutionArtifactRef {
                    artifact_id: "unrelated-diag".into(),
                    kind: fullmag_quantities::SolutionArtifactKind::Diagnostic,
                    schema_id: "fullmag.test.unrelated@v1".into(),
                    object_ref: unrelated_ref,
                    byte_length: 2,
                    accepted_state: None,
                }],
            }],
            coverage: Vec::new(),
        };
        fixture
            .store
            .publish_solution_set(&unrelated_solution)
            .expect("publish unrelated SolutionSet");
        let unrelated_rev = solutions_commit_revision_sync(fixture.store.root());
        assert_ne!(unrelated_rev, initial_rev);

        // Creating an uncommitted SolutionSet directory (mkdir before manifest.json commit)
        // MUST NOT advance solutions_commit_revision, preventing the mkdir-before-manifest poll race.
        let uncommitted_dir = fixture
            .store
            .root()
            .join(format!("solutions/{}", "e".repeat(64)));
        std::fs::create_dir_all(&uncommitted_dir).unwrap();
        assert_eq!(
            solutions_commit_revision_sync(fixture.store.root()),
            unrelated_rev,
            "mkdir before manifest.json commit must not advance solutions_commit_revision"
        );
        std::fs::remove_dir_all(&uncommitted_dir).unwrap();

        // Tick 2: poll_once wakes up on committed revision change, sees current_recovery_id is still None,
        // and MUST record unrelated_rev on cursor so Tick 3 can skip reopening SessionStore.
        poll_once(&state, &mut cursor, &mut study_cache, &mut published_demand, None)
            .await
            .expect("poll_once after unrelated solutions/ publish");
        assert_eq!(
            cursor.as_ref().unwrap().solutions_commit_revision,
            unrelated_rev,
            "cursor must update solutions_commit_revision even when no recovery exists yet"
        );
        assert!(cursor
            .as_ref()
            .unwrap()
            .recovered_modal_solution_set_id
            .is_none());

        // Tick 3: prove should_skip_terminal actually skips opening SessionStore/run_catalog.json.
        let run_catalog_path = fixture
            .store
            .root()
            .join(format!("runs/{}/run_catalog.json", fixture.run_id));
        let backup_catalog_path = fixture
            .store
            .root()
            .join(format!("runs/{}/run_catalog.json.bak", fixture.run_id));
        std::fs::rename(&run_catalog_path, &backup_catalog_path).unwrap();
        poll_once(&state, &mut cursor, &mut study_cache, &mut published_demand, None)
            .await
            .expect("Tick 3 should skip terminal poll without reading run_catalog.json");
        assert!(study_cache.is_none());
        std::fs::rename(&backup_catalog_path, &run_catalog_path).unwrap();

        // Now recover THIS run's modal publication (with original RunIntent matching
        // immutable task input fingerprint) and delete attempt dir.
        tokio::time::sleep(Duration::from_millis(20)).await;
        std::fs::write(&run_intent_path, &original_intent_bytes).unwrap();
        let recovery = recover_modal_publication(
            &fixture.store,
            &fixture.run_id,
            &RecoverModalPublicationRequest {
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                reason: "post-failure modal recovery after poll skip".into(),
            },
        )
        .expect("recover modal publication");
        std::fs::write(&run_intent_path, &rehashed_intent_bytes).unwrap();
        std::fs::remove_dir_all(&fixture.attempt_dir).expect("delete attempt dir");

        // Tick 4: solutions/ mtime changed again -> poll_once invalidates cursor and projects recovery!
        poll_once(&state, &mut cursor, &mut study_cache, &mut published_demand, None)
            .await
            .expect("Tick 4 must detect recovery and project recovered SolutionSet");
        let c4 = cursor.as_ref().unwrap();
        assert_eq!(
            c4.recovered_modal_solution_set_id.as_deref(),
            Some(recovery.solution_set_id.as_str())
        );
        assert_eq!(c4.status, "failed");
        let snap = state.current_live_state.read().await.clone().unwrap();
        assert_eq!(snap.session.status, "awaiting_command");
        assert_eq!(
            snap.run.as_ref().map(|r| r.status.as_str()),
            Some("failed")
        );
        let modal_stage = snap
            .stage_execution
            .as_ref()
            .expect("stage_execution populated")
            .stages
            .iter()
            .find(|stage| stage.kind.as_deref() == Some("eigenmodes"))
            .expect("eigenmodes stage present");
        assert_eq!(modal_stage.status, crate::types::StageLifecycleState::Failed);
        assert!(modal_stage
            .artifact_refs
            .iter()
            .any(|r| r == MODAL_FREQUENCY_DOMAIN_MANIFEST_PATH));
    }

    #[tokio::test]
    async fn stage_recovery_poll_once_reobserves_a_settled_failed_run_after_an_exact_durable_retry() {
        use crate::accepted_study_worker::recovered_modal_publication::tests::setup_failed_modal_attempt;
        use crate::router_v2::handlers::persistence::projects::{
            retry_run_task_in_store, validate_run_task_retry_in_store,
        };

        let fixture = setup_failed_modal_attempt(false);
        let original_catalog = fixture
            .store
            .read_run_catalog(&fixture.run_id)
            .unwrap()
            .unwrap();
        let predecessor = original_catalog
            .tasks
            .iter()
            .find(|task| task.task_id != fixture.task_id)
            .unwrap()
            .clone();
        assert_eq!(predecessor.lifecycle, fullmag_session::FmsTaskLifecycle::Succeeded);
        let predecessor_workspace: crate::shared_json::SharedJson = json!({
            "accepted_run_id": fixture.run_id,
            "accepted_step_id": "relax",
            "accepted_task_id": predecessor.task_id,
            "accepted_artifact_ids": predecessor.artifact_ids.clone(),
            "accepted_anchor_sha256": fixture.relax_handoff_sha256.clone(),
        })
        .into();
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let (session_epoch, scene_revision, execution_input) = {
            let mut current = state.current_live_state.write().await;
            let snapshot = current.as_mut().expect("live snapshot");
            snapshot.session.session_id = fixture.session_id.clone();
            snapshot.session.run_id = fixture.run_id.clone();
            snapshot.run = Some(serde_json::from_value(json!({
                "run_id": fixture.run_id,
                "session_id": fixture.session_id,
                "status": "running",
                "total_steps": 0,
                "artifact_dir": ""
            }))
            .unwrap());
            snapshot.mesh_workspace = Some(predecessor_workspace.clone());
            let scene = snapshot
                .scene_document
                .get_or_insert_with(fullmag_authoring::SceneDocument::default);
            (
                state
                    .current_live_session_epoch
                    .load(std::sync::atomic::Ordering::Acquire),
                scene.revision,
                crate::live_execution_binding::input_identity(scene).unwrap(),
            )
        };
        let state = {
            let mut state = (*state).clone();
            state.submit_store_root = Some(fixture.store.root().to_path_buf());
            Arc::new(state)
        };
        state.insert_live_session(
            fixture.session_id.clone(),
            state.bound_session.clone(),
            true,
        );

        let run_intent_path = fixture
            .store
            .root()
            .join(format!("runs/{}/run_intent.json", fixture.run_id));
        let mut run_intent = fixture
            .store
            .read_run_intent(&fixture.run_id)
            .unwrap()
            .unwrap();
        let mut specification = run_intent.specification.clone();
        specification["parameters"]["live_workspace"] = json!({
            "api_instance_id": state.request_scope_instance_id,
            "session_id": fixture.session_id,
            "session_epoch": session_epoch,
            "scene_revision": scene_revision,
            "execution_input": execution_input.clone(),
        });
        let mut rebound_intent = fullmag_session::FmsRunIntent::new(
            &fixture.run_id,
            &run_intent.idempotency_key,
            specification,
        );
        rebound_intent.accepted_at = run_intent.accepted_at;
        rebound_intent.definition_object_ref = run_intent.definition_object_ref.take();
        rebound_intent.study_object_ref = run_intent.study_object_ref.take();
        rebound_intent.study_catalog_object_ref = run_intent.study_catalog_object_ref.take();
        rebound_intent.asset_object_refs = run_intent.asset_object_refs;
        std::fs::write(&run_intent_path, serde_json::to_vec(&rebound_intent).unwrap()).unwrap();

        let mut cursor = None;
        let mut study_cache = None;
        let mut published_demand = None;
        poll_once(&state, &mut cursor, &mut study_cache, &mut published_demand, None)
            .await
            .expect("initial failed run projection");
        let failed_cursor = cursor.as_ref().unwrap().clone();
        assert_eq!(failed_cursor.status, "failed");
        assert!(!failed_cursor.stage_journal_pending);
        let failed_snapshot = state.current_live_state.read().await.clone().unwrap();
        assert_eq!(failed_snapshot.mesh_workspace, Some(predecessor_workspace.clone()));
        assert!(failed_snapshot
            .stage_execution
            .as_ref()
            .unwrap()
            .stages
            .iter()
            .find(|stage| stage.stage_id.as_deref() == Some(fixture.step_id.as_str()))
            .is_some_and(|stage| stage.command_id.is_none()));

        // A different run cannot rearm the settled terminal cursor.
        let unrelated_wake = RetryProjectionWake {
            session_id: fixture.session_id.clone(),
            context_id: state.bound_session.context_id,
            session_epoch,
            run_id: "run-unrelated".into(),
            execution_input_sha256: execution_input.sha256.clone(),
            catalog_revision: original_catalog.revision.saturating_add(1),
        };
        let run_catalog_path = fixture
            .store
            .root()
            .join(format!("runs/{}/run_catalog.json", fixture.run_id));
        let hidden_catalog_path = run_catalog_path.with_extension("retry-wake-probe");
        std::fs::rename(&run_catalog_path, &hidden_catalog_path).unwrap();
        poll_once(
            &state,
            &mut cursor,
            &mut study_cache,
            &mut published_demand,
            Some(&unrelated_wake),
        )
        .await
        .expect("unrelated retry must retain the settled terminal fast path");
        assert_eq!(cursor.as_ref().unwrap(), &failed_cursor);
        std::fs::rename(&hidden_catalog_path, &run_catalog_path).unwrap();

        let run_intent = fixture
            .store
            .read_run_intent(&fixture.run_id)
            .unwrap()
            .unwrap();
        let specification: fullmag_application::RunSpecification =
            serde_json::from_value(run_intent.specification).unwrap();
        let project_id = specification.snapshot.project_id;
        let run_id = fullmag_application::RunId::parse(fixture.run_id.clone()).unwrap();
        let task_id = fullmag_application::TaskId::parse(fixture.task_id.clone()).unwrap();
        let validation = {
            let read = fixture.store.read_transaction().unwrap();
            validate_run_task_retry_in_store(
                &fixture.store,
                &read,
                &project_id,
                &run_id,
                &task_id,
                Some(original_catalog.revision),
            )
            .expect("exact failed attempt has a released process-exit proof")
        };
        assert_eq!(validation.attempt_id, fixture.attempt_id);
        assert_eq!(validation.ownership_epoch, fixture.ownership_epoch);
        assert_eq!(validation.catalog_revision, original_catalog.revision);

        let retry_request = crate::schemas::projects::ProjectRunTaskRetryRequest {
            retry_id: "retry-live-stage-exact".into(),
            expected_catalog_revision: validation.catalog_revision,
        };
        let (status, accepted) = retry_run_task_in_store(
            &fixture.store,
            &project_id,
            &run_id,
            &task_id,
            &retry_request,
        )
        .expect("commit and apply exact durable retry");
        assert_eq!(status, axum::http::StatusCode::ACCEPTED);
        assert_eq!(accepted.previous_attempt_id, fixture.attempt_id);
        assert_eq!(accepted.previous_ownership_epoch, fixture.ownership_epoch);

        let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
        state.register_session_projector(
            fixture.session_id.clone(),
            state.bound_session.context_id,
            cancel_tx.clone(),
        );
        let registration = register_retry_projection_waker(
            fixture.session_id.clone(),
            state.bound_session.context_id,
            cancel_tx,
        );
        assert!(wake_after_exact_retry(
            &state,
            &accepted.run_id,
            &accepted.task_id,
            accepted.catalog_revision,
        )
        .await);
        cancel_rx.changed().await.unwrap();
        assert!(!*cancel_rx.borrow());

        // The retry decision is durable before projection refresh. Replaying
        // the same identity remains idempotent while the live model is stale.
        let (replay_status, replay) = retry_run_task_in_store(
            &fixture.store,
            &project_id,
            &run_id,
            &task_id,
            &retry_request,
        )
        .expect("replay committed retry before projection refresh");
        assert_eq!(replay_status, axum::http::StatusCode::OK);
        assert_eq!(replay.retry_id, accepted.retry_id);
        assert_eq!(replay.catalog_revision, accepted.catalog_revision);
        assert!(wake_after_exact_retry(
            &state,
            &replay.run_id,
            &replay.task_id,
            replay.catalog_revision,
        )
        .await);

        let retried_catalog = fixture
            .store
            .read_run_catalog(&fixture.run_id)
            .unwrap()
            .unwrap();
        let queued_task = retried_catalog
            .tasks
            .iter()
            .find(|task| task.task_id == fixture.task_id)
            .unwrap();
        assert_eq!(queued_task.lifecycle, fullmag_session::FmsTaskLifecycle::Queued);
        assert_eq!(queued_task.attempt_id, None);
        let retained_predecessor = retried_catalog
            .tasks
            .iter()
            .find(|task| task.task_id == predecessor.task_id)
            .unwrap();
        assert_eq!(retained_predecessor.lifecycle, predecessor.lifecycle);
        assert_eq!(retained_predecessor.attempt_id, predecessor.attempt_id);
        assert_eq!(retained_predecessor.artifact_ids, predecessor.artifact_ids);

        let pending = pending_retry_projection_wake(&registration)
            .expect("durable retry must remain queued for projection");
        assert_eq!(pending.run_id, fixture.run_id);
        assert_eq!(pending.catalog_revision, accepted.catalog_revision);
        assert_eq!(pending.context_id, state.bound_session.context_id);

        // A temporarily missing catalog is an `Ok(None)`/deferred observation.
        // It must not consume the revision-fenced wake.
        std::fs::rename(&run_catalog_path, &hidden_catalog_path).unwrap();
        let _deferred = poll_once(
            &state,
            &mut cursor,
            &mut study_cache,
            &mut published_demand,
            Some(&pending),
        )
        .await;
        assert_eq!(cursor.as_ref().unwrap(), &failed_cursor);
        assert_eq!(pending_retry_projection_wake(&registration), Some(pending.clone()));
        std::fs::rename(&hidden_catalog_path, &run_catalog_path).unwrap();

        let retained_wake = pending_retry_projection_wake(&registration).unwrap();
        poll_once(
            &state,
            &mut cursor,
            &mut study_cache,
            &mut published_demand,
            Some(&retained_wake),
        )
        .await
        .expect("exact retry wake must reread the durable run catalog");
        let refreshed = cursor.as_ref().unwrap();
        assert_eq!(refreshed.run_revision, accepted.catalog_revision);
        assert_eq!(refreshed.run_revision, retried_catalog.revision);
        assert_ne!(refreshed.status, "failed");
        assert!(refreshed
            .stage_execution
            .stages
            .iter()
            .find(|stage| stage.stage_id.as_deref() == Some(fixture.step_id.as_str()))
            .is_some_and(|stage| stage.status == crate::types::StageLifecycleState::Pending));
        clear_observed_retry_projection_wake(
            &registration,
            &retained_wake,
            refreshed.run_revision,
        );
        assert!(pending_retry_projection_wake(&registration).is_none());
        let projected_snapshot = state.current_live_state.read().await.clone().unwrap();
        assert_eq!(projected_snapshot.mesh_workspace, Some(predecessor_workspace));
        state.cancel_session_projector(&fixture.session_id);
        drop(registration);
    }
}

#[cfg(test)]
mod operation_profile_projection_tests {
    use super::{profile_content_identity, replace_operation_profile, accepted_profile_candidate};
    use crate::schemas::diagnostics::SolverProfileResource;

    #[test]
    fn identical_profile_does_not_advance_revision() {
        let mut current = SolverProfileResource::default();
        current.revision = 17;
        let mut repeated = current.clone();
        repeated.revision = 1;
        assert_eq!(profile_content_identity(&current).unwrap(), profile_content_identity(&repeated).unwrap());
        assert!(!replace_operation_profile(&mut current, repeated).unwrap());
        assert_eq!(current.revision, 17);
        let mut changed = current.clone();
        changed.config.max_samples += 1;
        assert!(replace_operation_profile(&mut current, changed.clone()).unwrap());
        assert_eq!(current.revision, 18);
        assert!(!replace_operation_profile(&mut current, changed).unwrap());
        assert_eq!(current.revision, 18);
    }

    #[test]
    fn bounded_fem_step_snapshot_uses_the_existing_resource_and_revision_merge() {
        let mut state = fullmag_runner::SolverProfileState::new(fullmag_runner::SolverProfileConfig {
            enabled: true, sample_every: 1, sample_interval_wall_ms: 0, max_samples: 4,
            emit_engine_log: false, persist_artifact: true });
        let stats = fullmag_runner::StepStats { step: 1, time: 1e-12, dt: 1e-12, ..Default::default() };
        state.record_step(&stats); state.force_record_step(&stats);
        let candidate: SolverProfileResource = serde_json::from_value(serde_json::to_value(state.snapshot()).unwrap()).unwrap();
        let original = serde_json::to_value(&candidate.config).unwrap();
        let mut next = candidate.config.clone(); next.enabled = false; next.max_samples = 128;
        let candidate = accepted_profile_candidate(candidate, Some(next));
        assert_eq!(serde_json::to_value(&candidate.config).unwrap(), original);
        assert_eq!(candidate.latest_samples.len(), 2);
        let mut current = SolverProfileResource::default();
        assert!(replace_operation_profile(&mut current, candidate.clone()).unwrap());
        assert_eq!(current.latest_samples.len(), 2);
        assert!(current.operation_samples.is_empty());
        assert!(!replace_operation_profile(&mut current, candidate).unwrap());
    }

    #[test]
    fn execution_config_survives_next_admission_overlay() {
        let mut profile = SolverProfileResource::default();
        let execution = profile.config.clone();
        let sample = serde_json::json!({"execution_config": execution,
            "sequence": 0, "operation_id": "antenna.closed_loop.inspect", "outcome": "completed",
            "total_wall_time_ns": 100, "native_operator_wall_ns": 80, "phases": [], "accounting_issue": false});
        // This test exercises the resource merge only; the receipt reader
        // independently validates all nine numerical timing phases.
        profile.operation_samples.push(serde_json::from_value(sample).unwrap());
        profile.config.max_samples += 1;
        assert_ne!(serde_json::to_value(&profile.config).unwrap(),
            serde_json::to_value(profile.operation_samples[0].execution_config.as_ref().unwrap()).unwrap());
        let execution = serde_json::to_value(&profile.operation_samples[0].execution_config).unwrap();
        let mut current = SolverProfileResource::default();
        assert!(replace_operation_profile(&mut current, profile).unwrap());
        assert_eq!(execution, serde_json::to_value(&current.operation_samples[0].execution_config).unwrap());
    }
}


#[cfg(test)]
mod antenna_operation_progress_projection_tests {
    #[test]
    fn completed_field_sampling_is_not_a_durable_completed_stage_or_llg_step() {
        let mut stage = crate::session::accepted_stage_record(
            "antenna-step", None, crate::types::StageLifecycleState::Failed);
        stage.applied_step = Some(99);
        stage.applied_time_seconds = Some(1.0);
        let progress = fullmag_runner::AntennaOperationProgress {
            phase: fullmag_runner::AntennaOperationPhase::PublishingResult,
            completed_targets: 1145, total_targets: 1145, source_cells: 1856,
            elapsed_seconds: 7985.0,
        };
        let observation = crate::accepted_study_worker::AcceptedLiveObservation {
            header: crate::accepted_study_worker::AcceptedLiveObservationHeader {
                schema_version: crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_SCHEMA.into(),
                run_id: "run".into(), task_id: "task".into(), step_id: "antenna-step".into(),
                attempt_id: "attempt".into(), ownership_epoch: 1, realization: "fem_cpu".into(),
                sequence: 5, written_at_unix_ms: 1000, stats: None, hysteresis_progress: None,
                operation_progress: Some(progress), magnetization: None,
            },
            magnetization_values: None, fields: Vec::new(),
        };
        super::apply_observation_stage_progress(&mut stage, &observation);
        assert_eq!(stage.status, crate::types::StageLifecycleState::Failed);
        assert_eq!(stage.progress_percent, Some(100.0));
        assert_eq!(stage.applied_step, None);
        assert_eq!(stage.applied_time_seconds, None);
        assert_eq!(stage.completed_step, None);
        assert_eq!(stage.antenna_progress, Some(progress));
        let published = crate::schemas::runtime::AntennaOperationProgressResource::from(&progress);
        assert_eq!(published.phase, "publishing_result");
    }
    #[test]
    fn running_task_wins_over_a_later_terminal_antenna_diagnostic() {
        use fullmag_session::FmsTaskLifecycle as Life;
        let tasks = [(0, Life::Running), (1, Life::Succeeded)];
        let chosen = tasks.into_iter().max_by_key(|(order, life)| super::observation_priority(*life, *order)).unwrap();
        assert_eq!(chosen.0, 0);
        assert_eq!(super::observation_priority(Life::Stopping, 0), (true, 0));
        assert_eq!(super::observation_priority(Life::Failed, 1), (false, 1));
    }

    #[test]
    fn invalid_terminal_diagnostic_cannot_block_outcome_or_keep_stale_progress() {
        use crate::types::StageLifecycleState as Stage;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("runs/run-a/worker-attempts/task-a/attempt-a/epoch-1");
        std::fs::create_dir_all(&path).unwrap();
        let foreign_header = serde_json::json!({
            "schema_version": crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_SCHEMA,
            "run_id": "run-a", "task_id": "task-a", "step_id": "step-a",
            "attempt_id": "foreign-attempt", "ownership_epoch": 1,
            "realization": "fem_cpu", "sequence": 2, "written_at_unix_ms": 100,
            "operation_progress": { "phase": "publishing_result", "completed_targets": 20,
                "total_targets": 20, "source_cells": 1856, "elapsed_seconds": 20.0 }
        });
        for bytes in [b"{".to_vec(), serde_json::to_vec(&foreign_header).unwrap()] {
            std::fs::write(path.join(crate::accepted_study_worker::ACCEPTED_LIVE_OBSERVATION_FILE), bytes).unwrap();
            let read = || crate::accepted_study_worker::read_accepted_live_observation(
                root.path(), "run-a", "task-a", "step-a", "attempt-a", 1, None)
                .map_err(|error| super::ApiError::conflict(format!("{error:#}")));
            assert!(super::observation_diagnostic_result(true, read()).is_err());
            for status in [Stage::Failed, Stage::Completed] {
                let observation = super::observation_diagnostic_result(false, read()).unwrap();
                assert!(observation.is_none());
                let mut stage = crate::session::accepted_stage_record("step-a", None, status);
                stage.antenna_progress = Some(fullmag_runner::AntennaOperationProgress {
                    phase: fullmag_runner::AntennaOperationPhase::EvaluatingField,
                    completed_targets: 4, total_targets: 20, source_cells: 1856, elapsed_seconds: 10.0,
                });
                stage.progress_percent = Some(20.0);
                let mut stages = crate::session::accepted_stage_execution_state(
                    vec![stage], crate::types::RuntimeLifecycleState::Failed);
                super::refresh_live_stage_progress(&mut stages, None);
                assert_eq!(stages.stages[0].status, status);
                assert_eq!(stages.stages[0].antenna_progress, None);
                assert_eq!(stages.stages[0].progress_percent, None);
            }
        }
        // A sequence/phase validation failure is also diagnostic-only after termination.
        assert!(super::observation_diagnostic_result(false,
            Err(super::ApiError::conflict("observation sequence regressed"))).unwrap().is_none());
    }

    #[test]
    fn live_modal_progress_projects_running_eigenmodes_telemetry_and_leaves_completed_intact() {
        use crate::accepted_study_worker::modal_lifecycle::ModalProgressFrame;
        use crate::types::StageLifecycleState as Stage;
        use std::collections::BTreeMap;

        let mut running_stage = crate::session::accepted_stage_record(
            "eigenmodes",
            Some("eigenmodes".into()),
            Stage::Running,
        );
        assert_eq!(running_stage.started_at_unix_ms, None);

        // 1. Initial startup frame populates started_at_unix_ms and indeterminate progress.
        let mut startup_metrics = BTreeMap::new();
        startup_metrics.insert("phase_kind:starting_modal_solver".into(), 1.0);
        startup_metrics.insert("requested_modes".into(), 10.0);
        startup_metrics.insert("total_samples".into(), 1.0);
        let startup = ModalProgressFrame {
            schema_version: "fullmag.accepted_modal_eigen_progress.v1".into(),
            run_id: "run-live-1".into(),
            task_id: "task-eigen".into(),
            step_id: "eigenmodes".into(),
            attempt_id: "attempt-1".into(),
            ownership_epoch: 1,
            sequence: 1,
            started_at_unix_ms: 1_750_000_000_000,
            written_at_unix_ms: 1_750_000_000_250,
            resolved_device: "gpu".into(),
            sample_count: 1,
            requested_modes: 10,
            metrics: startup_metrics,
        };
        super::apply_modal_stage_progress(&mut running_stage, &startup);
        assert_eq!(running_stage.started_at_unix_ms, Some(1_750_000_000_000));
        assert_eq!(running_stage.last_progress_unix_ms, Some(1_750_000_000_250));
        assert_eq!(running_stage.progress_percent, None);
        assert_eq!(
            running_stage.progress_label.as_deref(),
            Some("Starting modal solver")
        );
        assert!(running_stage
            .progress_detail
            .as_deref()
            .unwrap()
            .contains("device=gpu"));

        // 2. Native GPU frequency window frame updates percent, subwindow, modes, residual.
        let mut solve_metrics = BTreeMap::new();
        solve_metrics.insert("window_phase_refinement".into(), 1.0);
        solve_metrics.insert("solver_kind:slepc_gpu_shift_invert".into(), 1.0);
        solve_metrics.insert("percent".into(), 62.5);
        solve_metrics.insert("current_sample".into(), 2.0);
        solve_metrics.insert("total_samples".into(), 5.0);
        solve_metrics.insert("current_subwindow".into(), 4.0);
        solve_metrics.insert("total_subwindows".into(), 8.0);
        solve_metrics.insert("requested_modes".into(), 10.0);
        solve_metrics.insert("candidate_modes".into(), 8.0);
        solve_metrics.insert("computed_modes".into(), 6.0);
        solve_metrics.insert("iteration".into(), 19.0);
        solve_metrics.insert("max_iterations".into(), 200.0);
        solve_metrics.insert("residual".into(), 3.4e-9);
        solve_metrics.insert("active_nodes".into(), 4096.0);
        solve_metrics.insert("effective_dof".into(), 8192.0);
        let solving = ModalProgressFrame {
            sequence: 2,
            written_at_unix_ms: 1_750_000_012_000,
            sample_count: 5,
            metrics: solve_metrics,
            ..startup.clone()
        };
        super::apply_modal_stage_progress(&mut running_stage, &solving);
        assert_eq!(running_stage.progress_percent, Some(62.5));
        assert_eq!(
            running_stage.progress_label.as_deref(),
            Some("Solving frequency window (refinement)")
        );
        assert_eq!(
            running_stage.metric_name.as_deref(),
            Some("residual_relative_l2")
        );
        assert_eq!(running_stage.metric_value, Some(3.4e-9));
        let detail = running_stage.progress_detail.as_deref().unwrap();
        assert!(detail.contains("solver=slepc_gpu_shift_invert"));
        assert!(detail.contains("k_sample=2/5"));
        assert!(detail.contains("subwindow=4/8"));
        assert!(detail.contains("computed_modes=6"));
        assert!(detail.contains("requested_modes=10"));
        assert!(detail.contains("iteration=19/200"));
        assert!(detail.contains("residual=3.400e-9"));

        // 3. KSP inner linear solve keeps ksp_residual_norm distinct from EPS residual.
        let mut ksp_metrics = BTreeMap::new();
        ksp_metrics.insert("phase_kind:solving_native_shift_invert".into(), 1.0);
        ksp_metrics.insert("solver_kind:slepc_gpu_shift_invert".into(), 1.0);
        ksp_metrics.insert("percent".into(), 70.0);
        ksp_metrics.insert("residual_source:ksp_norm".into(), 1.0);
        ksp_metrics.insert("linear_iteration".into(), 42.0);
        ksp_metrics.insert("max_linear_iterations".into(), 500.0);
        ksp_metrics.insert("linear_residual_norm".into(), 9.1e-7);
        ksp_metrics.insert("linear_solver_role:shift_invert".into(), 1.0);
        ksp_metrics.insert("linear_ksp_type:gmres".into(), 1.0);
        let ksp = ModalProgressFrame {
            sequence: 3,
            written_at_unix_ms: 1_750_000_018_000,
            metrics: ksp_metrics,
            ..startup.clone()
        };
        super::apply_modal_stage_progress(&mut running_stage, &ksp);
        assert_eq!(
            running_stage.metric_name.as_deref(),
            Some("ksp_residual_norm")
        );
        assert_eq!(running_stage.metric_value, Some(9.1e-7));
        let ksp_detail = running_stage.progress_detail.as_deref().unwrap();
        assert!(ksp_detail.contains("linear_iteration=42/500"));
        assert!(ksp_detail.contains("ksp_norm=9.100e-7"));
        assert!(!ksp_detail.contains("residual="));

        // 4. Moving to the next k-path sample clears stale KSP residual and
        //    omits unmeasured computed_modes; raw 100% stays capped at 94% while running.
        let mut next_sample_metrics = BTreeMap::new();
        next_sample_metrics.insert("phase_kind:preparing_k_path_sample".into(), 1.0);
        next_sample_metrics.insert("current_sample".into(), 2.0);
        next_sample_metrics.insert("total_samples".into(), 5.0);
        next_sample_metrics.insert("requested_modes".into(), 10.0);
        next_sample_metrics.insert("computed_modes".into(), 0.0);
        next_sample_metrics.insert("percent".into(), 100.0);
        let next_sample = ModalProgressFrame {
            sequence: 4,
            written_at_unix_ms: 1_750_000_022_000,
            sample_count: 5,
            metrics: next_sample_metrics,
            ..startup.clone()
        };
        super::apply_modal_stage_progress(&mut running_stage, &next_sample);
        assert_eq!(running_stage.metric_name, None);
        assert_eq!(running_stage.metric_value, None);
        assert_eq!(running_stage.progress_percent, Some(94.0));
        let next_detail = running_stage.progress_detail.as_deref().unwrap();
        assert!(next_detail.contains("k_sample=2/5"));
        assert!(next_detail.contains("requested_modes=10"));
        assert!(!next_detail.contains("computed_modes="));

        // 5. Adaptive pool publishing without measured modes omits computed_modes
        //    and reaches 95% without ever reaching 100% before durable completion.
        let mut publish_metrics = BTreeMap::new();
        publish_metrics.insert("phase_kind:publishing_artifacts".into(), 1.0);
        publish_metrics.insert("requested_modes".into(), 10.0);
        publish_metrics.insert("percent".into(), 95.0);
        let publishing = ModalProgressFrame {
            sequence: 5,
            written_at_unix_ms: 1_750_000_028_000,
            metrics: publish_metrics,
            ..startup.clone()
        };
        super::apply_modal_stage_progress(&mut running_stage, &publishing);
        assert_eq!(running_stage.progress_percent, Some(95.0));
        assert!(!running_stage
            .progress_detail
            .as_deref()
            .unwrap()
            .contains("computed_modes="));

        // 6. Completed stage is never overwritten by live progress.
        let mut completed_stage = crate::session::accepted_stage_record(
            "eigenmodes",
            Some("eigenmodes".into()),
            Stage::Completed,
        );
        completed_stage.progress_percent = Some(100.0);
        completed_stage.progress_label = Some("10 modes".into());
        super::apply_modal_stage_progress(&mut completed_stage, &solving);
        assert_eq!(completed_stage.progress_percent, Some(100.0));
        assert_eq!(completed_stage.progress_label.as_deref(), Some("10 modes"));
    }

    #[test]
    fn corrupt_or_regressed_modal_progress_file_is_ignored_without_blocking_projection() {
        use crate::accepted_study_worker::modal_lifecycle::{ModalProgressFrame, PROGRESS_FILE};
        use std::collections::BTreeMap;

        let dir = tempfile::tempdir().unwrap();
        let store = fullmag_session::SessionStore::open(dir.path()).unwrap();
        let attempt_dir = store
            .root()
            .join("runs/run-corrupt/worker-attempts/task-eigen/attempt-1/epoch-1");
        std::fs::create_dir_all(&attempt_dir).unwrap();
        let path = attempt_dir.join(PROGRESS_FILE);

        // 1. Corrupt JSON degrades cleanly without returning an error or advancing sequence.
        std::fs::write(&path, b"{invalid-json").unwrap();
        let (frame, identity, seq) = super::read_live_modal_progress_best_effort(
            store.root(),
            "run-corrupt",
            "task-eigen",
            "eigenmodes",
            "attempt-1",
            1,
            Some("task-eigen:attempt-1:1".into()),
            Some(4),
        );
        assert!(frame.is_none());
        assert_eq!(identity.as_deref(), Some("task-eigen:attempt-1:1"));
        assert_eq!(seq, Some(4));

        // 2. Regressed sequence (2 < 4) is rejected without failing projection.
        let regressed = ModalProgressFrame {
            schema_version: "fullmag.accepted_modal_eigen_progress.v1".into(),
            run_id: "run-corrupt".into(),
            task_id: "task-eigen".into(),
            step_id: "eigenmodes".into(),
            attempt_id: "attempt-1".into(),
            ownership_epoch: 1,
            sequence: 2,
            started_at_unix_ms: 1_750_000_000_000,
            written_at_unix_ms: 1_750_000_000_500,
            resolved_device: "gpu".into(),
            sample_count: 1,
            requested_modes: 10,
            metrics: BTreeMap::new(),
        };
        std::fs::write(&path, serde_json::to_vec(&regressed).unwrap()).unwrap();
        let (frame, identity, seq) = super::read_live_modal_progress_best_effort(
            store.root(),
            "run-corrupt",
            "task-eigen",
            "eigenmodes",
            "attempt-1",
            1,
            Some("task-eigen:attempt-1:1".into()),
            Some(4),
        );
        assert!(frame.is_none());
        assert_eq!(identity.as_deref(), Some("task-eigen:attempt-1:1"));
        assert_eq!(seq, Some(4));

        // 3. Monotonic sequence (5 >= 4) is accepted cleanly.
        let valid = ModalProgressFrame {
            sequence: 5,
            ..regressed
        };
        std::fs::write(&path, serde_json::to_vec(&valid).unwrap()).unwrap();
        let (frame, identity, seq) = super::read_live_modal_progress_best_effort(
            store.root(),
            "run-corrupt",
            "task-eigen",
            "eigenmodes",
            "attempt-1",
            1,
            Some("task-eigen:attempt-1:1".into()),
            Some(4),
        );
        assert_eq!(frame.expect("valid modal frame").sequence, 5);
        assert_eq!(identity.as_deref(), Some("task-eigen:attempt-1:1"));
        assert_eq!(seq, Some(5));
    }
}
