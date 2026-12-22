//! Current-session GPU reservation lifecycle endpoints (ADR 0090).
//!
//! - `GET    /v2/sessions/current/gpu-reservation`
//! - `PUT    /v2/sessions/current/gpu-reservation`
//! - `DELETE /v2/sessions/current/gpu-reservation`

use std::sync::{atomic::Ordering, Arc};

use axum::{extract::State, Json};
use fullmag_ir::{
    ComputeResourcesIR, GpuAllocationModeIR, GpuResourcesIR, GpuSelectionPolicyIR, GpuSelectorIR,
};
use fullmag_runner::{
    gpu_reservations::{
        normalize_gpu_uuid, now_unix_ms, record_matches_owner_scope, GpuReservationError,
        GpuReservationHandoffOutcome, GpuReservationOwnerKind, GpuReservationRecord,
        GpuReservationRequest, OwnerReleaseScope, PendingHandoffRollback,
        PendingReservationTarget, ReleaseByOwnerAttemptError, DEFAULT_SESSION_RESERVATION_TTL_MS,
    },
    gpu_selector::{select_gpu, GpuSelectionRequest},
};

use crate::{
    current_live_realtime_state_from_snapshot, error::ApiError,
    publish_current_live_realtime_batch_changed,
    router_v2::handlers::platform::gpus::{discover_platform_gpu_inventory, session_gpu_registry},
    schemas::gpu::{
        GpuAllocationModeSchema, GpuReservationResource, SessionGpuReservationRequest,
        SessionGpuReservationResource, SessionGpuReservationSummary,
    },
    types::{AppState, PendingGpuReservationReconcile},
};

type GpuRequestResult = Result<Json<SessionGpuReservationResource>, ApiError>;
type GpuClient = tokio::sync::oneshot::Sender<()>;

// A blocking ledger operation outlives a cancelled HTTP future. Keep the
// transition, scene commit and rollback in the same task as its continuation.
// The receiver belongs to HTTP. Closing it only cancels admission to the next
// critical section, never the one already writing the scene or ledger.
async fn finish_gpu_request<F>(
    operation: impl FnOnce(GpuClient) -> F,
) -> GpuRequestResult
where
    F: std::future::Future<Output = GpuRequestResult> + Send + 'static,
{
    use crate::router_v2::middleware::{
        session_scope::bind_current_session_scope, session_target::bind_current_session_target,
    };
    let (client, waiter) = tokio::sync::oneshot::channel();
    let task = bind_current_session_target(bind_current_session_scope(operation(client)));
    let result = tokio::spawn(Box::pin(task)).await;
    drop(waiter);
    result.map_err(|error| ApiError::internal(format!("GPU session task failed: {error}")))?
}

async fn gpu_transition<'a>(
    state: &'a AppState,
    client: &mut GpuClient,
) -> Result<tokio::sync::MutexGuard<'a, ()>, ApiError> {
    tokio::select! {
        biased;
        _ = client.closed() => Err(ApiError::internal("GPU request disconnected before admission")),
        guard = state.current_live_session_transition.lock() => Ok(guard),
    }
}

fn build_validated_selection_request(
    session_id: &str,
    session_name: &str,
    req: &SessionGpuReservationRequest,
    current_owner_generation: Option<&str>,
    expected_prior_reservation: Option<PendingReservationTarget>,
    replacing_owner: Option<(&str, &str)>,
    replacing_adopted_target: Option<PendingReservationTarget>,
) -> Result<(GpuSelectorIR, GpuSelectionRequest, String), ApiError> {
    if req.min_vram_bytes == Some(0) {
        return Err(ApiError::bad_request(
            "min_vram_bytes must be a positive integer",
        ));
    }
    let selector: GpuSelectorIR = req
        .selector
        .map(Into::into)
        .unwrap_or(GpuSelectorIR::AnyCompatible);
    let mut normalized_uuids = Vec::with_capacity(req.device_uuids.len());
    for raw in &req.device_uuids {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let norm = normalize_gpu_uuid(trimmed)
            .ok_or_else(|| ApiError::bad_request(format!("invalid GPU UUID '{trimmed}'")))?;
        if !normalized_uuids.contains(&norm) {
            normalized_uuids.push(norm);
        }
    }
    if matches!(selector, GpuSelectorIR::Required | GpuSelectorIR::AllowList)
        && normalized_uuids.is_empty()
    {
        return Err(ApiError::bad_request(
            "device_uuids must not be empty when selector is required or allow_list",
        ));
    }
    if selector == GpuSelectorIR::Required && normalized_uuids.len() != 1 {
        return Err(ApiError::bad_request(
            "selector=required accepts exactly one GPU UUID",
        ));
    }

    let policy: GpuSelectionPolicyIR = req.selection_policy.unwrap_or_default().into();
    let selection_request = GpuSelectionRequest {
        selector,
        device_uuids: normalized_uuids,
        requested_device_index: None,
        selection_policy: policy,
        allocation_mode: GpuAllocationModeIR::SessionReserved,
        min_vram_bytes: req.min_vram_bytes,
        current_owner_id: Some(session_id.to_string()),
        current_owner_generation: current_owner_generation.map(str::to_string),
        expected_prior_reservation,
        transferable_owner_id: replacing_owner.map(|(id, _)| id.to_string()),
        transferable_owner_generation: replacing_owner.map(|(_, scope)| scope.to_string()),
        transferable_owner_target: replacing_adopted_target,
        require_process_cuda_visibility: true,
    };

    let owner_label = req
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("Session '{session_name}'"));

    Ok((selector, selection_request, owner_label))
}

fn map_selection_error(err: fullmag_runner::gpu_selector::GpuSelectionError) -> ApiError {
    match err.code.as_str() {
        "gpu_reservation_conflict" => {
            ApiError::conflict_with_code("gpu_reservation_conflict", err.message)
        }
        "no_gpus_available" => ApiError::with_status_and_code(
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "no_gpus_available",
            err.message,
        ),
        _ => ApiError::with_status_and_code(
            axum::http::StatusCode::BAD_REQUEST,
            err.code,
            err.message,
        ),
    }
}

fn map_reservation_error(err: GpuReservationError) -> ApiError {
    match err {
        GpuReservationError::Conflict { gpu_uuid, held_by } => ApiError::conflict_with_code(
            "gpu_reservation_conflict",
            format!(
                "GPU {gpu_uuid} is already reserved by {} '{}' ({})",
                held_by.owner_kind.as_str(),
                held_by.owner_label,
                held_by.owner_id
            ),
        ),
        GpuReservationError::Invalid(msg) => ApiError::bad_request(msg),
        other => ApiError::internal(other.to_string()),
    }
}

fn ensure_bound_context_is_active(
    state: &AppState,
    session_id: &str,
    expected_context_id: u64,
) -> Result<(), ApiError> {
    if let Some(live_ctx) = state.get_live_session(session_id) {
        if live_ctx.context_id != expected_context_id {
            return Err(ApiError::conflict_with_code(
                "request_context_stale",
                format!("live session '{session_id}' was replaced"),
            ));
        }
        return Ok(());
    }
    let has_registered_sessions = !state
        .live_sessions
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_empty();
    if has_registered_sessions || state.is_session_id_retired(session_id) {
        return Err(ApiError::not_found_with_code(
            "session_not_found",
            format!("live session '{session_id}' was not found"),
        ));
    }
    if state.bound_session.context_id != expected_context_id {
        return Err(ApiError::conflict_with_code(
            "request_context_stale",
            format!("live session '{session_id}' context changed"),
        ));
    }
    Ok(())
}

fn normalized_scene_gpu_uuids(gpu: &GpuResourcesIR) -> Vec<String> {
    gpu.device_uuids
        .iter()
        .filter_map(|raw| normalize_gpu_uuid(raw))
        .collect()
}

fn select_newest_reservation<'a>(
    records: &'a [GpuReservationRecord],
) -> Option<&'a GpuReservationRecord> {
    records.iter().max_by(|a, b| {
        (
            a.heartbeat_at_unix_ms,
            a.created_at_unix_ms,
            a.reservation_id.as_str(),
        )
            .cmp(&(
                b.heartbeat_at_unix_ms,
                b.created_at_unix_ms,
                b.reservation_id.as_str(),
            ))
    })
}

fn filter_eligible_reservations_for_scene_gpu(
    records: Vec<GpuReservationRecord>,
    gpu: &GpuResourcesIR,
) -> Vec<GpuReservationRecord> {
    match gpu.selector {
        GpuSelectorIR::Required | GpuSelectorIR::AllowList => {
            let allowed = normalized_scene_gpu_uuids(gpu);
            records
                .into_iter()
                .filter(|r| allowed.iter().any(|uuid| uuid == &r.gpu_uuid))
                .collect()
        }
        GpuSelectorIR::AnyCompatible => records,
    }
}

pub(super) async fn session_gpu_reservation_summary(
    state: &AppState,
    session_id: &str,
    scope_epoch: &str,
    scene_present: bool,
    authored_gpu: Option<&GpuResourcesIR>,
) -> Option<SessionGpuReservationSummary> {
    let mode_only = || {
        authored_gpu.map(|gpu| SessionGpuReservationSummary {
            allocation_mode: gpu.allocation_mode.into(),
            reservation_id: None,
            gpu_uuid: None,
            gpu_name: None,
            gpu_ordinal_hint: None,
            expires_at_unix_ms: None,
        })
    };
    // This thin status has never completed releases. The dedicated reservation
    // GET still checks durable recovery even when the scene now requests CPU.
    if scene_present
        && authored_gpu.is_none_or(|gpu| gpu.allocation_mode != GpuAllocationModeIR::SessionReserved)
    {
        return mode_only();
    }
    let pending = state
        .pending_gpu_reservation_reconcile
        .try_read()
        .ok()?
        .clone();
    if matches!(
        &pending,
        Some(PendingGpuReservationReconcile::ReleaseAllForSession { .. })
    ) {
        return mode_only();
    }
    let adopted = state.active_gpu_reservation_target.try_read().ok()?.clone();
    let registry = session_gpu_registry(state).with_file_lock_timeout(std::time::Duration::ZERO);
    let owner_id = session_id.to_string();
    let records = match tokio::task::spawn_blocking(move || {
        registry.observe_active_for_owner(GpuReservationOwnerKind::Session, &owner_id)
    })
    .await
    {
        Ok(Ok(records)) => records,
        Ok(Err(error)) => {
            tracing::debug!(%error, "GPU reservation status unavailable");
            return None;
        }
        Err(error) => {
            tracing::debug!(%error, "GPU reservation status task failed");
            return None;
        }
    };
    if *state.pending_gpu_reservation_reconcile.try_read().ok()? != pending
        || *state.active_gpu_reservation_target.try_read().ok()? != adopted
    {
        return None;
    }
    let scope = OwnerReleaseScope::from_scope_epoch(scope_epoch);
    let records: Vec<_> = records
        .into_iter()
        .filter(|r| {
            record_matches_owner_scope(r, scope)
                || (r.owner_generation.is_none()
                    && r.api_instance_id
                        .as_deref()
                        .is_none_or(|id| id == state.request_scope_instance_id.as_str()))
                || adopted.as_ref().is_some_and(|target| target.matches_record(r))
        })
        .collect();
    let active = match pending {
        Some(PendingGpuReservationReconcile::ReleaseSuperseded {
            keep_reservation_id,
            ..
        }) => records
            .into_iter()
            .find(|r| r.reservation_id == keep_reservation_id),
        _ => {
            let eligible = match authored_gpu {
                Some(gpu) => filter_eligible_reservations_for_scene_gpu(records, gpu),
                None => records,
            };
            select_newest_reservation(&eligible).cloned()
        }
    };
    active
        .map(|record| SessionGpuReservationSummary {
            allocation_mode: GpuAllocationModeSchema::SessionReserved,
            reservation_id: Some(record.reservation_id),
            gpu_uuid: Some(record.gpu_uuid),
            gpu_name: Some(record.gpu_name),
            gpu_ordinal_hint: record.gpu_ordinal_hint,
            expires_at_unix_ms: Some(record.expires_at_unix_ms),
        })
        .or_else(mode_only)
}

async fn has_pending_session_recovery(
    state: &AppState,
    session_id: &str,
    scope_epoch: &str,
) -> Result<bool, ApiError> {
    let registry = session_gpu_registry(state);
    let owner_id = session_id.to_string();
    let scope_epoch = scope_epoch.to_string();
    tokio::task::spawn_blocking(move || {
        registry.try_has_pending_owner_recovery(
            GpuReservationOwnerKind::Session,
            &owner_id,
            OwnerReleaseScope::from_scope_epoch(&scope_epoch),
        )
    })
    .await
    .map_err(|err| ApiError::internal(format!("GPU pending recovery lookup failed: {err}")))?
    .map_err(map_reservation_error)
}

/// Automatic cleanup after reading the persisted scene is scoped to the exact
/// observations. A replacement can arrive before the second ledger transaction.
async fn release_observed_session_leases(
    state: &AppState,
    session_id: &str,
    targets: Vec<PendingReservationTarget>,
    keep_id: Option<String>,
) -> Result<(), ApiError> {
    if targets.is_empty() {
        return Ok(());
    }
    let registry = session_gpu_registry(state);
    let owner_id = session_id.to_string();
    tokio::task::spawn_blocking(move || {
        let kind = GpuReservationOwnerKind::Session;
        if let Err(error) = registry.release_targets(kind, &owner_id, &targets) {
            // Preserve the exact targets for restart and retry. If even the
            // marker cannot be recorded, the persisted scene still demands
            // reconciliation on the next GET. Never fall back to owner-wide release.
            if let Err(mark) =
                registry.mark_targets_release_pending(kind, &owner_id, targets, keep_id)
            {
                tracing::warn!(%mark, "GPU cleanup marker could not be persisted");
            }
            return Err(error);
        }
        Ok(())
    })
    .await
    .map_err(|err| ApiError::internal(format!("GPU reservation release task failed: {err}")))?
    .map_err(map_reservation_error)
}

async fn renew_observed_session_lease(
    state: &AppState,
    observed: GpuReservationRecord,
) -> Result<Option<GpuReservationRecord>, ApiError> {
    let registry = session_gpu_registry(state);
    match tokio::task::spawn_blocking(move || registry.renew_observed(&observed))
        .await
        .map_err(|err| ApiError::internal(format!("GPU reservation renew failed: {err}")))?
    {
        Ok(renewed) => Ok(Some(renewed)),
        Err(GpuReservationError::NotFound { .. }) => Ok(None),
        Err(error) => Err(map_reservation_error(error)),
    }
}

/// Atomically select and reserve a compatible physical GPU for a session,
/// optionally performing a generation-scoped atomic handoff from
/// `replacing_owner = Some((old_session_id, old_scope_epoch))`.
/// Used by `POST /v2/sessions` (`allocation_mode = session_reserved`).
pub(crate) async fn acquire_session_gpu_reservation_with_handoff(
    state: &AppState,
    session_id: &str,
    session_name: &str,
    req: &SessionGpuReservationRequest,
    replacing_owner: Option<(&str, &str)>,
    replacing_adopted_target: Option<PendingReservationTarget>,
    owner_generation: Option<String>,
) -> Result<(GpuReservationHandoffOutcome, String), ApiError> {
    let (selector, selection_request, owner_label) = build_validated_selection_request(
        session_id,
        session_name,
        req,
        owner_generation.as_deref(),
        None,
        replacing_owner,
        replacing_adopted_target.clone(),
    )?;

    for attempt in 0..3 {
        let snapshot = discover_platform_gpu_inventory(state).await?;
        let decision = select_gpu(&snapshot, &selection_request).map_err(map_selection_error)?;

        let acquire_req = GpuReservationRequest {
            gpu_uuid: decision.selected.uuid.clone(),
            gpu_name: decision.selected.name.clone(),
            gpu_ordinal_hint: decision.selected.cuda_ordinal,
            owner_kind: GpuReservationOwnerKind::Session,
            owner_id: session_id.to_string(),
            owner_label: owner_label.clone(),
            api_instance_id: Some(state.request_scope_instance_id.clone()),
            owner_generation: owner_generation.clone(),
            ttl_ms: Some(req.ttl_ms.unwrap_or(DEFAULT_SESSION_RESERVATION_TTL_MS)),
            replace_owner_reservations: true,
        };
        let registry = session_gpu_registry(state);
        let replaced_owner_owned =
            replacing_owner.map(|(old_id, old_scope)| (old_id.to_string(), old_scope.to_string()));
        let replaced_adopted_owned = replacing_adopted_target.clone();
        let acquired = tokio::task::spawn_blocking(move || {
            let scoped_replaced = replaced_owner_owned.as_ref().map(|(old_id, old_scope)| {
                (
                    GpuReservationOwnerKind::Session,
                    old_id.as_str(),
                    OwnerReleaseScope::from_scope_epoch(old_scope),
                )
            });
            registry.reserve_with_scoped_owner_handoff_detailed_with_extra(
                acquire_req,
                scoped_replaced,
                replaced_adopted_owned.as_ref(),
                None,
            )
        })
        .await
        .map_err(|err| ApiError::internal(format!("GPU reservation task failed: {err}")))?;

        match acquired {
            Ok(outcome) => return Ok((outcome, decision.selection_reason)),
            Err(GpuReservationError::Conflict { .. })
                if attempt < 2
                    && matches!(
                        selector,
                        GpuSelectorIR::AnyCompatible | GpuSelectorIR::AllowList
                    ) =>
            {
                continue;
            }
            Err(err) => return Err(map_reservation_error(err)),
        }
    }

    Err(ApiError::conflict_with_code(
        "gpu_reservation_conflict",
        "unable to reserve a free compatible GPU after concurrent contention retries",
    ))
}

fn release_and_verify_gpu_intent(
    registry: &fullmag_runner::gpu_reservations::GpuReservationRegistry,
    owner_id: &str,
    scope_epoch_owned: &str,
    intent_for_task: PendingGpuReservationReconcile,
    recovery: Option<fullmag_runner::gpu_reservations::SessionReleaseIntent>,
) -> Result<Vec<GpuReservationRecord>, ReleaseByOwnerAttemptError> {
    let own_scope = OwnerReleaseScope::from_scope_epoch(scope_epoch_owned);
    match intent_for_task {
        PendingGpuReservationReconcile::ReleaseSuperseded {
            release_reservation_id,
            release_target,
            keep_reservation_id,
        } => {
            let extra_target = release_target
                .filter(|t| t.reservation_id != keep_reservation_id);
            let extra_targets: Vec<PendingReservationTarget> =
                extra_target.iter().cloned().collect();
            registry.release_by_owner_capturing_targets_with_extra(
                GpuReservationOwnerKind::Session,
                owner_id,
                Some(&keep_reservation_id),
                own_scope,
                &extra_targets,
            )?;
            let all_for_owner = registry
                .list_active_for_owner(GpuReservationOwnerKind::Session, owner_id)
                .map_err(|error| ReleaseByOwnerAttemptError {
                    error,
                    captured_targets: extra_target.clone().into_iter().collect(),
                    targets_captured: extra_target.is_some(),
                })?;
            let verified: Vec<GpuReservationRecord> = all_for_owner
                .iter()
                .filter(|r| record_matches_owner_scope(r, own_scope))
                .cloned()
                .collect();
            let stray_extra = extra_target.as_ref().and_then(|target| {
                all_for_owner
                    .iter()
                    .find(|r| target.matches_record(r))
                    .map(PendingReservationTarget::from_record)
            });
            if verified
                .iter()
                .any(|r| r.reservation_id != keep_reservation_id)
                || stray_extra.is_some()
            {
                let mut remaining_targets: Vec<PendingReservationTarget> = verified
                    .iter()
                    .filter(|r| r.reservation_id != keep_reservation_id)
                    .map(PendingReservationTarget::from_record)
                    .collect();
                if let Some(extra) = stray_extra {
                    if !remaining_targets.contains(&extra) {
                        remaining_targets.push(extra);
                    }
                }
                return Err(ReleaseByOwnerAttemptError {
                    error: GpuReservationError::Storage(format!(
                        "session '{owner_id}' still holds unexpected GPU lease(s) after releasing '{release_reservation_id}'"
                    )),
                    captured_targets: remaining_targets,
                    targets_captured: true,
                });
            }
            Ok(verified)
        }
        PendingGpuReservationReconcile::ReleaseAllForSession { adopted_target } => {
            let extra_targets: Vec<PendingReservationTarget> =
                adopted_target.iter().cloned().collect();
            if let Err(mut failed) = registry.release_by_owner_capturing_targets_with_extra(
                GpuReservationOwnerKind::Session,
                owner_id,
                None,
                own_scope,
                &extra_targets,
            ) {
                // A lock timeout can precede the first release snapshot.
                // Persist inside this worker even if the request disconnects.
                // Captured failures use the normal v1 marker below.
                if !failed.targets_captured {
                    if let Some(intent) = recovery {
                        if let Err(error) = intent.persist() {
                            failed.error = GpuReservationError::Storage(format!(
                                "{}; gpu_release_not_durable: {error}", failed.error
                            ));
                        }
                    }
                }
                return Err(failed);
            }
            let all_for_owner = registry
                .list_active_for_owner(GpuReservationOwnerKind::Session, owner_id)
                .map_err(|error| ReleaseByOwnerAttemptError {
                    error,
                    captured_targets: adopted_target.clone().into_iter().collect(),
                    targets_captured: adopted_target.is_some(),
                })?;
            let verified: Vec<GpuReservationRecord> = all_for_owner
                .iter()
                .filter(|r| record_matches_owner_scope(r, own_scope))
                .cloned()
                .collect();
            let stray_adopted = adopted_target.as_ref().and_then(|target| {
                all_for_owner
                    .iter()
                    .find(|r| target.matches_record(r))
                    .map(PendingReservationTarget::from_record)
            });
            if !verified.is_empty() || stray_adopted.is_some() {
                let mut remaining_targets: Vec<PendingReservationTarget> = verified
                    .iter()
                    .map(PendingReservationTarget::from_record)
                    .collect();
                if let Some(extra) = stray_adopted {
                    if !remaining_targets.contains(&extra) {
                        remaining_targets.push(extra);
                    }
                }
                return Err(ReleaseByOwnerAttemptError {
                    error: GpuReservationError::Storage(format!(
                        "session '{owner_id}' still holds {} active GPU reservation(s) after release",
                        remaining_targets.len()
                    )),
                    captured_targets: remaining_targets,
                    targets_captured: true,
                });
            }
            Ok(verified)
        }
    }
}

async fn reconcile_pending_gpu_reservation_under_transition_lock(
    state: &AppState,
    session_id: &str,
    own_scope_epoch: &str,
    _session_transition: &tokio::sync::MutexGuard<'_, ()>,
    recovery: Option<fullmag_runner::gpu_reservations::SessionReleaseIntent>,
) -> Result<Option<Vec<GpuReservationRecord>>, ApiError> {
    let pending = state.pending_gpu_reservation_reconcile.read().await.clone();
    let Some(intent) = pending else {
        if has_pending_session_recovery(state, session_id, own_scope_epoch).await? {
            let registry = session_gpu_registry(state);
            let owner = session_id.to_string();
            let epoch = own_scope_epoch.to_string();
            tokio::task::spawn_blocking(move || {
                registry.reconcile_session_releases(&owner, OwnerReleaseScope::from_scope_epoch(&epoch))
            })
                .await
                .map_err(|err| {
                    ApiError::internal(format!("GPU reservation reconciliation task failed: {err}"))
                })?
                .map_err(map_reservation_error)?;
        }
        return Ok(None);
    };
    let scope_epoch_owned = own_scope_epoch.to_string();
    let registry = session_gpu_registry(state);
    let owner_id = session_id.to_string();
    let intent_for_task = intent.clone();
    let final_active = tokio::task::spawn_blocking(move || {
        let keep_id = match &intent_for_task {
            PendingGpuReservationReconcile::ReleaseSuperseded { keep_reservation_id, .. } => {
                Some(keep_reservation_id.clone())
            }
            PendingGpuReservationReconcile::ReleaseAllForSession { .. } => None,
        };
        // Finish the exact durable marker in this worker, even if the HTTP
        // future goes away while the first locked transaction is in flight.
        release_and_verify_gpu_intent(
            &registry, &owner_id, &scope_epoch_owned, intent_for_task, recovery,
        ).map_err(|failed| {
            if failed.targets_captured && !failed.captured_targets.is_empty() {
                if let Err(reason) = registry.mark_targets_release_pending(
                    GpuReservationOwnerKind::Session,
                    &owner_id,
                    failed.captured_targets,
                    keep_id,
                ) {
                    return ApiError::internal(format!(
                        "{}; gpu_release_not_durable: {reason}", failed.error
                    ));
                }
            }
            ApiError::internal(failed.error.to_string())
        })
    })
    .await
    .map_err(|err| ApiError::internal(format!("GPU reservation reconciliation task failed: {err}")))??;

    let mut guard = state.pending_gpu_reservation_reconcile.write().await;
    if guard.as_ref() == Some(&intent) {
        *guard = None;
    }
    Ok(Some(final_active))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/gpu-reservation",
    responses(
        (status = 200, description = "Current session GPU reservation state", body = SessionGpuReservationResource),
        (status = 404, description = "No active session"),
        (status = 409, description = "Stale session scope or session replaced"),
    ),
    tag = "sessions"
)]
pub async fn get_session_gpu_reservation(
    State(state): State<Arc<AppState>>,
) -> Result<Json<SessionGpuReservationResource>, ApiError> {
    let request_context = crate::capture_current_live_read_context(&state).await?;
    finish_gpu_request(move |client| {
        get_gpu_transaction(state, request_context, client)
    })
    .await
}

async fn get_gpu_transaction(
    state: Arc<AppState>,
    request_context: crate::types::CurrentLiveRequestContext,
    mut client: GpuClient,
) -> GpuRequestResult {
    let expected_context_id = state.bound_session.context_id;
    let session_id = request_context.session_id.clone();

    // Serialize GET with PUT/DELETE under `current_live_session_transition` so
    // pending post-commit reconciliation (including 1-lease `ReleaseAllForSession`),
    // persisted scene-vs-registry reconciliation after restart, and lease
    // lookup/renewal can never interleave with a racing PUT or DELETE.
    let session_transition = gpu_transition(&state, &mut client).await?;
    ensure_bound_context_is_active(&state, &session_id, expected_context_id)?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    let own_scope_epoch = format!(
        "{}:{}",
        state.request_scope_instance_id, request_context.session_epoch
    );

    let _ = reconcile_pending_gpu_reservation_under_transition_lock(
        &state,
        &session_id,
        &own_scope_epoch,
        &session_transition,
        None,
    )
    .await?;
    ensure_bound_context_is_active(&state, &session_id, expected_context_id)?;
    crate::validate_current_live_request_context(&state, &request_context).await?;

    // PUT verifies its exact generation after commit. GET must also see an
    // unattributed legacy predecessor that recovery just restored or retained.
    let mut active_list = {
        let registry = session_gpu_registry(&state);
        let owner_id = session_id.clone();
        let scope_epoch_for_read = own_scope_epoch.clone();
        let own_instance_id = state.request_scope_instance_id.clone();
        tokio::task::spawn_blocking(move || {
            let scope = OwnerReleaseScope::from_scope_epoch(&scope_epoch_for_read);
            let all =
                registry.list_active_for_owner(GpuReservationOwnerKind::Session, &owner_id)?;
            // Inspect ONLY this session's own generation OR unattributed / same-instance
            // legacy (`owner_generation: None`) records. NEVER touch, adopt, or delete a
            // lease carrying another API instance's `api_instance_id` or another live
            // `owner_generation`!
            Ok::<Vec<GpuReservationRecord>, GpuReservationError>(
                all.into_iter()
                    .filter(|r| {
                        record_matches_owner_scope(r, scope)
                            || (r.owner_generation.is_none()
                                && r.api_instance_id
                                    .as_deref()
                                    .is_none_or(|inst| inst == own_instance_id))
                    })
                    .collect(),
            )
        })
        .await
        .map_err(|err| ApiError::internal(format!("GPU reservation lookup failed: {err}")))?
        .map_err(|err: GpuReservationError| ApiError::internal(err.to_string()))?
    };

    // Reconcile the persisted scene document's GPU mode against the registry
    // so a leftover lease that survived a crash/restart never gets renewed when
    // the scene was already persisted as `OnCompute` or pinned to another GPU.
    if !active_list.is_empty() {
        let scene_gpu = {
            let guard = state.current_live_state.read().await;
            guard.as_ref().and_then(|snap| {
                snap.scene_document.as_ref().map(|doc| {
                    doc.study
                        .compute_resources
                        .as_ref()
                        .and_then(|res| res.gpu.clone())
                })
            })
        };
        if let Some(authored_gpu) = scene_gpu {
            let keep = authored_gpu
                .filter(|gpu| gpu.allocation_mode == GpuAllocationModeIR::SessionReserved)
                .and_then(|gpu| {
                    let eligible =
                        filter_eligible_reservations_for_scene_gpu(active_list.clone(), &gpu);
                    select_newest_reservation(&eligible).cloned()
                });
            let keep_target = keep.as_ref().map(PendingReservationTarget::from_record);
            let targets = active_list
                .iter()
                .filter(|record| {
                    keep_target.as_ref().is_none_or(|t| !t.matches_record(record))
                })
                .map(PendingReservationTarget::from_record)
                .collect();
            release_observed_session_leases(
                &state,
                &session_id,
                targets,
                keep.as_ref().map(|record| record.reservation_id.clone()),
            )
            .await?;
            active_list = keep.into_iter().collect();
        }
    }

    if active_list.len() > 1 {
        return Err(ApiError::internal(format!(
            "session '{session_id}' holds {} concurrent GPU reservations",
            active_list.len()
        )));
    }

    let active = if let Some(record) = active_list.into_iter().next() {
        renew_observed_session_lease(&state, record).await?
    } else {
        None
    };
    ensure_bound_context_is_active(&state, &session_id, expected_context_id)?;
    crate::validate_current_live_request_context(&state, &request_context).await?;
    *state.active_gpu_reservation_target.write().await = active
        .as_ref()
        .map(PendingReservationTarget::from_record);
    drop(session_transition);

    let allocation_mode = if active.is_some() {
        GpuAllocationModeSchema::SessionReserved
    } else {
        GpuAllocationModeSchema::OnCompute
    };
    Ok(Json(SessionGpuReservationResource {
        session_id,
        allocation_mode,
        reservation: active.as_ref().map(GpuReservationResource::from),
        selection_reason: None,
    }))
}

#[utoipa::path(
    put,
    path = "/v2/sessions/current/gpu-reservation",
    request_body = SessionGpuReservationRequest,
    responses(
        (status = 200, description = "Acquired or updated exclusive GPU reservation for the current session", body = SessionGpuReservationResource),
        (status = 400, description = "Invalid GPU selection or incompatible CUDA architecture"),
        (status = 404, description = "No active session"),
        (status = 409, description = "Requested GPU is already reserved by another session or run, or session scope is stale"),
    ),
    tag = "sessions"
)]
pub async fn put_session_gpu_reservation(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SessionGpuReservationRequest>,
) -> Result<Json<SessionGpuReservationResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    finish_gpu_request(move |client| {
        put_gpu_transaction(
            state,
            req,
            request_context,
            client,
            #[cfg(test)]
            None,
        )
    })
    .await
}

async fn put_gpu_transaction(
    state: Arc<AppState>,
    req: SessionGpuReservationRequest,
    request_context: crate::types::CurrentLiveRequestContext,
    mut client: GpuClient,
    #[cfg(test)] mut after_lookup: Option<Box<dyn FnOnce() + Send>>,
) -> GpuRequestResult {
    let expected_context_id = state.bound_session.context_id;
    let expected_epoch = request_context.session_epoch;
    let (session_id, session_name, needs_scene_load) = {
        let guard = state.current_live_state.read().await;
        let snap = guard
            .as_ref()
            .ok_or_else(crate::missing_current_live_workspace_error)?;
        (
            snap.session.session_id.clone(),
            snap.session.problem_name.clone(),
            snap.scene_document.is_none() && !snap.session.script_path.trim().is_empty(),
        )
    };
    ensure_bound_context_is_active(&state, &session_id, expected_context_id)?;

    let own_scope_epoch = format!("{}:{expected_epoch}", state.request_scope_instance_id);
    let expected_prior_reservation = state.active_gpu_reservation_target.read().await.clone();
    let (selector, selection_request, owner_label) = build_validated_selection_request(
        &session_id,
        &session_name,
        &req,
        Some(&own_scope_epoch),
        expected_prior_reservation.clone(),
        None,
        None,
    )?;

    // Finish pending releases and handoff rollbacks before inventory discovery so
    // `select_gpu` sees the exact reconciled lease state and retries are idempotent.
    if state.pending_gpu_reservation_reconcile.read().await.is_some()
        || has_pending_session_recovery(&state, &session_id, &own_scope_epoch).await?
    {
        let session_transition = gpu_transition(&state, &mut client).await?;
        if state.current_live_session_epoch.load(Ordering::Acquire) != expected_epoch {
            return Err(ApiError::conflict_with_code(
                "request_context_stale",
                "live session epoch changed while reconciling GPU reservation",
            ));
        }
        ensure_bound_context_is_active(&state, &session_id, expected_context_id)?;
        crate::validate_current_live_request_context(&state, &request_context).await?;
        let _ = reconcile_pending_gpu_reservation_under_transition_lock(
            &state,
            &session_id,
            &own_scope_epoch,
            &session_transition,
            None,
        )
        .await?;
    }

    // If a script-backed session hasn't materialized its SceneDocument yet,
    // load it outside the transition lock so we never run Python while holding
    // `current_live_session_transition`, and fail early if context is stale.
    if needs_scene_load {
        let _ = crate::get_or_load_current_live_scene_document_for_context(&state, &request_context)
            .await?;
    }

    for attempt in 0..3 {
        let snapshot = discover_platform_gpu_inventory(&state).await?;
        let decision = select_gpu(&snapshot, &selection_request).map_err(map_selection_error)?;

        let session_transition = gpu_transition(&state, &mut client).await?;
        if state.current_live_session_epoch.load(Ordering::Acquire) != expected_epoch {
            return Err(ApiError::conflict_with_code(
                "request_context_stale",
                "live session epoch changed while acquiring GPU reservation",
            ));
        }
        ensure_bound_context_is_active(&state, &session_id, expected_context_id)?;
        crate::validate_current_live_request_context(&state, &request_context).await?;
        let _ = reconcile_pending_gpu_reservation_under_transition_lock(
            &state,
            &session_id,
            &own_scope_epoch,
            &session_transition,
            None,
        )
        .await?;

        let current_expected_prior = state.active_gpu_reservation_target.read().await.clone();
        let acquire_req = GpuReservationRequest {
            gpu_uuid: decision.selected.uuid.clone(),
            gpu_name: decision.selected.name.clone(),
            gpu_ordinal_hint: decision.selected.cuda_ordinal,
            owner_kind: GpuReservationOwnerKind::Session,
            owner_id: session_id.clone(),
            owner_label: owner_label.clone(),
            api_instance_id: Some(state.request_scope_instance_id.clone()),
            owner_generation: Some(own_scope_epoch.clone()),
            ttl_ms: Some(req.ttl_ms.unwrap_or(DEFAULT_SESSION_RESERVATION_TTL_MS)),
            // Keep any previous lease alive until the scene commit succeeds so no
            // other session can steal the previous GPU before rollback completes.
            replace_owner_reservations: false,
        };
        let registry = session_gpu_registry(&state);
        let owner_for_lookup = session_id.clone();
        let scope_for_lookup = own_scope_epoch.clone();
        let expected_prior_for_reserve = current_expected_prior.clone();
        #[cfg(test)]
        let after_lookup = after_lookup.take();
        let (previous_records, acquired) = tokio::task::spawn_blocking(move || {
            let own_scope = OwnerReleaseScope::from_scope_epoch(&scope_for_lookup);
            let all = registry.list_active_for_owner(
                GpuReservationOwnerKind::Session,
                &owner_for_lookup,
            )?;
            // Observe ONLY leases belonging to this session's own generation OR
            // the explicitly expected prior lease — NEVER another live generation!
            let prev_list: Vec<GpuReservationRecord> = all
                .into_iter()
                .filter(|r| {
                    record_matches_owner_scope(r, own_scope)
                        || expected_prior_for_reserve
                            .as_ref()
                            .is_some_and(|exp| exp.matches_record(r))
                })
                .collect();
            #[cfg(test)]
            if let Some(hook) = after_lookup {
                hook();
            }
            let res = registry.reserve_for_session_scene(
                acquire_req,
                expected_prior_for_reserve.as_ref(),
            );
            Ok::<_, GpuReservationError>((prev_list, res))
        })
        .await
        .map_err(|err| ApiError::internal(format!("GPU reservation task failed: {err}")))?
        .map_err(map_reservation_error)?;

        let (handoff_outcome, deferred_renewal) = match acquired {
            Ok(outcome) => outcome,
            Err(GpuReservationError::Conflict { .. })
                if attempt < 2
                    && matches!(
                        selector,
                        GpuSelectorIR::AnyCompatible | GpuSelectorIR::AllowList
                    ) =>
            {
                drop(session_transition);
                continue;
            }
            Err(err) => return Err(map_reservation_error(err)),
        };
        let mut record = handoff_outcome.record;

        // A peer may release the observed lease before acquisition. Only
        // records removed by our locked handoff can be restored on this GPU.
        let previous_record = handoff_outcome.replaced_records.into_iter().next().or_else(|| {
            if deferred_renewal.is_some() {
                return None;
            }
            previous_records.into_iter().find(|prior| {
                prior.gpu_uuid != record.gpu_uuid && prior.reservation_id != record.reservation_id
            })
        });

        // Sync the authored SceneDocument study.compute_resources.gpu while still
        // holding `session_transition` and keeping `previous_record` leased.
        // A same-generation renewal has not touched the old deadline. Only a
        // newly acquired lease can require rollback if scene publication fails.
        let current_scene = {
            let guard = state.current_live_state.read().await;
            guard.as_ref().and_then(|snap| snap.scene_document.clone())
        };
        let has_scene = current_scene.is_some();
        let mut scene_committed = false;
        if let Some(mut scene) = current_scene {
            let mut resources = scene
                .study
                .compute_resources
                .clone()
                .unwrap_or_else(ComputeResourcesIR::default);
            let prev_gpu = resources.gpu.clone().unwrap_or_default();
            let desired_gpu = GpuResourcesIR {
                selector: req
                    .selector
                    .map(Into::into)
                    .unwrap_or(GpuSelectorIR::Required),
                device_uuids: if req.selector.map(GpuSelectorIR::from)
                    == Some(GpuSelectorIR::AnyCompatible)
                {
                    Vec::new()
                } else if !req.device_uuids.is_empty() {
                    req.device_uuids
                        .iter()
                        .filter_map(|u| normalize_gpu_uuid(u))
                        .collect()
                } else {
                    vec![record.gpu_uuid.clone()]
                },
                devices_per_task: 1,
                vram_per_device_bytes: req.min_vram_bytes.or(prev_gpu.vram_per_device_bytes),
                selection_policy: req
                    .selection_policy
                    .map(Into::into)
                    .unwrap_or(prev_gpu.selection_policy),
                allocation_mode: GpuAllocationModeIR::SessionReserved,
            };
            let needs_device_update = scene.study.requested_device.eq_ignore_ascii_case("cpu");
            let scene_already_matches = resources.gpu.as_ref() == Some(&desired_gpu)
                && !needs_device_update;
            if !scene_already_matches {
                resources.gpu = Some(desired_gpu);
                scene.study.compute_resources = Some(resources);
                if needs_device_update {
                    scene.study.requested_device = "gpu".to_string();
                }
                if let Err(mut commit_err) =
                    crate::commit_current_live_scene_document_for_context_under_transition_lock(
                        &state,
                        &request_context,
                        scene,
                        &session_transition,
                    )
                    .await
                {
                    if deferred_renewal.is_some() {
                        // No ledger write to undo, even if the registry is now busy.
                        return Err(commit_err);
                    }
                    let rollback_registry = session_gpu_registry(&state);
                    let rollback_owner = session_id.clone();
                    let rollback_target = PendingReservationTarget::from_record(&record);
                    let rollback_target_for_task = rollback_target.clone();
                    let rollback_res_id = record.reservation_id.clone();
                    let rollback_gpu_uuid = record.gpu_uuid.clone();
                    let previous_for_rollback = previous_record.clone();
                    let rollback_result = tokio::task::spawn_blocking(move || match previous_for_rollback {
                        Some(prev) if prev.gpu_uuid == rollback_gpu_uuid => {
                            // Same GPU was replaced with a freshly minted reservation_id
                            // (e.g. different `api_instance_id` or `owner_generation`), so
                            // `prev` was already removed from the ledger; atomically remove
                            // the newly minted lease AND restore exact `prev` in one lock!
                            rollback_registry.rollback_owner_handoff_target(
                                &rollback_target_for_task,
                                GpuReservationOwnerKind::Session,
                                &rollback_owner,
                                vec![prev],
                            )
                        }
                        // A prior lease on another GPU was never removed.
                        _ => rollback_registry
                            .release(&rollback_res_id, Some(&rollback_owner))
                            .map(|_| ()),
                    })
                    .await;
                    let rollback_err_detail: Option<String> = match rollback_result {
                        Ok(Ok(())) => None,
                        Ok(Err(GpuReservationError::Conflict { gpu_uuid, held_by })) => {
                            // `rollback_owner_handoff_target` already committed removal of
                            // `rollback_target` without overwriting `held_by`. NEVER queue a zombie
                            // `PendingHandoffRollback` that could later resurrect stale `prev`
                            // once the conflicting newer owner legitimately releases `gpu_uuid`!
                            let detail = format!(
                                "aborted lease '{}' rollback hit conflict on GPU {} now held by {} '{}' (generation {:?})",
                                record.reservation_id,
                                gpu_uuid,
                                held_by.owner_kind.as_str(),
                                held_by.owner_id,
                                held_by.owner_generation,
                            );
                            tracing::warn!(
                                session_id = %session_id,
                                gpu_uuid = %gpu_uuid,
                                held_by_owner = %held_by.owner_id,
                                held_by_generation = ?held_by.owner_generation,
                                "{detail}"
                            );
                            commit_err.message = format!(
                                "{}; gpu_handoff_rollback_partial_conflict: {detail}",
                                commit_err.message
                            );
                            None
                        }
                        Ok(Err(err)) => Some(err.to_string()),
                        Err(join_err) => Some(format!("rollback task failed: {join_err}")),
                    };
                    if let Some(rollback_err) = rollback_err_detail {
                        match previous_record {
                            Some(prev) if prev.gpu_uuid == record.gpu_uuid => {
                                let recovery_entry = PendingHandoffRollback {
                                    recovery_id: crate::uuid_v4_hex(),
                                    owner_kind: GpuReservationOwnerKind::Session,
                                    new_owner_id: session_id.clone(),
                                    remove_target: rollback_target.clone(),
                                    restore_records: vec![prev],
                                    conflict_detail: Some(rollback_err.clone()),
                                    recorded_at_unix_ms: now_unix_ms(),
                                };
                                let reg_for_recovery = session_gpu_registry(&state);
                                match tokio::task::spawn_blocking(move || {
                                    reg_for_recovery
                                        .record_handoff_rollback_recovery(recovery_entry)
                                })
                                .await
                                {
                                    Ok(Ok(_)) => {
                                        commit_err.message = format!(
                                            "{}; gpu_handoff_rollback_recovery_queued: {rollback_err}",
                                            commit_err.message
                                        );
                                    }
                                    Ok(Err(persist_err)) => {
                                        commit_err.message = format!(
                                            "{}; gpu_handoff_rollback_recovery_not_durable: {rollback_err}; persist failed: {persist_err}",
                                            commit_err.message
                                        );
                                    }
                                    Err(join_err) => {
                                        commit_err.message = format!(
                                            "{}; gpu_handoff_rollback_recovery_not_durable: {rollback_err}; recovery persistence task failed: {join_err}",
                                            commit_err.message
                                        );
                                    }
                                }
                            }
                            Some(prev) => {
                                let reg_for_mark = session_gpu_registry(&state);
                                let owner_for_mark = session_id.clone();
                                let keep_for_mark = prev.reservation_id.clone();
                                let target_for_mark = rollback_target.clone();
                                let mark_res = tokio::task::spawn_blocking(move || {
                                    reg_for_mark.mark_targets_release_pending(
                                        GpuReservationOwnerKind::Session,
                                        &owner_for_mark,
                                        vec![target_for_mark],
                                        Some(keep_for_mark),
                                    )
                                })
                                .await;
                                *state.pending_gpu_reservation_reconcile.write().await = Some(
                                    PendingGpuReservationReconcile::ReleaseSuperseded {
                                        release_reservation_id: record.reservation_id.clone(),
                                        release_target: Some(rollback_target),
                                        keep_reservation_id: prev.reservation_id,
                                    },
                                );
                                match mark_res {
                                    Ok(Ok(_)) => {}
                                    Ok(Err(persist_err)) => {
                                        commit_err.message = format!(
                                            "{}; gpu_rollback_recovery_not_durable: {rollback_err}; persist failed: {persist_err}",
                                            commit_err.message
                                        );
                                    }
                                    Err(join_err) => {
                                        commit_err.message = format!(
                                            "{}; gpu_rollback_recovery_not_durable: {rollback_err}; recovery persistence task failed: {join_err}",
                                            commit_err.message
                                        );
                                    }
                                }
                            }
                            None => {
                                let reg_for_mark = session_gpu_registry(&state);
                                let owner_for_mark = session_id.clone();
                                let target_for_mark = rollback_target.clone();
                                let mark_res = tokio::task::spawn_blocking(move || {
                                    reg_for_mark.mark_targets_release_pending(
                                        GpuReservationOwnerKind::Session,
                                        &owner_for_mark,
                                        vec![target_for_mark],
                                        None,
                                    )
                                })
                                .await;
                                *state.pending_gpu_reservation_reconcile.write().await =
                                    Some(PendingGpuReservationReconcile::ReleaseAllForSession {
                                        adopted_target: Some(rollback_target),
                                    });
                                match mark_res {
                                    Ok(Ok(_)) => {}
                                    Ok(Err(persist_err)) => {
                                        commit_err.message = format!(
                                            "{}; gpu_rollback_recovery_not_durable: {rollback_err}; persist failed: {persist_err}",
                                            commit_err.message
                                        );
                                    }
                                    Err(join_err) => {
                                        commit_err.message = format!(
                                            "{}; gpu_rollback_recovery_not_durable: {rollback_err}; recovery persistence task failed: {join_err}",
                                            commit_err.message
                                        );
                                    }
                                }
                            }
                        }
                    }
                    return Err(commit_err);
                }
                scene_committed = true;
            }
        }

        let scene_status = if scene_committed {
            "GPU selection was saved to the scene"
        } else if has_scene {
            "GPU selection already matched the scene"
        } else {
            "No scene document was present"
        };
        let lease_conflict = || {
            ApiError::conflict_with_code(
                "gpu_reservation_conflict",
                format!(
                    "{scene_status}. The GPU reservation is missing or changed. Read the current reservation before retrying."
                ),
            )
        };
        let unconfirmed = |reason: String| {
            ApiError::internal(format!("{scene_status}. Could not confirm the GPU reservation: {reason}"))
        };
        if let Some(renewal) = deferred_renewal {
            let registry = session_gpu_registry(&state);
            record = tokio::task::spawn_blocking(move || registry.commit_session_renewal(renewal))
                .await
                .map_err(|err| unconfirmed(err.to_string()))?
                .map_err(|err| match err {
                    GpuReservationError::NotFound { .. } | GpuReservationError::Conflict { .. } => {
                        lease_conflict()
                    }
                    other => unconfirmed(other.to_string()),
                })?;
        }

        // Scene commit succeeded (or already matched / no SceneDocument exists):
        // NOW durably record and release any prior lease on a different GPU that was
        // held across the commit boundary — carrying its exact `release_target` so
        // adopted legacy leases outside `own_scope` are also released cleanly —
        // propagating EVERY error so we NEVER return 200 OK while holding 2 GPUs.
        if let Some(prev) = previous_record
            .as_ref()
            .filter(|prev| prev.reservation_id != record.reservation_id && prev.gpu_uuid != record.gpu_uuid)
        {
            *state.pending_gpu_reservation_reconcile.write().await = Some(
                PendingGpuReservationReconcile::ReleaseSuperseded {
                    release_reservation_id: prev.reservation_id.clone(),
                    release_target: Some(PendingReservationTarget::from_record(prev)),
                    keep_reservation_id: record.reservation_id.clone(),
                },
            );
            let _ = reconcile_pending_gpu_reservation_under_transition_lock(
                &state,
                &session_id,
                &own_scope_epoch,
                &session_transition,
                None,
            )
            .await
            .map_err(|mut err| {
                err.message = format!("{scene_status}. {}", err.message);
                err
            })?;
        }

        // Re-read after every acquisition, renewal and cleanup. An ID alone
        // cannot distinguish another heartbeat or a pending release.
        let registry = session_gpu_registry(&state);
        let owner = session_id.clone();
        let observed = tokio::task::spawn_blocking(move || {
            registry.observe_active_for_owner(GpuReservationOwnerKind::Session, &owner)
        })
        .await
        .map_err(|err| unconfirmed(err.to_string()))?
        .map_err(|err| unconfirmed(err.to_string()))?;
        let scope = OwnerReleaseScope::from_scope_epoch(&own_scope_epoch);
        let mut own_records = observed.iter().filter(|r| record_matches_owner_scope(r, scope));
        if own_records.next() != Some(&record) || own_records.next().is_some() {
            return Err(lease_conflict());
        }

        *state.active_gpu_reservation_target.write().await =
            Some(PendingReservationTarget::from_record(&record));

        if !has_scene || !scene_committed {
            let snapshot_opt = state.current_live_state.read().await.clone();
            if let Some(snapshot) = snapshot_opt {
                let display_revision = state.current_display_selection.read().await.revision;
                let realtime_state = current_live_realtime_state_from_snapshot(
                    state.as_ref(),
                    &snapshot,
                    display_revision,
                )
                .await;
                let _ = publish_current_live_realtime_batch_changed(
                    state.as_ref(),
                    &realtime_state,
                    false,
                    0,
                )
                .await;
            }
        }

        return Ok(Json(SessionGpuReservationResource {
            session_id,
            allocation_mode: GpuAllocationModeSchema::SessionReserved,
            reservation: Some(GpuReservationResource::from(&record)),
            selection_reason: Some(decision.selection_reason),
        }));
    }

    Err(ApiError::conflict_with_code(
        "gpu_reservation_conflict",
        "unable to reserve a free compatible GPU after concurrent contention retries",
    ))
}

#[utoipa::path(
    delete,
    path = "/v2/sessions/current/gpu-reservation",
    responses(
        (status = 200, description = "Released current session GPU reservation and returned to on_compute mode", body = SessionGpuReservationResource),
        (status = 404, description = "No active session"),
        (status = 409, description = "Stale session scope or session replaced"),
    ),
    tag = "sessions"
)]
pub async fn delete_session_gpu_reservation(
    State(state): State<Arc<AppState>>,
) -> Result<Json<SessionGpuReservationResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    finish_gpu_request(move |client| {
        delete_gpu_transaction(state, request_context, client)
    })
    .await
}

async fn delete_gpu_transaction(
    state: Arc<AppState>,
    request_context: crate::types::CurrentLiveRequestContext,
    mut client: GpuClient,
) -> GpuRequestResult {
    let expected_context_id = state.bound_session.context_id;
    let expected_epoch = request_context.session_epoch;
    let session_id = request_context.session_id.clone();
    ensure_bound_context_is_active(&state, &session_id, expected_context_id)?;

    let needs_scene_load = {
        let guard = state.current_live_state.read().await;
        guard
            .as_ref()
            .is_some_and(|snap| snap.scene_document.is_none() && !snap.session.script_path.trim().is_empty())
    };
    if needs_scene_load {
        let _ = crate::get_or_load_current_live_scene_document_for_context(&state, &request_context)
            .await?;
    }

    let session_transition = gpu_transition(&state, &mut client).await?;
    if state.current_live_session_epoch.load(Ordering::Acquire) != expected_epoch {
        return Err(ApiError::conflict_with_code(
            "request_context_stale",
            "live session epoch changed while releasing GPU reservation",
        ));
    }
    ensure_bound_context_is_active(&state, &session_id, expected_context_id)?;
    crate::validate_current_live_request_context(&state, &request_context).await?;

    // Capture exact identities while the scene is still unchanged. No ledger
    // lock crosses scene validation, and this snapshot cannot release anything.
    let own_scope_epoch = format!("{}:{expected_epoch}", state.request_scope_instance_id);
    let adopted_target = state.active_gpu_reservation_target.read().await.clone();
    let registry = session_gpu_registry(&state);
    let owner = session_id.clone();
    let scope_epoch = own_scope_epoch.clone();
    let adopted = adopted_target.clone();
    let recovery = tokio::task::spawn_blocking(move || {
        registry.capture_session_release(
            &owner,
            OwnerReleaseScope::from_scope_epoch(&scope_epoch),
            adopted,
        )
    })
    .await
    .map_err(|e| ApiError::internal(format!("GPU release capture failed: {e}")))?
    .map_err(map_reservation_error)?;

    let current_scene = {
        let guard = state.current_live_state.read().await;
        guard.as_ref().and_then(|snap| snap.scene_document.clone())
    };
    let has_scene = current_scene.is_some();
    let mut scene_committed = false;
    if let Some(mut scene) = current_scene {
        let already_on_compute = scene
            .study
            .compute_resources
            .as_ref()
            .and_then(|res| res.gpu.as_ref())
            .is_none_or(|gpu| gpu.allocation_mode == GpuAllocationModeIR::OnCompute);
        if !already_on_compute {
            if let Some(resources) = scene.study.compute_resources.as_mut() {
                if let Some(gpu) = resources.gpu.as_mut() {
                    gpu.allocation_mode = GpuAllocationModeIR::OnCompute;
                }
            }
            // Commit the updated scene FIRST while still holding the session's GPU lease.
            // If commit fails, the old lease was never released so no second session can
            // take over the GPU and scene + registry remain strictly consistent.
            crate::commit_current_live_scene_document_for_context_under_transition_lock(
                &state,
                &request_context,
                scene,
                &session_transition,
            )
            .await?;
            scene_committed = true;
        }
    }

    // ONLY AFTER scene commit succeeds (or scene is already OnCompute / absent),
    // record pending release intent and release ONLY leases matching this session's
    // own generation scope (plus any exact adopted legacy lease recorded in
    // `active_gpu_reservation_target`). If release fails, `ReleaseAllForSession`
    // stays armed and we return 500 so the next retry or GET finishes releasing
    // idempotently without leaking an adopted lease or touching another generation.
    *state.pending_gpu_reservation_reconcile.write().await =
        Some(PendingGpuReservationReconcile::ReleaseAllForSession { adopted_target });
    let _ = reconcile_pending_gpu_reservation_under_transition_lock(
        &state,
        &session_id,
        &own_scope_epoch,
        &session_transition,
        recovery,
    )
    .await?;
    *state.active_gpu_reservation_target.write().await = None;

    if !has_scene || !scene_committed {
        let snapshot_opt = state.current_live_state.read().await.clone();
        if let Some(snapshot) = snapshot_opt {
            let display_revision = state.current_display_selection.read().await.revision;
            let realtime_state = current_live_realtime_state_from_snapshot(
                state.as_ref(),
                &snapshot,
                display_revision,
            )
            .await;
            let _ = publish_current_live_realtime_batch_changed(
                state.as_ref(),
                &realtime_state,
                false,
                0,
            )
            .await;
        }
    }

    Ok(Json(SessionGpuReservationResource {
        session_id,
        allocation_mode: GpuAllocationModeSchema::OnCompute,
        reservation: None,
        selection_reason: Some(
            "Session GPU reservation released; GPU will be selected at Compute time.".to_string(),
        ),
    }))
}

#[cfg(test)]
mod observation_tests {
    use super::*;
    use crate::router_v2::handlers::sessions::status::get_status;
    use fullmag_runner::gpu_reservations::GpuReservationRegistry;
    use std::time::Duration;

    async fn cpu_session(registry: GpuReservationRegistry) -> Arc<AppState> {
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        Arc::get_mut(&mut state).unwrap().gpu_reservations = registry;
        let mut scene = crate::router_v2::handlers::sessions::create::create_empty_scene_document(
            &serde_json::from_value(serde_json::json!({
                "name": "CPU", "backend": "fem", "device": "cpu", "precision": "double"
            }))
            .unwrap(),
        )
        .unwrap();
        scene.study.compute_resources = None;
        let mut guard = state.current_live_state.write().await;
        guard.as_mut().unwrap().scene_document = Some(scene);
        drop(guard);
        state
    }

    fn request(state: &AppState, generation: &str) -> GpuReservationRequest {
        GpuReservationRequest {
            gpu_uuid: "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f".into(),
            gpu_name: "test GPU".into(),
            gpu_ordinal_hint: Some(0),
            owner_kind: GpuReservationOwnerKind::Session,
            owner_id: "test-session".into(),
            owner_label: "test".into(),
            api_instance_id: Some(state.request_scope_instance_id.clone()),
            owner_generation: Some(generation.into()),
            ttl_ms: None,
            replace_owner_reservations: true,
        }
    }

    fn reserve(state: &AppState, generation: &str) -> GpuReservationRecord {
        state.gpu_reservations.reserve(request(state, generation)).unwrap()
    }

    fn generation(state: &AppState) -> String {
        format!(
            "{}:{}",
            state.request_scope_instance_id,
            state.current_live_session_epoch.load(Ordering::Acquire)
        )
    }

    fn legacy_lease(state: &AppState) -> GpuReservationRecord {
        state
            .gpu_reservations
            .reserve(GpuReservationRequest {
                owner_generation: None,
                api_instance_id: None,
                ..request(state, &generation(state))
            })
            .unwrap()
    }

    fn aborted_handoff(
        state: &AppState,
        prior: &GpuReservationRecord,
        scope_epoch: &str,
    ) -> PendingHandoffRollback {
        let outcome = state
            .gpu_reservations
            .reserve_with_scoped_owner_handoff_detailed(
                request(state, scope_epoch),
                None,
                Some(&PendingReservationTarget::from_record(prior)),
            )
            .unwrap();
        assert_eq!(outcome.replaced_records, [prior.clone()]);
        PendingHandoffRollback {
            recovery_id: crate::uuid_v4_hex(),
            owner_kind: prior.owner_kind,
            new_owner_id: prior.owner_id.clone(),
            remove_target: PendingReservationTarget::from_record(&outcome.record),
            restore_records: outcome.replaced_records,
            conflict_detail: None,
            recorded_at_unix_ms: now_unix_ms(),
        }
    }

    #[tokio::test]
    async fn cpu_status_skips_gpu_io_and_preserves_a_durable_release_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu-reservations.v1.json");
        let state = cpu_session(GpuReservationRegistry::open(&path)).await;
        let status = get_status(State(state.clone())).await.unwrap().0;
        assert!(status.gpu_reservation.is_none());
        assert!(!dir.path().join("gpu-reservations.v1.json.lock").exists());
        let generation = generation(&state);
        let record = reserve(&state, &generation);
        let peer = GpuReservationRegistry::open(&path);
        peer.mark_targets_release_pending(
            record.owner_kind,
            &record.owner_id,
            vec![PendingReservationTarget::from_record(&record)],
            None,
        )
        .unwrap();
        assert!(state.pending_gpu_reservation_reconcile.read().await.is_none());
        let before = std::fs::read(&path).unwrap();
        let status = get_status(State(state.clone())).await.unwrap().0;
        assert!(status.gpu_reservation.is_none());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(peer.has_pending_owner_release(record.owner_kind, &record.owner_id));
        let observed = get_session_gpu_reservation(State(state)).await.unwrap().0;
        assert!(observed.reservation.is_none());
        assert!(peer.list_active().unwrap().is_empty());
        assert!(!peer.has_pending_owner_release(record.owner_kind, &record.owner_id));
    }

    async fn reserved_session(registry: GpuReservationRegistry) -> Arc<AppState> {
        let state = cpu_session(registry).await;
        {
            let mut guard = state.current_live_state.write().await;
            let scene = guard.as_mut().unwrap().scene_document.as_mut().unwrap();
            scene.study.compute_resources = Some(ComputeResourcesIR {
                gpu: Some(GpuResourcesIR {
                    allocation_mode: GpuAllocationModeIR::SessionReserved,
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
        state
    }

    #[tokio::test]
    async fn get_retries_a_standalone_handoff_rollback_before_confirming_the_lease() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu-reservations.v1.json");
        let state = reserved_session(GpuReservationRegistry::open(&path)).await;
        let prior = legacy_lease(&state);
        let target = PendingReservationTarget::from_record(&prior);
        *state.active_gpu_reservation_target.write().await = Some(target.clone());
        let rollback = aborted_handoff(&state, &prior, &generation(&state));
        let peer = GpuReservationRegistry::open(&path);
        let observed = peer.list_active().unwrap().pop().unwrap();
        peer.record_handoff_rollback_recovery(rollback.clone()).unwrap();
        assert!(!peer.has_pending_owner_release(prior.owner_kind, &prior.owner_id));
        assert!(state.pending_gpu_reservation_reconcile.read().await.is_none());

        // A rollback queued between lookup and renewal is not a confirmed loss.
        for predecessor in [observed, prior.clone()] {
            let error = renew_observed_session_lease(&state, predecessor).await.unwrap_err();
            assert_eq!(error.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
            assert!(error.message.contains("rollback"));
        }

        state.gpu_reservations.fail_next_release_for_test();
        let error = get_session_gpu_reservation(State(state.clone())).await.unwrap_err();
        assert_eq!(error.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        assert!(error.message.contains("injected GPU reservation release failure"));
        assert_eq!(state.active_gpu_reservation_target.read().await.as_ref(), Some(&target));
        assert_eq!(peer.pending_handoff_rollbacks(), [rollback]);

        let response = get_session_gpu_reservation(State(state.clone())).await.unwrap().0;
        assert_eq!(response.allocation_mode, GpuAllocationModeSchema::SessionReserved);
        assert_eq!(response.reservation.unwrap().reservation_id, prior.reservation_id);
        assert_eq!(state.active_gpu_reservation_target.read().await.as_ref(), Some(&target));
        assert!(peer.pending_handoff_rollbacks().is_empty());
        assert_eq!(peer.list_active().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn get_commits_memory_only_rollback_when_the_aborted_lease_is_already_gone() {
        let state = reserved_session(GpuReservationRegistry::in_memory()).await;
        let prior = legacy_lease(&state);
        let rollback = aborted_handoff(&state, &prior, &generation(&state));
        let registry = &state.gpu_reservations;
        registry
            .release(&rollback.remove_target.reservation_id, Some(&prior.owner_id))
            .unwrap();
        registry.fail_next_pending_write_for_test();
        assert!(registry.record_handoff_rollback_recovery(rollback).is_err());
        assert!(registry.list_active().unwrap().is_empty());

        let response = get_session_gpu_reservation(State(state.clone())).await.unwrap().0;
        assert_eq!(response.reservation.unwrap().reservation_id, prior.reservation_id);
        assert_eq!(registry.list_active().unwrap()[0].reservation_id, prior.reservation_id);
        assert!(registry.pending_handoff_rollbacks().is_empty());
    }

    #[tokio::test]
    async fn older_get_does_not_run_a_newer_epochs_standalone_handoff_rollback() {
        let state = reserved_session(GpuReservationRegistry::in_memory()).await;
        let prior = legacy_lease(&state);
        let newer = format!(
            "{}:{}",
            state.request_scope_instance_id,
            state.current_live_session_epoch.load(Ordering::Acquire) + 1
        );
        let rollback = aborted_handoff(&state, &prior, &newer);
        let registry = &state.gpu_reservations;
        registry.record_handoff_rollback_recovery(rollback.clone()).unwrap();
        let before = registry.list_active().unwrap();

        let response = get_session_gpu_reservation(State(state.clone())).await.unwrap().0;
        assert!(response.reservation.is_none());
        assert!(state.active_gpu_reservation_target.read().await.is_none());
        assert_eq!(registry.list_active().unwrap(), before);
        assert_eq!(registry.pending_handoff_rollbacks(), [rollback]);
    }

    #[tokio::test]
    async fn own_pending_release_cannot_replay_another_epochs_handoff() {
        let state = reserved_session(GpuReservationRegistry::in_memory()).await;
        let prior = legacy_lease(&state);
        let newer = format!(
            "{}:{}",
            state.request_scope_instance_id,
            state.current_live_session_epoch.load(Ordering::Acquire) + 1
        );
        let rollback = aborted_handoff(&state, &prior, &newer);
        let registry = &state.gpu_reservations;
        let own = registry.reserve(GpuReservationRequest {
            gpu_uuid: "GPU-29800bbf-865d-2464-c143-8caef386f74a".into(),
            replace_owner_reservations: false,
            ..request(&state, &generation(&state))
        }).unwrap();
        registry.record_handoff_rollback_recovery(rollback.clone()).unwrap();

        // An older request may also have real cleanup to do. It must not
        // activate the foreign rollback via a global reconciliation pass.
        registry.mark_targets_release_pending(
            own.owner_kind, &own.owner_id,
            vec![PendingReservationTarget::from_record(&own)], None,
        ).unwrap();
        let before = registry.list_active().unwrap();
        let error = get_session_gpu_reservation(State(state.clone())).await.unwrap_err();
        assert!(error.message.contains("another session generation"), "{error}");
        assert_eq!(registry.list_active().unwrap(), before);
        assert!(registry.has_pending_owner_release(own.owner_kind, &own.owner_id));
        assert_eq!(registry.pending_handoff_rollbacks(), [rollback]);
    }

    #[tokio::test]
    async fn first_get_after_pending_release_preserves_legacy_keep_and_isolates_newer_epoch() {
        let state = reserved_session(GpuReservationRegistry::in_memory()).await;
        let registry = &state.gpu_reservations;
        let keep = legacy_lease(&state);
        let superseded = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: "GPU-29800bbf-865d-2464-c143-8caef386f74a".into(),
                replace_owner_reservations: false,
                ..request(&state, &generation(&state))
            })
            .unwrap();
        let newer = format!(
            "{}:{}",
            state.request_scope_instance_id,
            state.current_live_session_epoch.load(Ordering::Acquire) + 1
        );
        let other = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: "GPU-33445566-7788-4912-babc-66778899aabb".into(),
                ..request(&state, &newer)
            })
            .unwrap();
        registry
            .mark_targets_release_pending(
                superseded.owner_kind,
                &superseded.owner_id,
                vec![PendingReservationTarget::from_record(&superseded)],
                Some(keep.reservation_id.clone()),
            )
            .unwrap();

        let response = get_session_gpu_reservation(State(state.clone())).await.unwrap().0;
        assert_eq!(response.reservation.unwrap().reservation_id, keep.reservation_id);
        assert_eq!(
            *state.active_gpu_reservation_target.read().await,
            Some(PendingReservationTarget::from_record(&keep))
        );
        let records = registry.list_active().unwrap();
        assert_eq!(records.len(), 2);
        assert!(records.contains(&other));
        assert!(!registry.has_pending_owner_release(superseded.owner_kind, &superseded.owner_id));
    }

    #[tokio::test]
    async fn reserved_status_observes_only_its_generation_without_renewal() {
        let state = reserved_session(GpuReservationRegistry::in_memory()).await;
        let generation = generation(&state);
        let lease = reserve(&state, &generation);
        let status = get_status(State(state.clone())).await.unwrap().0;
        assert_eq!(
            status.gpu_reservation.unwrap().reservation_id.as_ref(),
            Some(&lease.reservation_id)
        );
        state.current_live_session_epoch.fetch_add(1, Ordering::AcqRel);
        let status = get_status(State(state.clone())).await.unwrap().0;
        let summary = status.gpu_reservation.unwrap();
        assert_eq!(summary.allocation_mode, GpuAllocationModeSchema::SessionReserved);
        assert!(summary.reservation_id.is_none());
        assert_eq!(state.gpu_reservations.list_active().unwrap(), [lease]);
    }

    #[tokio::test]
    async fn busy_gpu_file_does_not_stall_status_or_session_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu-reservations.v1.json");
        let state = cpu_session(GpuReservationRegistry::open(&path)).await;
        let file = std::fs::File::create(dir.path().join("gpu-reservations.v1.json.lock")).unwrap();
        file.try_lock().unwrap();
        // Keep even the broken blocking-flock implementation from hanging the suite.
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            let signalled = wait.recv_timeout(Duration::from_secs(5)).is_ok();
            drop(file);
            signalled
        });
        let lookup = tokio::spawn(get_session_gpu_reservation(State(state.clone())));
        tokio::task::yield_now().await;
        let status = get_status(State(state.clone())).await.unwrap().0;
        assert!(status.gpu_reservation.is_none());
        // Missing authored scene is the legacy path and still warrants a ledger observation.
        let mut guard = state.current_live_state.write().await;
        guard.as_mut().unwrap().scene_document = None;
        drop(guard);
        let status = get_status(State(state.clone())).await.unwrap().0;
        assert!(status.gpu_reservation.is_none());
        let error = tokio::time::timeout(Duration::from_secs(2), lookup)
            .await
            .expect("reservation GET must not wait for an abandoned lock")
            .unwrap()
            .unwrap_err();
        assert!(error.message.contains("GPU reservation registry busy"), "{error}");
        let _transition = state.current_live_session_transition.try_lock().unwrap();
        let _current = state.current_live_state.try_write().unwrap();
        release.send(()).expect("lookup waited for the watchdog");
        assert!(watchdog.join().unwrap());
    }

    fn provide_gpu(state: &AppState, uuid: &str) {
        *state.test_gpu_inventory_override.lock().unwrap() =
            Some(vec![fullmag_runner::gpu_inventory::GpuInventoryDevice {
                uuid: uuid.to_string(),
                host_index: 0,
                cuda_ordinal: Some(0),
                name: "test GPU".into(),
                pci_bus_id: "0000:01:00.0".into(),
                compute_capability: "8.6".into(),
                compute_capability_major: 8,
                compute_capability_minor: 6,
                memory_total_bytes: 4096,
                memory_free_bytes: 4096,
                memory_used_bytes: 0,
                utilization_gpu_percent: 0.0,
                utilization_memory_percent: 0.0,
                temperature_c: None,
                arch_compatible: true,
                arch_compatibility_reason: None,
                policy_allowed: true,
                reservation: None,
            }]);
    }

    fn short_put(uuid: &str) -> Json<SessionGpuReservationRequest> {
        Json(
            serde_json::from_value(serde_json::json!({
                "selector": "required", "device_uuids": [uuid], "ttl_ms": 5_000,
            }))
            .unwrap(),
        )
    }

    async fn pause_same_gpu_put(
        state: &Arc<AppState>,
        old: &GpuReservationRecord,
        failure: Option<&str>,
    ) -> (Arc<tokio::sync::Notify>, tokio::task::JoinHandle<GpuRequestResult>) {
        *state.active_gpu_reservation_target.write().await =
            Some(PendingReservationTarget::from_record(old));
        provide_gpu(state, &old.gpu_uuid);
        let entered = Arc::new(tokio::sync::Notify::new());
        let resume = Arc::new(tokio::sync::Notify::new());
        *state.before_scene_commit_hook.lock().await = Some(crate::types::BeforeSceneCommitHook {
            target_session_id: old.owner_id.clone(),
            entered: entered.clone(),
            resume: resume.clone(),
            fail_with_message: failure.map(str::to_owned),
        });
        let put = tokio::spawn(put_session_gpu_reservation(
            State(state.clone()),
            short_put(&old.gpu_uuid),
        ));
        tokio::time::timeout(Duration::from_secs(3), entered.notified())
            .await
            .expect("PUT must reach the scene commit with the old lease still active");
        // The admitted commit already cloned the hook. Do not pause a later request.
        *state.before_scene_commit_hook.lock().await = None;
        (resume, put)
    }

    #[tokio::test]
    async fn gpu_put_rollback_respects_release_or_renewal_between_lookup_and_acquisition() {
        for release in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("gpu.json");
            let state = reserved_session(GpuReservationRegistry::open(&path)).await;
            let old = reserve(&state, &generation(&state));
            *state.active_gpu_reservation_target.write().await =
                Some(PendingReservationTarget::from_record(&old));
            provide_gpu(&state, &old.gpu_uuid);
            let request = short_put(&old.gpu_uuid).0;
            let resume = Arc::new(tokio::sync::Notify::new());
            resume.notify_one();
            *state.before_scene_commit_hook.lock().await = Some(crate::types::BeforeSceneCommitHook {
                target_session_id: old.owner_id.clone(),
                entered: Arc::new(tokio::sync::Notify::new()),
                resume,
                fail_with_message: Some("reject the scene after acquisition".into()),
            });

            // Force a real second writer into the gap between the two file locks.
            let peer = GpuReservationRegistry::open(&path);
            let (send, expected) = tokio::sync::oneshot::channel();
            let after_lookup = Box::new(move || {
                if release {
                    let removed = peer.release(&old.reservation_id, Some(&old.owner_id)).unwrap();
                    assert_eq!(removed, Some(old));
                    send.send(Vec::new()).unwrap();
                } else {
                    let newer = peer.renew(&old.reservation_id, &old.owner_id, Some(600_000)).unwrap();
                    assert_eq!(newer.reservation_id, old.reservation_id);
                    assert_ne!(newer, old);
                    send.send(vec![newer]).unwrap();
                }
            });
            let context = crate::capture_current_live_request_context(&state).await.unwrap();
            let (client, _waiter) = tokio::sync::oneshot::channel();
            let error = put_gpu_transaction(state.clone(), request, context, client, Some(after_lookup))
                .await
                .unwrap_err();
            assert_eq!(error.code.as_deref(), Some("simulated_scene_commit_failure"));
            let reopened = GpuReservationRegistry::open(&path);
            assert_eq!(reopened.list_active().unwrap(), expected.await.unwrap());
            assert!(reopened.pending_handoff_rollbacks().is_empty());
            assert!(state.pending_gpu_reservation_reconcile.read().await.is_none());
        }
    }

    #[tokio::test]
    async fn gpu_put_failed_scene_with_busy_registry_preserves_original_error_and_ttl() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu.json");
        let state = reserved_session(GpuReservationRegistry::open(&path)).await;
        let old = reserve(&state, &generation(&state));
        assert_eq!(
            old.expires_at_unix_ms - old.heartbeat_at_unix_ms,
            DEFAULT_SESSION_RESERVATION_TTL_MS
        );
        let before = std::fs::read(&path).unwrap();
        let failure = "injected scene write failure during same-GPU PUT";
        let (resume, put) = pause_same_gpu_put(&state, &old, Some(failure)).await;
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .open(dir.path().join("gpu.json.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let during = std::fs::read(&path).unwrap();
        resume.notify_one();
        let error = tokio::time::timeout(Duration::from_secs(3), put)
            .await
            .expect("failed scene commit must not need a GPU rollback")
            .unwrap()
            .unwrap_err();
        drop(lock);
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
        assert_eq!(error.code.as_deref(), Some("simulated_scene_commit_failure"));
        assert_eq!(error.message, failure);
        assert_eq!(during, before);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(GpuReservationRegistry::open(path).list_active().unwrap(), [old]);
        assert!(state.pending_gpu_reservation_reconcile.read().await.is_none());
        let current = state.current_live_state.read().await;
        let scene = current.as_ref().unwrap().scene_document.as_ref().unwrap();
        assert_eq!(scene.study.requested_device, "cpu");
    }

    #[tokio::test]
    async fn gpu_put_reports_pending_release_as_a_conflict_after_saving_the_scene() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu.json");
        let state = reserved_session(GpuReservationRegistry::open(&path)).await;
        let old = reserve(&state, &generation(&state));
        let (resume, put) = pause_same_gpu_put(&state, &old, None).await;
        let peer = GpuReservationRegistry::open(&path);
        peer.mark_targets_release_pending(
            old.owner_kind,
            &old.owner_id,
            vec![PendingReservationTarget::from_record(&old)],
            None,
        ).unwrap();
        let before = std::fs::read(&path).unwrap();
        resume.notify_one();
        let error = tokio::time::timeout(Duration::from_secs(5), put)
            .await.unwrap().unwrap().unwrap_err();
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
        assert_eq!(error.code.as_deref(), Some("gpu_reservation_conflict"));
        assert!(error.message.contains("GPU selection was saved to the scene"));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(peer.has_pending_owner_release(old.owner_kind, &old.owner_id));
    }

    #[tokio::test]
    async fn gpu_put_preserves_concurrent_heartbeat_and_reports_committed_scene() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu.json");
        let state = reserved_session(GpuReservationRegistry::open(&path)).await;
        let old = reserve(&state, &generation(&state));
        let (resume, put) = pause_same_gpu_put(&state, &old, None).await;
        let peer = GpuReservationRegistry::open(&path)
            .with_file_lock_timeout(Duration::from_millis(250));
        tokio::time::timeout(Duration::from_secs(2), async {
            while now_unix_ms() <= old.heartbeat_at_unix_ms {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("clock must advance by one ledger tick");
        let newer = peer
            .renew(&old.reservation_id, &old.owner_id, Some(600_000))
            .unwrap();
        assert_eq!(newer.reservation_id, old.reservation_id);
        assert!(newer.heartbeat_at_unix_ms > old.heartbeat_at_unix_ms);
        let before = std::fs::read(&path).unwrap();
        resume.notify_one();
        let error = tokio::time::timeout(Duration::from_secs(5), put)
            .await
            .expect("same-ID renewal conflict must terminate the PUT")
            .unwrap()
            .unwrap_err();
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
        assert_eq!(error.code.as_deref(), Some("gpu_reservation_conflict"));
        assert!(error.message.contains("GPU selection was saved to the scene"), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(peer.list_active().unwrap(), [newer]);
        assert!(state.pending_gpu_reservation_reconcile.read().await.is_none());
        let saved_revision = {
            let current = state.current_live_state.read().await;
            let scene = current.as_ref().unwrap().scene_document.as_ref().unwrap();
            let gpu = scene.study.compute_resources.as_ref().unwrap().gpu.as_ref().unwrap();
            assert_eq!(scene.study.requested_device, "gpu");
            assert_eq!(gpu.device_uuids, [old.gpu_uuid.clone()]);
            assert_eq!(gpu.allocation_mode, GpuAllocationModeIR::SessionReserved);
            scene.revision
        };

        // A new explicit PUT sees the new heartbeat. The scene already matches.
        let retry = put_session_gpu_reservation(State(state.clone()), short_put(&old.gpu_uuid))
            .await
            .unwrap()
            .0
            .reservation
            .unwrap();
        let current = state.current_live_state.read().await;
        let scene = current.as_ref().unwrap().scene_document.as_ref().unwrap();
        assert_eq!(scene.revision, saved_revision);
        drop(current);
        assert_eq!(retry.reservation_id, old.reservation_id);
        assert_eq!(retry.expires_at_unix_ms - retry.heartbeat_at_unix_ms, 5_000);
        let active = peer.observe_active_for_owner(old.owner_kind, &old.owner_id).unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].reservation_id, retry.reservation_id);
        assert_eq!(active[0].heartbeat_at_unix_ms, retry.heartbeat_at_unix_ms);
        assert_eq!(active[0].expires_at_unix_ms, retry.expires_at_unix_ms);
    }

    #[tokio::test]
    async fn disconnected_delete_stays_serialized_through_the_next_put_in_the_same_epoch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu.json");
        let state = reserved_session(GpuReservationRegistry::open(&path)).await;
        {
            let mut current = state.current_live_state.write().await;
            let scene = current.as_mut().unwrap().scene_document.as_mut().unwrap();
            scene.study.requested_device = "gpu".into();
        }
        let epoch = generation(&state);
        let old = reserve(&state, &epoch);
        *state.active_gpu_reservation_target.write().await =
            Some(PendingReservationTarget::from_record(&old));
        provide_gpu(&state, &old.gpu_uuid);

        // Pause inside the admitted scene transaction, then detach its HTTP
        // waiter. A second request must not overtake any of the ledger writes.
        let entered = Arc::new(tokio::sync::Notify::new());
        let resume = Arc::new(tokio::sync::Notify::new());
        *state.before_scene_commit_hook.lock().await = Some(crate::types::BeforeSceneCommitHook {
            target_session_id: old.owner_id.clone(),
            entered: entered.clone(),
            resume: resume.clone(),
            fail_with_message: None,
        });
        let delete = tokio::spawn(delete_session_gpu_reservation(State(state.clone())));
        tokio::time::timeout(Duration::from_secs(3), entered.notified()).await.unwrap();
        *state.before_scene_commit_hook.lock().await = None;
        delete.abort();
        assert!(delete.await.unwrap_err().is_cancelled());
        assert!(state.current_live_session_transition.try_lock().is_err(),
                "dropping HTTP released the transition before DELETE completed");
        let put = put_session_gpu_reservation(
            State(state.clone()),
            Json(serde_json::from_value(serde_json::json!({"selector": "any_compatible"})).unwrap()),
        );
        tokio::pin!(put);
        tokio::select! {
            biased;
            result = &mut put => panic!("PUT overtook an admitted DELETE: {result:?}"),
            _ = std::future::ready(()) => {}
        }
        resume.notify_one();
        let response = tokio::time::timeout(Duration::from_secs(5), put)
            .await.expect("PUT failed to acquire the transition").unwrap();
        let new_id = response.0.reservation.unwrap().reservation_id;
        assert_ne!(new_id, old.reservation_id);
        let peer = GpuReservationRegistry::open(path);
        assert!(state.pending_gpu_reservation_reconcile.read().await.is_none());
        assert!(!peer.has_pending_owner_release(old.owner_kind, &old.owner_id));
        let active = peer.list_active().unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].reservation_id, new_id);
        assert_eq!(active[0].owner_generation.as_deref(), Some(epoch.as_str()));
    }

    #[tokio::test]
    async fn disconnected_waiter_cannot_start_a_new_gpu_mutation_after_admission_reopens() {
        let state = cpu_session(GpuReservationRegistry::in_memory()).await;
        let held = state.current_live_session_transition.lock().await;
        let (mut client, waiter) = tokio::sync::oneshot::channel();
        drop(waiter);
        drop(held);
        assert!(gpu_transition(&state, &mut client).await.is_err());
        assert!(state.current_live_session_transition.try_lock().is_ok());
    }

    #[tokio::test]
    async fn dropped_request_still_queues_its_failed_captured_release() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu.json");
        let state = cpu_session(GpuReservationRegistry::open(&path)).await;
        let scope = generation(&state);
        let prior = reserve(&state, &scope);
        *state.pending_gpu_reservation_reconcile.write().await =
            Some(PendingGpuReservationReconcile::ReleaseAllForSession { adopted_target: None });
        state.gpu_reservations.fail_next_release_for_test();
        let lock = std::fs::File::create(dir.path().join("gpu.json.lock")).unwrap();
        lock.try_lock().unwrap();
        let transition = state.current_live_session_transition.lock().await;
        // Poll once through spawn_blocking, then disconnect before the
        // release can observe the ledger or consume its injected failure.
        {
            let request = reconcile_pending_gpu_reservation_under_transition_lock(
                &state, "test-session", &scope, &transition, None,
            );
            tokio::pin!(request);
            tokio::select! {
                biased;
                result = &mut request => panic!("release ran under a foreign lock: {result:?}"),
                _ = std::future::ready(()) => {}
            }
        }
        drop(transition);
        drop(lock);
        let peer = GpuReservationRegistry::open(path);
        tokio::time::timeout(Duration::from_secs(3), async {
            while !peer.has_pending_owner_release(prior.owner_kind, &prior.owner_id) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("disconnection lost the durable release");
        assert_eq!(peer.reconcile_pending_releases().unwrap(), 1);
        assert!(peer.list_active().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_busy_gpu_registry_does_not_block_or_retire_a_live_session_on_delete() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu-reservations.v1.json");
        let state = cpu_session(GpuReservationRegistry::open(&path)).await;
        let epoch = state.current_live_session_epoch.load(Ordering::Acquire);
        let generation = format!("{}:{epoch}", state.request_scope_instance_id);
        let reservation = reserve(&state, &generation);
        let before = std::fs::read(&path).unwrap();
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.path().join("gpu-reservations.v1.json.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            let signalled = wait.recv_timeout(Duration::from_secs(5)).is_ok();
            drop(lock);
            signalled
        });

        let delete = |id: &str| {
            crate::router_v2::handlers::sessions::create::delete_session(
                State(state.clone()),
                axum::extract::Path(id.to_owned()),
                axum::extract::Query(Default::default()),
            )
        };
        for id in ["missing-session", "test-session"] {
            let error = tokio::time::timeout(Duration::from_secs(2), delete(id))
                .await
                .expect("session teardown waited on an abandoned GPU lock")
                .unwrap_err();
            assert!(error.message.contains("GPU reservation registry busy"), "{error}");
            assert!(state.session_registry_transition.try_lock().is_ok());
            assert!(state.current_live_session_transition.try_lock().is_ok());
            assert!(state.current_live_state.try_read().unwrap().is_some());
            assert_eq!(state.current_live_session_epoch.load(Ordering::Acquire), epoch);
            assert_eq!(std::fs::read(&path).unwrap(), before);
        }
        release.send(()).expect("DELETE waited for the watchdog");
        assert!(watchdog.join().unwrap());
        assert_eq!(state.gpu_reservations.list_active().unwrap(), [reservation]);
        assert_eq!(delete("test-session").await.unwrap(), axum::http::StatusCode::NO_CONTENT);
        assert!(state.gpu_reservations.list_active().unwrap().is_empty());
        assert!(state.current_live_state.read().await.is_none());
    }

    #[tokio::test]
    async fn gpu_delete_busy_before_capture_preserves_the_reserved_scene() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu.json");
        let state = reserved_session(GpuReservationRegistry::open(&path)).await;
        let old = reserve(&state, &generation(&state));
        let target = PendingReservationTarget::from_record(&old);
        *state.active_gpu_reservation_target.write().await = Some(target.clone());
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .open(dir.path().join("gpu.json.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            delete_session_gpu_reservation(State(state.clone())),
        )
        .await
        .expect("DELETE must bound the wait for the ledger")
        .unwrap_err();
        drop(lock);
        assert!(error.message.contains("registry busy"), "{error}");
        let current = state.current_live_state.read().await;
        let scene = current.as_ref().unwrap().scene_document.as_ref().unwrap();
        let gpu = scene
            .study
            .compute_resources
            .as_ref()
            .unwrap()
            .gpu
            .as_ref()
            .unwrap();
        assert_eq!(gpu.allocation_mode, GpuAllocationModeIR::SessionReserved);
        assert!(state.pending_gpu_reservation_reconcile.read().await.is_none());
        assert_eq!(*state.active_gpu_reservation_target.read().await, Some(target));
        assert_eq!(GpuReservationRegistry::open(path).list_active().unwrap(), [old]);
    }

    #[tokio::test]
    async fn gpu_delete_busy_after_capture_replays_exact_targets_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu.json");
        let state = reserved_session(GpuReservationRegistry::open(&path)).await;
        {
            let mut current = state.current_live_state.write().await;
            let scene = current.as_mut().unwrap().scene_document.as_mut().unwrap();
            scene.study.requested_device = "gpu".into();
        }
        let old = legacy_lease(&state);
        let target = PendingReservationTarget::from_record(&old);
        *state.active_gpu_reservation_target.write().await = Some(target.clone());
        let newer = state
            .gpu_reservations
            .reserve(GpuReservationRequest {
                gpu_uuid: "GPU-29800bbf-865d-2464-c143-8caef386f74a".into(),
                api_instance_id: Some("new-api".into()),
                replace_owner_reservations: false,
                ..request(&state, "new-api:1")
            })
            .unwrap();

        // Take the lock only after capture. DELETE cannot keep the ledger
        // locked through scene validation, nor can it rely on a preflight alone.
        let entered = Arc::new(tokio::sync::Notify::new());
        let resume = Arc::new(tokio::sync::Notify::new());
        *state.before_scene_commit_hook.lock().await = Some(crate::types::BeforeSceneCommitHook {
            target_session_id: old.owner_id.clone(),
            entered: entered.clone(),
            resume: resume.clone(),
            fail_with_message: None,
        });
        let delete = tokio::spawn(delete_session_gpu_reservation(State(state.clone())));
        tokio::time::timeout(Duration::from_secs(2), entered.notified()).await.unwrap();
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .open(dir.path().join("gpu.json.lock"))
            .unwrap();
        lock.try_lock().unwrap();
        resume.notify_one();
        let error = tokio::time::timeout(Duration::from_secs(3), delete)
            .await
            .expect("DELETE must not wait for an abandoned GPU lock")
            .unwrap()
            .unwrap_err();
        drop(lock);
        assert!(error.message.contains("registry busy"), "{error}");
        assert!(!error.message.contains("not_durable"), "{error}");
        let current = state.current_live_state.read().await;
        let scene = current.as_ref().unwrap().scene_document.as_ref().unwrap();
        let gpu = scene
            .study
            .compute_resources
            .as_ref()
            .unwrap()
            .gpu
            .as_ref()
            .unwrap();
        assert_eq!(gpu.allocation_mode, GpuAllocationModeIR::OnCompute);
        drop(current);
        drop(state);

        let reopened = GpuReservationRegistry::open(&path);
        let pending = reopened
            .try_pending_owner_release(old.owner_kind, &old.owner_id)
            .unwrap()
            .unwrap();
        assert_eq!(pending.targets, [target]);
        // A failed replay must not consume the durable marker.
        reopened.fail_next_release_for_test();
        assert!(reopened.reconcile_pending_releases().is_err());
        drop(reopened);
        let retry = GpuReservationRegistry::open(&path);
        assert_eq!(retry.reconcile_pending_releases().unwrap(), 1);
        assert_eq!(retry.list_active().unwrap(), [newer]);
        assert!(!retry.has_pending_owner_release(old.owner_kind, &old.owner_id));
        assert_eq!(GpuReservationRegistry::open(path).reconcile_pending_releases().unwrap(), 0);
    }

    #[tokio::test]
    async fn gpu_delete_late_marker_cannot_remove_a_renewed_or_replaced_lease() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu.json");
        let state = reserved_session(GpuReservationRegistry::open(&path)).await;
        let scope = generation(&state);
        let registry = &state.gpu_reservations;
        let old = reserve(&state, &scope);
        let capture = || {
            registry
                .capture_session_release(
                    &old.owner_id,
                    OwnerReleaseScope::from_scope_epoch(&scope),
                    None,
                )
                .unwrap()
                .unwrap()
        };
        let first = capture();
        let second = capture();
        // Another PUT can renew the same reservation ID before the failing
        // DELETE has time to publish its out-of-band marker.
        let renewed = registry
            .reserve(GpuReservationRequest {
                ttl_ms: Some(60_000),
                ..request(&state, &scope)
            })
            .unwrap();
        assert_eq!(renewed.reservation_id, old.reservation_id);
        assert_ne!(renewed.expires_at_unix_ms, old.expires_at_unix_ms);
        let journal = dir.path().join("gpu.json.session-releases-v1");
        first.persist().unwrap();
        let reopened = GpuReservationRegistry::open(&path);
        assert_eq!(reopened.list_active().unwrap(), [renewed.clone()]);
        assert_eq!(std::fs::read_dir(&journal).unwrap().count(), 1);
        assert_eq!(reopened.reconcile_pending_releases().unwrap(), 0);
        assert_eq!(std::fs::read_dir(&journal).unwrap().count(), 0);
        assert_eq!(reopened.list_active().unwrap(), [renewed.clone()]);

        let replacement = registry
            .reserve_with_scoped_owner_handoff_detailed(
                GpuReservationRequest {
                    api_instance_id: Some("new-api".into()),
                    ..request(&state, "new-api:1")
                },
                None,
                Some(&PendingReservationTarget::from_record(&renewed)),
            )
            .unwrap()
            .record;
        assert_ne!(replacement.reservation_id, old.reservation_id);
        second.persist().unwrap();
        assert_eq!(reopened.reconcile_pending_releases().unwrap(), 0);
        assert_eq!(std::fs::read_dir(&journal).unwrap().count(), 0);
        assert_eq!(reopened.list_active().unwrap(), [replacement]);
    }

    #[tokio::test]
    async fn renewal_cannot_confirm_a_deleted_or_replaced_session_lease() {
        let state = cpu_session(GpuReservationRegistry::in_memory()).await;
        let first = reserve(&state, "api:1");
        state
            .gpu_reservations
            .release(&first.reservation_id, Some(&first.owner_id))
            .unwrap();
        let replacement = reserve(&state, "api:2");
        assert!(renew_observed_session_lease(&state, first).await.unwrap().is_none());
        assert_eq!(state.gpu_reservations.list_active().unwrap(), [replacement.clone()]);
        let mut stale = replacement.clone();
        stale.owner_generation = Some("api:1".into());
        assert!(renew_observed_session_lease(&state, stale).await.unwrap().is_none());
        assert_eq!(state.gpu_reservations.list_active().unwrap(), [replacement.clone()]);
        state
            .gpu_reservations
            .mark_targets_release_pending(
                replacement.owner_kind,
                &replacement.owner_id,
                vec![PendingReservationTarget::from_record(&replacement)],
                None,
            )
            .unwrap();
        assert!(renew_observed_session_lease(&state, replacement.clone()).await.unwrap().is_none());
        assert_eq!(state.gpu_reservations.list_active().unwrap(), [replacement]);
    }

    #[tokio::test]
    async fn scene_cleanup_targets_only_the_observed_lease_and_retries_failed_releases() {
        let state = cpu_session(GpuReservationRegistry::in_memory()).await;
        let generation = generation(&state);
        let first = reserve(&state, &generation);
        state
            .gpu_reservations
            .release(&first.reservation_id, Some(&first.owner_id))
            .unwrap();
        let replacement = reserve(&state, &generation);
        assert_ne!(replacement.reservation_id, first.reservation_id);
        release_observed_session_leases(
            &state,
            &first.owner_id,
            vec![PendingReservationTarget::from_record(&first)],
            None,
        )
        .await
        .unwrap();
        assert_eq!(state.gpu_reservations.list_active().unwrap(), [replacement.clone()]);

        state.gpu_reservations.fail_next_release_for_test();
        assert!(get_session_gpu_reservation(State(state.clone())).await.is_err());
        let marker = state
            .gpu_reservations
            .pending_owner_release(replacement.owner_kind, &replacement.owner_id)
            .unwrap();
        assert_eq!(marker.targets, [PendingReservationTarget::from_record(&replacement)]);
        let response = get_session_gpu_reservation(State(state.clone())).await.unwrap().0;
        assert!(response.reservation.is_none());
        assert!(state.gpu_reservations.list_active().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn inaccessible_parent_is_not_an_empty_gpu_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, b"preserve").unwrap();
        let state = cpu_session(GpuReservationRegistry::open(file.join("subdir/gpu.json"))).await;
        let registry = &state.gpu_reservations;
        assert!(registry.list_active().is_err());
        assert!(registry.capture_session_release(
            "test-session", OwnerReleaseScope::from_scope_epoch("api:1"), None,
        ).is_err());
        let inventory = discover_platform_gpu_inventory(&state).await.unwrap();
        assert_eq!(inventory.status, "unavailable");
        assert!(inventory.devices.is_empty());
        assert_eq!(std::fs::read(file).unwrap(), b"preserve");
    }

    #[tokio::test]
    async fn unreadable_ledger_neither_confirms_a_lease_nor_advertises_free_gpus() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu-reservations.v1.json");
        let state = cpu_session(GpuReservationRegistry::open(&path)).await;
        let observed = reserve(&state, "api:1");
        provide_gpu(&state, &observed.gpu_uuid);
        for invalid in [b"{".as_slice(), b"", b"  \n"] {
            std::fs::write(&path, invalid).unwrap();
            assert!(renew_observed_session_lease(&state, observed.clone()).await.is_err());
            assert!(get_session_gpu_reservation(State(state.clone())).await.is_err());
            let inventory = discover_platform_gpu_inventory(&state).await.unwrap();
            assert_eq!(inventory.status, "unavailable");
            assert!(inventory.devices.is_empty());
            assert!(inventory.reason.unwrap().contains("reservation"));
            assert!(state.gpu_reservations.list_active().is_err());
            assert_eq!(std::fs::read(&path).unwrap(), invalid);
        }
    }
}
