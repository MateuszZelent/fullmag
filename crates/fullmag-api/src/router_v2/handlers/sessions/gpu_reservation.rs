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
        normalize_gpu_uuid, GpuReservationError, GpuReservationOwnerKind, GpuReservationRecord,
        GpuReservationRequest, DEFAULT_SESSION_RESERVATION_TTL_MS,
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
    types::AppState,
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

pub(crate) fn session_gpu_reservation_summary(
    state: &AppState,
    session_id: &str,
    scene: Option<&fullmag_authoring::SceneDocument>,
) -> Option<SessionGpuReservationSummary> {
    let active = state
        .gpu_reservations
        .find_for_owner(GpuReservationOwnerKind::Session, session_id)
        .ok()
        .flatten();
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
) -> Result<(GpuReservationRecord, String), ApiError> {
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
            ttl_ms: Some(req.ttl_ms.unwrap_or(DEFAULT_SESSION_RESERVATION_TTL_MS)),
            replace_owner_reservations: true,
        };
        let registry = state.gpu_reservations.clone();
        let replaced_owner = replacing_session_id.map(str::to_string);
        let acquired = tokio::task::spawn_blocking(move || {
            registry.reserve_with_owner_handoff(
                acquire_req,
                replaced_owner
                    .as_deref()
                    .map(|old_id| (GpuReservationOwnerKind::Session, old_id)),
            )
        })
        .await
        .map_err(|err| ApiError::internal(format!("GPU reservation task failed: {err}")))?;

        match acquired {
            Ok(record) => return Ok((record, decision.selection_reason)),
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
    let session_id = request_context.session_id.clone();

    let registry = state.gpu_reservations.clone();
    let owner_id = session_id.clone();
    let active = tokio::task::spawn_blocking(move || {
        let found = registry.find_for_owner(GpuReservationOwnerKind::Session, &owner_id)?;
        if let Some(record) = found {
            match registry.renew(&record.reservation_id, &owner_id, None) {
                Ok(renewed) => Ok(Some(renewed)),
                Err(_) => Ok(Some(record)),
            }
        } else {
            Ok(None)
        }
    })
    .await
    .map_err(|err| ApiError::internal(format!("GPU reservation lookup failed: {err}")))?
    .map_err(|err: GpuReservationError| ApiError::internal(err.to_string()))?;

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

        let acquire_req = GpuReservationRequest {
            gpu_uuid: decision.selected.uuid.clone(),
            gpu_name: decision.selected.name.clone(),
            gpu_ordinal_hint: decision.selected.cuda_ordinal,
            owner_kind: GpuReservationOwnerKind::Session,
            owner_id: session_id.clone(),
            owner_label: owner_label.clone(),
            api_instance_id: Some(state.request_scope_instance_id.clone()),
            ttl_ms: Some(req.ttl_ms.unwrap_or(DEFAULT_SESSION_RESERVATION_TTL_MS)),
            // Keep any previous lease alive until the scene commit succeeds so no
            // other session can steal the previous GPU before rollback completes.
            replace_owner_reservations: false,
        };
        let registry = state.gpu_reservations.clone();
        let owner_for_lookup = session_id.clone();
        let (previous_record, acquired) = tokio::task::spawn_blocking(move || {
            let prev = registry
                .find_for_owner(GpuReservationOwnerKind::Session, &owner_for_lookup)
                .ok()
                .flatten();
            let res = registry.reserve(acquire_req);
            (prev, res)
        })
        .await
        .map_err(|err| ApiError::internal(format!("GPU reservation task failed: {err}")))?;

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

        // Sync the authored SceneDocument study.compute_resources.gpu while still
        // holding `session_transition` and keeping `previous_record` leased.
        // Never swallow commit errors: release ONLY the newly acquired lease (or
        // restore exact in-place timestamps) if scene commit fails.
        let current_scene = {
            let guard = state.current_live_state.read().await;
            guard.as_ref().and_then(|snap| snap.scene_document.clone())
        };
        let has_scene = current_scene.is_some();
        if let Some(mut scene) = current_scene {
            let mut resources = scene
                .study
                .compute_resources
                .clone()
                .unwrap_or_else(ComputeResourcesIR::default);
            let prev_gpu = resources.gpu.unwrap_or_default();
            resources.gpu = Some(GpuResourcesIR {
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
            });
            scene.study.compute_resources = Some(resources);
            if scene.study.requested_device.eq_ignore_ascii_case("cpu") {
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
                let _ = tokio::task::spawn_blocking(move || match previous_record {
                    Some(prev) if prev.reservation_id != rollback_res_id => {
                        // Old lease was never dropped; release ONLY the newly acquired GPU.
                        let _ =
                            rollback_registry.release(&rollback_res_id, Some(&rollback_owner));
                    }
                    Some(prev) => {
                        // Same GPU was renewed in place while still owned by this session;
                        // restore its exact prior timestamps/label without dropping ownership.
                        let _ = rollback_registry.restore_record(prev, None);
                    }
                    None => {
                        let _ =
                            rollback_registry.release(&rollback_res_id, Some(&rollback_owner));
                    }
                })
                .await;
                return Err(commit_err);
            }
        }

        // Scene commit succeeded (or no SceneDocument exists): NOW release any prior
        // lease on a different GPU that was held across the commit boundary.
        if let Some(prev) = previous_record {
            if prev.reservation_id != record.reservation_id {
                let release_registry = state.gpu_reservations.clone();
                let release_owner = session_id.clone();
                let prev_res_id = prev.reservation_id;
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = release_registry.release(&prev_res_id, Some(&release_owner));
                })
                .await;
            }
        }

        if !has_scene {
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
    if let Some(mut scene) = current_scene {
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
    }

    // ONLY AFTER scene commit succeeds (or when no SceneDocument exists), release
    // the session's GPU reservation.
    let registry = state.gpu_reservations.clone();
    let owner_id = session_id.clone();
    let _ = tokio::task::spawn_blocking(move || {
        registry.release_by_owner(GpuReservationOwnerKind::Session, &owner_id)
    })
    .await
    .map_err(|err| ApiError::internal(format!("GPU reservation release failed: {err}")))?
    .map_err(|err: GpuReservationError| ApiError::internal(err.to_string()))?;

    if !has_scene {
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
