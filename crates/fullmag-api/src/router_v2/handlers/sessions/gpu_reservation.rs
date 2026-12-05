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
        normalize_gpu_uuid, GpuReservationError, GpuReservationHandoffOutcome,
        GpuReservationOwnerKind, GpuReservationRecord, GpuReservationRequest, OwnerReleaseScope,
        PendingReservationTarget, ReleaseByOwnerAttemptError, DEFAULT_SESSION_RESERVATION_TTL_MS,
    },
    gpu_selector::{select_gpu, GpuSelectionRequest},
};

use crate::{
    current_live_realtime_state_from_snapshot, error::ApiError,
    publish_current_live_realtime_batch_changed,
    router_v2::handlers::platform::gpus::discover_platform_gpu_inventory,
    schemas::gpu::{
        GpuAllocationModeSchema, GpuReservationResource, SessionGpuReservationRequest,
        SessionGpuReservationResource, SessionGpuReservationSummary,
    },
    types::{AppState, PendingGpuReservationReconcile},
};

fn build_validated_selection_request(
    session_id: &str,
    session_name: &str,
    req: &SessionGpuReservationRequest,
    replacing_session_id: Option<&str>,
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
        transferable_owner_id: replacing_session_id.map(str::to_string),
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

pub(crate) fn session_gpu_reservation_summary(
    state: &AppState,
    session_id: &str,
    scene: Option<&fullmag_authoring::SceneDocument>,
) -> Option<SessionGpuReservationSummary> {
    let authored_gpu = scene
        .and_then(|doc| doc.study.compute_resources.as_ref())
        .and_then(|res| res.gpu.as_ref());
    let scene_is_explicitly_not_reserved = scene.is_some()
        && authored_gpu.is_none_or(|gpu| gpu.allocation_mode != GpuAllocationModeIR::SessionReserved);

    let pending = state
        .pending_gpu_reservation_reconcile
        .try_read()
        .ok()
        .and_then(|guard| guard.clone());
    let durable_pending = if pending.is_none() {
        state
            .gpu_reservations
            .pending_owner_release(GpuReservationOwnerKind::Session, session_id)
    } else {
        None
    };
    let active = if scene_is_explicitly_not_reserved
        || matches!(
            pending,
            Some(PendingGpuReservationReconcile::ReleaseAllForSession)
        )
    {
        None
    } else {
        let records: Vec<GpuReservationRecord> = state
            .gpu_reservations
            .list_active_for_owner(GpuReservationOwnerKind::Session, session_id)
            .ok()
            .unwrap_or_default()
            .into_iter()
            .filter(|r| {
                durable_pending.as_ref().is_none_or(|p| {
                    if !p.reservation_ids.is_empty() {
                        !p.reservation_ids.iter().any(|id| id == &r.reservation_id)
                    } else {
                        p.keep_reservation_id.as_deref() == Some(r.reservation_id.as_str())
                    }
                })
            })
            .collect();
        match (pending, durable_pending) {
            (
                Some(PendingGpuReservationReconcile::ReleaseSuperseded {
                    ref keep_reservation_id,
                    ..
                }),
                _,
            ) => records
                .into_iter()
                .find(|r| r.reservation_id == *keep_reservation_id),
            (
                _,
                Some(fullmag_runner::gpu_reservations::PendingOwnerRelease {
                    keep_reservation_id: Some(ref keep_id),
                    ..
                }),
            ) => records.into_iter().find(|r| r.reservation_id == *keep_id),
            _ => match authored_gpu
                .filter(|gpu| gpu.allocation_mode == GpuAllocationModeIR::SessionReserved)
            {
                Some(gpu) => {
                    let eligible = filter_eligible_reservations_for_scene_gpu(records, gpu);
                    select_newest_reservation(&eligible).cloned()
                }
                None => select_newest_reservation(&records).cloned(),
            },
        }
    };
    if let Some(record) = active {
        return Some(SessionGpuReservationSummary {
            allocation_mode: GpuAllocationModeSchema::SessionReserved,
            reservation_id: Some(record.reservation_id),
            gpu_uuid: Some(record.gpu_uuid),
            gpu_name: Some(record.gpu_name),
            gpu_ordinal_hint: record.gpu_ordinal_hint,
            expires_at_unix_ms: Some(record.expires_at_unix_ms),
        });
    }
    let authored_mode = scene
        .and_then(|doc| doc.study.compute_resources.as_ref())
        .and_then(|res| res.gpu.as_ref())
        .map(|gpu| gpu.allocation_mode);
    authored_mode.map(|mode| SessionGpuReservationSummary {
        allocation_mode: mode.into(),
        reservation_id: None,
        gpu_uuid: None,
        gpu_name: None,
        gpu_ordinal_hint: None,
        expires_at_unix_ms: None,
    })
}

/// Atomically select and reserve a compatible physical GPU for a session,
/// optionally performing an atomic handoff from `replacing_session_id`.
/// Used by `POST /v2/sessions` (`allocation_mode = session_reserved`).
pub(crate) async fn acquire_session_gpu_reservation_with_handoff(
    state: &AppState,
    session_id: &str,
    session_name: &str,
    req: &SessionGpuReservationRequest,
    replacing_session_id: Option<&str>,
    owner_generation: Option<String>,
) -> Result<(GpuReservationHandoffOutcome, String), ApiError> {
    let (selector, selection_request, owner_label) =
        build_validated_selection_request(session_id, session_name, req, replacing_session_id)?;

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
        let registry = state.gpu_reservations.clone();
        let replaced_owner = replacing_session_id.map(str::to_string);
        let acquired = tokio::task::spawn_blocking(move || {
            registry.reserve_with_owner_handoff_detailed(
                acquire_req,
                replaced_owner
                    .as_deref()
                    .map(|old_id| (GpuReservationOwnerKind::Session, old_id)),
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

async fn reconcile_pending_gpu_reservation_under_transition_lock(
    state: &AppState,
    session_id: &str,
    _session_transition: &tokio::sync::MutexGuard<'_, ()>,
) -> Result<Option<Vec<GpuReservationRecord>>, ApiError> {
    let pending = state.pending_gpu_reservation_reconcile.read().await.clone();
    let Some(intent) = pending else {
        if state
            .gpu_reservations
            .has_pending_owner_release(GpuReservationOwnerKind::Session, session_id)
        {
            let registry = state.gpu_reservations.clone();
            let owner_id = session_id.to_string();
            let reconciled = tokio::task::spawn_blocking(
                move || -> Result<Vec<GpuReservationRecord>, GpuReservationError> {
                    let _ = registry.reconcile_pending_releases()?;
                    registry.list_active_for_owner(GpuReservationOwnerKind::Session, &owner_id)
                },
            )
            .await
            .map_err(|err| {
                ApiError::internal(format!("GPU reservation reconciliation task failed: {err}"))
            })?
            .map_err(|err| ApiError::internal(err.to_string()))?;
            return Ok(Some(reconciled));
        }
        return Ok(None);
    };
    let registry = state.gpu_reservations.clone();
    let owner_id = session_id.to_string();
    let intent_for_task = intent.clone();
    let task_result = tokio::task::spawn_blocking(
        move || -> Result<Vec<GpuReservationRecord>, ReleaseByOwnerAttemptError> {
            match intent_for_task {
                PendingGpuReservationReconcile::ReleaseSuperseded {
                    release_reservation_id,
                    keep_reservation_id,
                } => {
                    registry.release_by_owner_capturing_targets(
                        GpuReservationOwnerKind::Session,
                        &owner_id,
                        Some(&keep_reservation_id),
                        OwnerReleaseScope::default(),
                    )?;
                    let verified = registry
                        .list_active_for_owner(GpuReservationOwnerKind::Session, &owner_id)
                        .map_err(|error| ReleaseByOwnerAttemptError {
                            error,
                            captured_targets: Vec::new(),
                            targets_captured: false,
                        })?;
                    if verified
                        .iter()
                        .any(|r| r.reservation_id != keep_reservation_id)
                    {
                        let remaining_targets = verified
                            .iter()
                            .filter(|r| r.reservation_id != keep_reservation_id)
                            .map(PendingReservationTarget::from_record)
                            .collect();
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
                PendingGpuReservationReconcile::ReleaseAllForSession => {
                    registry.release_by_owner_capturing_targets(
                        GpuReservationOwnerKind::Session,
                        &owner_id,
                        None,
                        OwnerReleaseScope::default(),
                    )?;
                    let verified = registry
                        .list_active_for_owner(GpuReservationOwnerKind::Session, &owner_id)
                        .map_err(|error| ReleaseByOwnerAttemptError {
                            error,
                            captured_targets: Vec::new(),
                            targets_captured: false,
                        })?;
                    if !verified.is_empty() {
                        let remaining_targets = verified
                            .iter()
                            .map(PendingReservationTarget::from_record)
                            .collect();
                        return Err(ReleaseByOwnerAttemptError {
                            error: GpuReservationError::Storage(format!(
                                "session '{owner_id}' still holds {} active GPU reservation(s) after release",
                                verified.len()
                            )),
                            captured_targets: remaining_targets,
                            targets_captured: true,
                        });
                    }
                    Ok(verified)
                }
            }
        },
    )
    .await;

    let final_active = match task_result {
        Ok(Ok(verified)) => verified,
        Ok(Err(attempt_err)) => {
            let keep_id = match &intent {
                PendingGpuReservationReconcile::ReleaseSuperseded {
                    keep_reservation_id,
                    ..
                } => Some(keep_reservation_id.clone()),
                PendingGpuReservationReconcile::ReleaseAllForSession => None,
            };
            if attempt_err.targets_captured && !attempt_err.captured_targets.is_empty() {
                // Only mark exact targets captured inside the FIRST locked release
                // transaction — never re-scan `owner_id` on failure.
                let _ = state.gpu_reservations.mark_targets_release_pending(
                    GpuReservationOwnerKind::Session,
                    session_id,
                    attempt_err.captured_targets,
                    keep_id,
                );
            }
            return Err(ApiError::internal(attempt_err.error.to_string()));
        }
        Err(join_err) => {
            return Err(ApiError::internal(format!(
                "GPU reservation reconciliation task failed: {join_err}"
            )));
        }
    };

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
    let expected_context_id = state.bound_session.context_id;
    let session_id = request_context.session_id.clone();

    // Serialize GET with PUT/DELETE under `current_live_session_transition` so
    // pending post-commit reconciliation (including 1-lease `ReleaseAllForSession`),
    // persisted scene-vs-registry reconciliation after restart, and lease
    // lookup/renewal can never interleave with a racing PUT or DELETE.
    let session_transition = state.current_live_session_transition.lock().await;
    ensure_bound_context_is_active(&state, &session_id, expected_context_id)?;
    crate::validate_current_live_request_context(&state, &request_context).await?;

    let mut active_list = match reconcile_pending_gpu_reservation_under_transition_lock(
        &state,
        &session_id,
        &session_transition,
    )
    .await?
    {
        Some(reconciled) => reconciled,
        None => {
            let registry = state.gpu_reservations.clone();
            let owner_id = session_id.clone();
            tokio::task::spawn_blocking(move || {
                registry.list_active_for_owner(GpuReservationOwnerKind::Session, &owner_id)
            })
            .await
            .map_err(|err| ApiError::internal(format!("GPU reservation lookup failed: {err}")))?
            .map_err(|err: GpuReservationError| ApiError::internal(err.to_string()))?
        }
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
        if let Some(authored_gpu_opt) = scene_gpu {
            match authored_gpu_opt {
                Some(ref gpu) if gpu.allocation_mode == GpuAllocationModeIR::SessionReserved => {
                    let eligible =
                        filter_eligible_reservations_for_scene_gpu(active_list.clone(), gpu);
                    let keep = select_newest_reservation(&eligible).cloned();
                    let reconcile_intent = match keep {
                        None => Some(PendingGpuReservationReconcile::ReleaseAllForSession),
                        Some(keep_rec) => active_list
                            .iter()
                            .find(|r| r.reservation_id != keep_rec.reservation_id)
                            .map(|stray| PendingGpuReservationReconcile::ReleaseSuperseded {
                                release_reservation_id: stray.reservation_id.clone(),
                                keep_reservation_id: keep_rec.reservation_id,
                            }),
                    };
                    if let Some(intent) = reconcile_intent {
                        *state.pending_gpu_reservation_reconcile.write().await = Some(intent);
                        active_list = reconcile_pending_gpu_reservation_under_transition_lock(
                            &state,
                            &session_id,
                            &session_transition,
                        )
                        .await?
                        .unwrap_or_default();
                    }
                }
                _ => {
                    // Scene is persisted as OnCompute (not SessionReserved):
                    // release stale registry leases instead of renewing them!
                    *state.pending_gpu_reservation_reconcile.write().await =
                        Some(PendingGpuReservationReconcile::ReleaseAllForSession);
                    active_list = reconcile_pending_gpu_reservation_under_transition_lock(
                        &state,
                        &session_id,
                        &session_transition,
                    )
                    .await?
                    .unwrap_or_default();
                }
            }
        }
    }

    if active_list.len() > 1 {
        return Err(ApiError::internal(format!(
            "session '{session_id}' holds {} concurrent GPU reservations",
            active_list.len()
        )));
    }

    let active = if let Some(record) = active_list.into_iter().next() {
        let registry = state.gpu_reservations.clone();
        let owner_id = session_id.clone();
        let res_id = record.reservation_id.clone();
        tokio::task::spawn_blocking(move || match registry.renew(&res_id, &owner_id, None) {
            Ok(renewed) => renewed,
            Err(_) => record,
        })
        .await
        .map_err(|err| ApiError::internal(format!("GPU reservation renew failed: {err}")))
        .map(Some)?
    } else {
        None
    };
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

    let (selector, selection_request, owner_label) =
        build_validated_selection_request(&session_id, &session_name, &req, None)?;

    // Finish any pending post-commit GPU release BEFORE inventory discovery so
    // `select_gpu` sees the exact reconciled lease state and retries are idempotent.
    if state.pending_gpu_reservation_reconcile.read().await.is_some()
        || state
            .gpu_reservations
            .has_pending_owner_release(GpuReservationOwnerKind::Session, &session_id)
    {
        let session_transition = state.current_live_session_transition.lock().await;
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
            &session_transition,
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

        let session_transition = state.current_live_session_transition.lock().await;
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
            &session_transition,
        )
        .await?;

        let acquire_req = GpuReservationRequest {
            gpu_uuid: decision.selected.uuid.clone(),
            gpu_name: decision.selected.name.clone(),
            gpu_ordinal_hint: decision.selected.cuda_ordinal,
            owner_kind: GpuReservationOwnerKind::Session,
            owner_id: session_id.clone(),
            owner_label: owner_label.clone(),
            api_instance_id: Some(state.request_scope_instance_id.clone()),
            owner_generation: Some(format!(
                "{}:{expected_epoch}",
                state.request_scope_instance_id
            )),
            ttl_ms: Some(req.ttl_ms.unwrap_or(DEFAULT_SESSION_RESERVATION_TTL_MS)),
            // Keep any previous lease alive until the scene commit succeeds so no
            // other session can steal the previous GPU before rollback completes.
            replace_owner_reservations: false,
        };
        let registry = state.gpu_reservations.clone();
        let owner_for_lookup = session_id.clone();
        let (previous_records, acquired) = tokio::task::spawn_blocking(move || {
            let prev =
                registry.list_active_for_owner(GpuReservationOwnerKind::Session, &owner_for_lookup);
            match prev {
                Ok(prev_list) => {
                    let res = registry.reserve(acquire_req);
                    Ok((prev_list, res))
                }
                Err(err) => Err(err),
            }
        })
        .await
        .map_err(|err| ApiError::internal(format!("GPU reservation task failed: {err}")))?
        .map_err(map_reservation_error)?;

        let record = match acquired {
            Ok(record) => record,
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

        let previous_record = previous_records
            .iter()
            .find(|r| r.gpu_uuid == record.gpu_uuid)
            .or_else(|| {
                previous_records
                    .iter()
                    .find(|r| r.reservation_id != record.reservation_id)
            })
            .or_else(|| previous_records.first())
            .cloned();

        // Sync the authored SceneDocument study.compute_resources.gpu while still
        // holding `session_transition` and keeping `previous_record` leased.
        // Never swallow commit errors: release ONLY the newly acquired lease (or
        // restore exact in-place timestamps) if scene commit fails.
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
                if let Err(commit_err) =
                    crate::commit_current_live_scene_document_for_context_under_transition_lock(
                        &state,
                        &request_context,
                        scene,
                        &session_transition,
                    )
                    .await
                {
                    let rollback_registry = state.gpu_reservations.clone();
                    let rollback_owner = session_id.clone();
                    let rollback_res_id = record.reservation_id.clone();
                    let rollback_gpu_uuid = record.gpu_uuid.clone();
                    let previous_for_rollback = previous_record.clone();
                    let rollback_result = tokio::task::spawn_blocking(move || match previous_for_rollback {
                        Some(prev)
                            if prev.reservation_id != rollback_res_id
                                && prev.gpu_uuid == rollback_gpu_uuid =>
                        {
                            // Same GPU was replaced with a freshly minted reservation_id
                            // (e.g. different `api_instance_id` or `owner_generation`), so
                            // `prev` was already removed from the ledger; atomically remove
                            // the newly minted lease AND restore exact `prev` in one lock!
                            rollback_registry.rollback_owner_handoff(
                                &rollback_res_id,
                                &rollback_owner,
                                vec![prev],
                            )
                        }
                        Some(prev) if prev.reservation_id != rollback_res_id => {
                            // Different GPU: old lease stayed alive (`replace_owner_reservations: false`);
                            // release ONLY the newly acquired GPU.
                            rollback_registry
                                .release(&rollback_res_id, Some(&rollback_owner))
                                .map(|_| ())
                        }
                        Some(prev) => {
                            // Same GPU was renewed in place while still owned by this session;
                            // restore its exact prior timestamps/label without dropping ownership.
                            rollback_registry.restore_record(prev, None)
                        }
                        None => rollback_registry
                            .release(&rollback_res_id, Some(&rollback_owner))
                            .map(|_| ()),
                    })
                    .await;
                    let rollback_failed = match rollback_result {
                        Ok(Ok(())) => false,
                        Ok(Err(_)) | Err(_) => true,
                    };
                    if rollback_failed {
                        match previous_record {
                            Some(prev)
                                if prev.reservation_id != record.reservation_id
                                    && prev.gpu_uuid != record.gpu_uuid =>
                            {
                                let _ = state.gpu_reservations.mark_targets_release_pending(
                                    GpuReservationOwnerKind::Session,
                                    &session_id,
                                    vec![PendingReservationTarget::from_record(&record)],
                                    Some(prev.reservation_id.clone()),
                                );
                                *state.pending_gpu_reservation_reconcile.write().await = Some(
                                    PendingGpuReservationReconcile::ReleaseSuperseded {
                                        release_reservation_id: record.reservation_id.clone(),
                                        keep_reservation_id: prev.reservation_id,
                                    },
                                );
                            }
                            None => {
                                let _ = state.gpu_reservations.mark_targets_release_pending(
                                    GpuReservationOwnerKind::Session,
                                    &session_id,
                                    vec![PendingReservationTarget::from_record(&record)],
                                    None,
                                );
                                *state.pending_gpu_reservation_reconcile.write().await =
                                    Some(PendingGpuReservationReconcile::ReleaseAllForSession);
                            }
                            _ => {}
                        }
                    }
                    return Err(commit_err);
                }
                scene_committed = true;
            }
        }

        // Scene commit succeeded (or already matched / no SceneDocument exists):
        // NOW durably record and release any prior lease on a different GPU that was
        // held across the commit boundary, propagating EVERY error so we NEVER
        // return 200 OK while holding 2 GPUs.
        if let Some(prev) = previous_record
            .as_ref()
            .filter(|prev| prev.reservation_id != record.reservation_id)
        {
            *state.pending_gpu_reservation_reconcile.write().await = Some(
                PendingGpuReservationReconcile::ReleaseSuperseded {
                    release_reservation_id: prev.reservation_id.clone(),
                    keep_reservation_id: record.reservation_id.clone(),
                },
            );
            let verified = reconcile_pending_gpu_reservation_under_transition_lock(
                &state,
                &session_id,
                &session_transition,
            )
            .await?
            .unwrap_or_default();
            if verified.len() != 1 || verified[0].reservation_id != record.reservation_id {
                return Err(ApiError::internal(format!(
                    "GPU reservation state for session '{session_id}' is inconsistent after superseding '{}'",
                    prev.reservation_id
                )));
            }
        } else {
            let verify_registry = state.gpu_reservations.clone();
            let verify_owner = session_id.clone();
            let verified = tokio::task::spawn_blocking(move || {
                verify_registry.list_active_for_owner(GpuReservationOwnerKind::Session, &verify_owner)
            })
            .await
            .map_err(|err| ApiError::internal(format!("GPU reservation verification task failed: {err}")))?
            .map_err(|err| ApiError::internal(err.to_string()))?;
            if verified.len() != 1 || verified[0].reservation_id != record.reservation_id {
                return Err(ApiError::internal(format!(
                    "GPU reservation state for session '{session_id}' does not match committed reservation '{}'",
                    record.reservation_id
                )));
            }
        }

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

    let session_transition = state.current_live_session_transition.lock().await;
    if state.current_live_session_epoch.load(Ordering::Acquire) != expected_epoch {
        return Err(ApiError::conflict_with_code(
            "request_context_stale",
            "live session epoch changed while releasing GPU reservation",
        ));
    }
    ensure_bound_context_is_active(&state, &session_id, expected_context_id)?;
    crate::validate_current_live_request_context(&state, &request_context).await?;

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
    // record pending release intent and release all leases for this session.
    // If release fails, `ReleaseAllForSession` stays armed and we return 500 so
    // the next retry or GET finishes releasing idempotently.
    *state.pending_gpu_reservation_reconcile.write().await =
        Some(PendingGpuReservationReconcile::ReleaseAllForSession);
    let _ = reconcile_pending_gpu_reservation_under_transition_lock(
        &state,
        &session_id,
        &session_transition,
    )
    .await?;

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
