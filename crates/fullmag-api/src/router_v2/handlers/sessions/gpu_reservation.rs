//! Current-session GPU reservation lifecycle endpoints (ADR 0090).
//!
//! - `GET    /v2/sessions/current/gpu-reservation`
//! - `PUT    /v2/sessions/current/gpu-reservation`
//! - `DELETE /v2/sessions/current/gpu-reservation`

use std::sync::Arc;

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

/// Atomically select and reserve a compatible physical GPU for a session.
/// Used by both `POST /v2/sessions` (`allocation_mode = session_reserved`)
/// and `PUT /v2/sessions/current/gpu-reservation`.
pub(crate) async fn acquire_session_gpu_reservation(
    state: &AppState,
    session_id: &str,
    session_name: &str,
    req: &SessionGpuReservationRequest,
) -> Result<(GpuReservationRecord, String), ApiError> {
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
        require_process_cuda_visibility: true,
    };

    let owner_label = req
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("Session '{session_name}'"));

    for attempt in 0..3 {
        let snapshot = discover_platform_gpu_inventory(state).await?;
        let decision = select_gpu(&snapshot, &selection_request).map_err(|err| {
            match err.code.as_str() {
                "gpu_reservation_conflict" => {
                    ApiError::conflict_with_code("gpu_reservation_conflict", err.message)
                }
                "no_gpus_available" => {
                    ApiError::with_status_and_code(
                        axum::http::StatusCode::SERVICE_UNAVAILABLE,
                        "no_gpus_available",
                        err.message,
                    )
                }
                _ => ApiError::with_status_and_code(
                    axum::http::StatusCode::BAD_REQUEST,
                    err.code,
                    err.message,
                ),
            }
        })?;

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
        let acquired = tokio::task::spawn_blocking(move || registry.reserve(acquire_req))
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
            Err(GpuReservationError::Conflict { gpu_uuid, held_by }) => {
                return Err(ApiError::conflict_with_code(
                    "gpu_reservation_conflict",
                    format!(
                        "GPU {gpu_uuid} is already reserved by {} '{}' ({})",
                        held_by.owner_kind.as_str(),
                        held_by.owner_label,
                        held_by.owner_id
                    ),
                ));
            }
            Err(GpuReservationError::Invalid(msg)) => return Err(ApiError::bad_request(msg)),
            Err(err) => return Err(ApiError::internal(err.to_string())),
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
        (status = 409, description = "Requested GPU is already reserved by another session or run"),
    ),
    tag = "sessions"
)]
pub async fn put_session_gpu_reservation(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SessionGpuReservationRequest>,
) -> Result<Json<SessionGpuReservationResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let (session_id, session_name) = {
        let guard = state.current_live_state.read().await;
        let snap = guard
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        (
            snap.session.session_id.clone(),
            snap.session.problem_name.clone(),
        )
    };

    let (record, selection_reason) =
        acquire_session_gpu_reservation(&state, &session_id, &session_name, &req).await?;

    // Sync the authored SceneDocument study.compute_resources.gpu to reflect
    // the reserved GPU and SessionReserved allocation mode when a scene exists.
    if let Ok(mut scene) =
        crate::get_or_load_current_live_scene_document_for_context(&state, &request_context).await
    {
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
            device_uuids: if req
                .selector
                .map(GpuSelectorIR::from)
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
        let _ = crate::commit_current_live_scene_document_for_context(
            &state,
            &request_context,
            scene,
        )
        .await;
    }

    // Publish realtime batch update so connected Control Room views refresh
    // status + GPU reservation state immediately.
    let snapshot_opt = state.current_live_state.read().await.clone();
    if let Some(snapshot) = snapshot_opt {
        let display_revision = state.current_display_selection.read().await.revision;
        let realtime_state =
            current_live_realtime_state_from_snapshot(state.as_ref(), &snapshot, display_revision)
                .await;
        let _ = publish_current_live_realtime_batch_changed(state.as_ref(), &realtime_state, false, 0)
            .await;
    }

    Ok(Json(SessionGpuReservationResource {
        session_id,
        allocation_mode: GpuAllocationModeSchema::SessionReserved,
        reservation: Some(GpuReservationResource::from(&record)),
        selection_reason: Some(selection_reason),
    }))
}

#[utoipa::path(
    delete,
    path = "/v2/sessions/current/gpu-reservation",
    responses(
        (status = 200, description = "Released current session GPU reservation and returned to on_compute mode", body = SessionGpuReservationResource),
        (status = 404, description = "No active session"),
    ),
    tag = "sessions"
)]
pub async fn delete_session_gpu_reservation(
    State(state): State<Arc<AppState>>,
) -> Result<Json<SessionGpuReservationResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let session_id = request_context.session_id.clone();

    let registry = state.gpu_reservations.clone();
    let owner_id = session_id.clone();
    let _ = tokio::task::spawn_blocking(move || {
        registry.release_by_owner(GpuReservationOwnerKind::Session, &owner_id)
    })
    .await
    .map_err(|err| ApiError::internal(format!("GPU reservation release failed: {err}")))?
    .map_err(|err: GpuReservationError| ApiError::internal(err.to_string()))?;

    if let Ok(mut scene) =
        crate::get_or_load_current_live_scene_document_for_context(&state, &request_context).await
    {
        if let Some(resources) = scene.study.compute_resources.as_mut() {
            if let Some(gpu) = resources.gpu.as_mut() {
                gpu.allocation_mode = GpuAllocationModeIR::OnCompute;
            }
        }
        let _ = crate::commit_current_live_scene_document_for_context(
            &state,
            &request_context,
            scene,
        )
        .await;
    }

    let snapshot_opt = state.current_live_state.read().await.clone();
    if let Some(snapshot) = snapshot_opt {
        let display_revision = state.current_display_selection.read().await.revision;
        let realtime_state =
            current_live_realtime_state_from_snapshot(state.as_ref(), &snapshot, display_revision)
                .await;
        let _ = publish_current_live_realtime_batch_changed(state.as_ref(), &realtime_state, false, 0)
            .await;
    }

    Ok(Json(SessionGpuReservationResource {
        session_id,
        allocation_mode: GpuAllocationModeSchema::OnCompute,
        reservation: None,
        selection_reason: Some("Session GPU reservation released; GPU will be selected at Compute time.".to_string()),
    }))
}
