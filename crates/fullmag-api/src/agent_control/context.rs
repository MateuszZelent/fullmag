//! Session, epoch, and revision pin enforcement for `observer.v1` (P04).
//!
//! Resolves ONLY the explicitly grant-bound live session via
//! `AppState::get_live_session(session_id)` — never falling back to the
//! mutable `current` tab or `bound_session` — and borrows `&SessionStateResponse`
//! strictly under brief read locks (zero full-snapshot cloning) while
//! revalidating grant liveness, canonical scope, and declared `RevisionSet`
//! dependencies across `.await` boundaries.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use fullmag_application::agent_control::{
    DecimalU64, GrantId, LiveRef, ReadContext, ReadError, RevisionSet, SessionPin,
};

use crate::agent_control::auth::GrantStore;
use crate::router_v2::handlers::sessions::status::{
    current_live_session_epoch, domain_generation_id,
};
use crate::router_v2::middleware::{session_scope, version};
use crate::schemas::status::SessionConnectivity;
use crate::types::{
    AcceptedLiveScalarIdentity, AppState, LiveSessionContext, RuntimeLifecycleState,
    SessionStateResponse, StageExecutionRecord, StageLifecycleState,
};

/// Lightweight, grant-verified binding to one live session without cloning
/// `SessionStateResponse`. Projections borrow `&SessionStateResponse` strictly
/// under a brief read lock via [`BoundRead::with_snapshot`] or
/// [`resolve_bound_and_project`].
#[derive(Clone)]
pub(crate) struct BoundRead {
    pub state: Arc<AppState>,
    pub grants: Arc<GrantStore>,
    pub grant_id: GrantId,
    pub session_pin: SessionPin,
    #[allow(dead_code)]
    pub session_ctx: Arc<LiveSessionContext>,
    pub context_id: u64,
    pub canonical_session_scope: String,
    pub connectivity: SessionConnectivity,
    pub live_ref: LiveRef,
    #[allow(dead_code)]
    pub domain_generation_id: String,
    pub active_stage_id: Option<String>,
}

impl BoundRead {
    /// Re-verify grant liveness, API instance, exact live session context/scope,
    /// and ONLY the dependencies declared in `dependencies`, then project allowed
    /// fields from a borrowed `&SessionStateResponse` under a single brief read
    /// lock (zero snapshot clone). Re-checks grant liveness after releasing the lock.
    pub(crate) async fn with_snapshot<T>(
        &self,
        dependencies: &RevisionSet,
        project: impl FnOnce(&SessionStateResponse) -> Result<T, ReadError>,
    ) -> Result<T, ReadError> {
        check_grant_active(&self.grants, &self.grant_id)?;

        if self.session_pin.api_instance_id != version::instance_id() {
            return Err(ReadError::InstanceChanged);
        }

        let current_ctx = self
            .state
            .get_live_session(&self.session_pin.session_id)
            .ok_or(ReadError::ScopeStale)?;
        if current_ctx.context_id != self.context_id || *current_ctx.closed_tx.borrow() {
            return Err(ReadError::ScopeStale);
        }

        let projected = {
            let guard = current_ctx.current_live_state.read().await;
            let snapshot = guard.as_ref().ok_or(ReadError::ScopeStale)?;
            let still_registered = self
                .state
                .get_live_session(&self.session_pin.session_id)
                .is_some_and(|live| live.context_id == self.context_id);
            if !still_registered || *current_ctx.closed_tx.borrow() {
                return Err(ReadError::ScopeStale);
            }

            let epoch_counter = current_ctx.current_live_session_epoch.load(Ordering::Acquire);
            let current_scope = crate::router_v2::session_scope_for_live_snapshot(
                &self.state.request_scope_instance_id,
                epoch_counter,
                snapshot,
            );
            let current_ref = extract_live_ref_with_epoch(&self.state, epoch_counter, snapshot);

            if current_scope != self.canonical_session_scope
                || !current_ref.matches_session_pin(&self.session_pin)
            {
                return Err(ReadError::ScopeStale);
            }

            if let Some(ref expected_run_id) = dependencies.expected_run_id {
                if current_ref.run_id != *expected_run_id {
                    return Err(ReadError::RunChanged);
                }
            }
            if let Some(ref expected_attempt_id) = dependencies.expected_attempt_id {
                if current_ref.attempt_id != *expected_attempt_id {
                    return Err(ReadError::AttemptChanged);
                }
            }
            if let Some(ref expected_ownership_epoch) = dependencies.expected_ownership_epoch {
                if current_ref.ownership_epoch != *expected_ownership_epoch {
                    return Err(ReadError::AttemptChanged);
                }
            }
            if let Some(expected_scene_revision) = dependencies.expected_scene_revision {
                if current_ref.scene_revision != expected_scene_revision {
                    return Err(ReadError::RevisionConflict);
                }
            }
            if let Some(expected_script_revision) = dependencies.expected_script_revision {
                if current_ref.script_revision != expected_script_revision {
                    return Err(ReadError::RevisionConflict);
                }
            }
            if let Some(ref expected_stage_id) = dependencies.expected_stage_id {
                if extract_active_stage_id(snapshot).as_deref() != Some(expected_stage_id.as_str())
                {
                    return Err(ReadError::RevisionConflict);
                }
            }
            if let Some(ref expected_generation_id) = dependencies.expected_generation_id {
                if domain_generation_id(snapshot).as_str() != expected_generation_id.as_str() {
                    return Err(ReadError::RevisionConflict);
                }
            }

            project(snapshot)?
        };

        check_grant_active(&self.grants, &self.grant_id)?;
        Ok(projected)
    }

    /// Re-verify grant liveness, API instance, exact live session context/scope,
    /// and ONLY the dependencies declared in `dependencies` after any `.await`.
    ///
    /// Unrelated telemetry ticks (`state_version`, `scalar_revision`,
    /// `solver_profile.revision`, `engine_log`, `live_state.latest_step`) do
    /// NOT invalidate reads whose `RevisionSet` does not depend on them.
    pub(crate) async fn revalidate(&self, dependencies: &RevisionSet) -> Result<(), ReadError> {
        self.with_snapshot(dependencies, |_| Ok(())).await
    }

    pub(crate) fn revision_set_for_scene(&self) -> RevisionSet {
        RevisionSet::for_scene(self.live_ref.scene_revision)
    }

    pub(crate) fn revision_set_for_script(&self) -> RevisionSet {
        RevisionSet::for_script(self.live_ref.scene_revision, self.live_ref.script_revision)
    }

    pub(crate) fn revision_set_for_run_attempt(&self) -> RevisionSet {
        RevisionSet::for_run_attempt(
            self.live_ref.run_id.clone(),
            self.live_ref.attempt_id.clone(),
            self.live_ref.ownership_epoch,
        )
    }
}

/// Canonical identifier for a stage record matching `router_v2/handlers/simulation/runtime.rs`.
pub(crate) fn canonical_stage_id(record: &StageExecutionRecord, index: usize) -> String {
    record
        .stage_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("stage-{index:03}"))
}

/// Pure in-memory lookup of the active stage identifier, if any.
pub(crate) fn extract_active_stage_id(snapshot: &SessionStateResponse) -> Option<String> {
    let stage_execution = snapshot.stage_execution.as_ref()?;
    let active_index = stage_execution.active_stage_index?;
    let record = stage_execution.stages.get(active_index)?;
    Some(canonical_stage_id(record, active_index))
}

fn is_confirmed_terminal_run(snapshot: &SessionStateResponse) -> bool {
    let run_terminal = snapshot.run.as_ref().is_some_and(|run| {
        matches!(
            run.status.as_str(),
            "completed" | "failed" | "cancelled" | "stopped"
        )
    });
    if !run_terminal {
        return false;
    }
    snapshot.stage_execution.as_ref().is_none_or(|se| {
        matches!(
            se.runtime_state,
            RuntimeLifecycleState::Completed
                | RuntimeLifecycleState::Failed
                | RuntimeLifecycleState::Cancelled
        )
    })
}

fn active_non_terminal_stage_id(snapshot: &SessionStateResponse) -> Option<String> {
    let se = snapshot.stage_execution.as_ref()?;
    let idx = se.active_stage_index?;
    let record = se.stages.get(idx)?;
    if matches!(
        record.status,
        StageLifecycleState::Completed
            | StageLifecycleState::Cancelled
            | StageLifecycleState::Stopped
            | StageLifecycleState::Failed
            | StageLifecycleState::Skipped
    ) {
        return None;
    }
    Some(canonical_stage_id(record, idx))
}

fn matching_live_attempt(
    identity: Option<&AcceptedLiveScalarIdentity>,
    run_id: &str,
    active_stage_id: Option<&str>,
) -> Option<(String, DecimalU64)> {
    let id = identity?;
    if id.run_id != run_id {
        return None;
    }
    if let Some(expected_stage) = active_stage_id {
        if id.step_id.trim().is_empty() || id.step_id != expected_stage {
            return None;
        }
    }
    let attempt_id = id.attempt_id.trim();
    if attempt_id.is_empty() {
        return None;
    }
    Some((attempt_id.to_owned(), DecimalU64::new(id.ownership_epoch)))
}

/// Pure in-memory extraction of `(attempt_id, ownership_epoch)` strictly scoped
/// to `run_id` and active stage (B04).
///
/// NEVER falls back unconditionally to `series.identity`: during a stage
/// transition A -> B where Stage A's `series` is retained for chart history
/// while `active_live_identity` and `accepted_live_identity` are cleared, this
/// returns `None` until Stage B publishes a verified live identity.
///
/// A confirmed terminal observation is handled explicitly and ONLY when the
/// run is terminal, both live identities are absent, `public_source` proves
/// `(session_id, run_id, request_scope_epoch)`, and `series.identity.run_id`
/// matches `run_id`.
pub(crate) fn extract_live_attempt_identity(
    snapshot: &SessionStateResponse,
    run_id: Option<&str>,
    request_scope_epoch: &str,
) -> Option<(String, DecimalU64)> {
    let current_run_id = run_id?;
    let source = snapshot.latest_scalar_source.as_ref()?;
    let active_stage = active_non_terminal_stage_id(snapshot);

    if let Some(found) = matching_live_attempt(
        source.active_live_identity.as_ref(),
        current_run_id,
        active_stage.as_deref(),
    ) {
        return Some(found);
    }
    if let Some(found) = matching_live_attempt(
        source.accepted_live_identity.as_ref(),
        current_run_id,
        active_stage.as_deref(),
    ) {
        return Some(found);
    }

    // Explicit confirmed-terminal path only (never during an active or
    // transitional stage A -> B window).
    if is_confirmed_terminal_run(snapshot)
        && source.active_live_identity.is_none()
        && source.accepted_live_identity.is_none()
    {
        let public_matches = source.public_source.as_ref().is_some_and(|ps| {
            ps.session_id == snapshot.session.session_id
                && ps.run_id == current_run_id
                && ps.request_scope_epoch == request_scope_epoch
        });
        if public_matches {
            if let Some(series) = source.series.as_ref() {
                if series.identity.run_id == current_run_id
                    && !series.identity.attempt_id.trim().is_empty()
                {
                    return Some((
                        series.identity.attempt_id.clone(),
                        DecimalU64::new(series.identity.ownership_epoch),
                    ));
                }
            }
        }
    }

    None
}

fn extract_live_ref_with_epoch(
    state: &AppState,
    epoch_counter: u64,
    snapshot: &SessionStateResponse,
) -> LiveRef {
    let session_epoch = current_live_session_epoch(snapshot);
    let request_scope_epoch = format!("{}:{epoch_counter}", state.request_scope_instance_id);
    let scene_revision = snapshot
        .scene_document
        .as_ref()
        .map(|doc| DecimalU64::new(doc.revision));
    let script_revision = snapshot
        .applied_script
        .as_ref()
        .map(|_| DecimalU64::new(snapshot.script_revision));
    let run_id = snapshot
        .run
        .as_ref()
        .map(|run| run.run_id.trim())
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let (attempt_id, ownership_epoch) = match extract_live_attempt_identity(
        snapshot,
        run_id.as_deref(),
        &request_scope_epoch,
    ) {
        Some((attempt, owner)) => (Some(attempt), Some(owner)),
        None => (None, None),
    };

    LiveRef {
        api_instance_id: version::instance_id().to_string(),
        session_id: snapshot.session.session_id.clone(),
        session_epoch,
        request_scope_epoch,
        scene_revision,
        script_revision,
        run_id,
        attempt_id,
        ownership_epoch,
    }
}

/// Build the canonical 9-key `LiveRef` purely from in-memory session state.
#[allow(dead_code)]
pub(crate) fn extract_live_ref(
    state: &AppState,
    session_ctx: &LiveSessionContext,
    snapshot: &SessionStateResponse,
) -> LiveRef {
    let epoch_counter = session_ctx.current_live_session_epoch.load(Ordering::Acquire);
    extract_live_ref_with_epoch(state, epoch_counter, snapshot)
}

/// Compare caller-supplied `expected` `LiveRef` against live state in strict
/// error-precedence order (`InstanceChanged` > `ScopeStale` > `RunChanged` >
/// `AttemptChanged` > `RevisionConflict`).
pub(crate) fn verify_expected_live_ref(expected: &LiveRef, actual: &LiveRef) -> Result<(), ReadError> {
    if expected.api_instance_id != actual.api_instance_id {
        return Err(ReadError::InstanceChanged);
    }
    if expected.session_id != actual.session_id
        || expected.session_epoch != actual.session_epoch
        || expected.request_scope_epoch != actual.request_scope_epoch
    {
        return Err(ReadError::ScopeStale);
    }
    if expected.run_id != actual.run_id {
        return Err(ReadError::RunChanged);
    }
    if expected.attempt_id != actual.attempt_id
        || expected.ownership_epoch != actual.ownership_epoch
    {
        return Err(ReadError::AttemptChanged);
    }
    if expected.scene_revision != actual.scene_revision
        || expected.script_revision != actual.script_revision
    {
        return Err(ReadError::RevisionConflict);
    }
    Ok(())
}

/// Fail closed on ANY inactive grant error (revoked, expired, disabled, or
/// missing) as `ReadError::GrantRevoked` so the transport rejects with 401
/// instead of degrading to a 200 tool error.
fn check_grant_active(grants: &GrantStore, grant_id: &GrantId) -> Result<(), ReadError> {
    grants
        .check_active(grant_id, Instant::now())
        .map_err(|_| ReadError::GrantRevoked)
}

/// Resolve the explicitly grant-bound live session and project allowed fields
/// directly from a borrowed `&SessionStateResponse` under a single brief read
/// lock (zero snapshot clone, zero epoch/snapshot lock-window skew).
///
/// `expected = None` is permitted exclusively for `fm_get_session`; all other
/// observer tools pass `Some(&query.expected)`.
pub(crate) async fn resolve_bound_and_project<T>(
    state: &Arc<AppState>,
    grants: &Arc<GrantStore>,
    ctx: &ReadContext,
    expected: Option<&LiveRef>,
    project: impl FnOnce(&BoundRead, &SessionStateResponse) -> Result<T, ReadError>,
) -> Result<T, ReadError> {
    ctx.validate().map_err(|_| ReadError::InvalidFilter)?;
    check_grant_active(grants, &ctx.grant_id)?;

    let current_instance_id = version::instance_id();
    if ctx.session_pin.api_instance_id != current_instance_id {
        return Err(ReadError::InstanceChanged);
    }

    if let Some(exp) = expected {
        exp.validate().map_err(|_| ReadError::InvalidFilter)?;
        if exp.api_instance_id != current_instance_id {
            return Err(ReadError::InstanceChanged);
        }
        if !exp.matches_session_pin(&ctx.session_pin) {
            return Err(ReadError::ScopeStale);
        }
    }

    // Strict explicit session lookup only: NEVER fall back to current/bound_session.
    let session_ctx = state
        .get_live_session(&ctx.session_pin.session_id)
        .ok_or(ReadError::ScopeStale)?;
    if *session_ctx.closed_tx.borrow() {
        return Err(ReadError::ScopeStale);
    }

    let connectivity = *session_ctx.current_live_connectivity.read().await;

    // Single brief read lock: read epoch_counter, scope, LiveRef, generation,
    // active stage, and run the zero-clone projection atomically together.
    let projected = {
        let guard = session_ctx.current_live_state.read().await;
        let snapshot = guard.as_ref().ok_or(ReadError::ScopeStale)?;
        let still_registered = state
            .get_live_session(&ctx.session_pin.session_id)
            .is_some_and(|live| live.context_id == session_ctx.context_id);
        if !still_registered || *session_ctx.closed_tx.borrow() {
            return Err(ReadError::ScopeStale);
        }

        let epoch_counter = session_ctx.current_live_session_epoch.load(Ordering::Acquire);
        let canonical_session_scope = crate::router_v2::session_scope_for_live_snapshot(
            &state.request_scope_instance_id,
            epoch_counter,
            snapshot,
        );
        let parsed_scope = session_scope::parse_expected_session_scope(&canonical_session_scope)
            .map_err(|_| ReadError::IntegrityMismatch {
                diagnostic_id: "canonical_session_scope_invalid".to_string(),
            })?;
        if parsed_scope.session_id != ctx.session_pin.session_id
            || parsed_scope.session_epoch != ctx.session_pin.session_epoch
            || parsed_scope.request_scope_epoch != ctx.session_pin.request_scope_epoch
        {
            return Err(ReadError::ScopeStale);
        }

        let live_ref = extract_live_ref_with_epoch(state, epoch_counter, snapshot);
        live_ref
            .validate()
            .map_err(|_| ReadError::IntegrityMismatch {
                diagnostic_id: "live_ref_invalid".to_string(),
            })?;

        if let Some(exp) = expected {
            verify_expected_live_ref(exp, &live_ref)?;
        }

        let gen_id = domain_generation_id(snapshot);
        let active_stage_id = extract_active_stage_id(snapshot);

        let bound = BoundRead {
            state: Arc::clone(state),
            grants: Arc::clone(grants),
            grant_id: ctx.grant_id.clone(),
            session_pin: ctx.session_pin.clone(),
            context_id: session_ctx.context_id,
            session_ctx: Arc::clone(&session_ctx),
            canonical_session_scope,
            connectivity,
            live_ref,
            domain_generation_id: gen_id,
            active_stage_id,
        };

        project(&bound, snapshot)?
    };

    check_grant_active(grants, &ctx.grant_id)?;
    Ok(projected)
}

/// Resolve the explicitly grant-bound live session into a lightweight
/// [`BoundRead`] (zero snapshot clone). Callers performing async work before
/// projecting should borrow the snapshot via [`BoundRead::with_snapshot`] or
/// check dependencies via [`BoundRead::revalidate`].
pub(crate) async fn resolve_bound(
    state: &Arc<AppState>,
    grants: &Arc<GrantStore>,
    ctx: &ReadContext,
    expected: Option<&LiveRef>,
) -> Result<BoundRead, ReadError> {
    resolve_bound_and_project(state, grants, ctx, expected, |bound, _| Ok(bound.clone())).await
}
