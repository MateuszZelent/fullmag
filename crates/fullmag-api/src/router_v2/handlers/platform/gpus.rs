//! Platform multi-GPU inventory and stateless smart recommendation endpoints
//! (ADR 0090).
//!
//! - `GET  /v2/platform/gpus`
//! - `POST /v2/platform/gpus/recommend`

use std::sync::Arc;

use axum::{extract::State, Json};
use fullmag_runner::{
    gpu_inventory::{
        discover_host_gpus_with_reservations, GpuInventoryOptions, GpuInventorySnapshot,
    },
    gpu_reservations::GpuReservationRegistry,
    gpu_selector::{
        evaluate_gpu_candidates, select_gpu, GpuSelectionRequest,
    },
};

use crate::{
    error::ApiError,
    schemas::gpu::{
        build_platform_gpu_inventory_resource, GpuCandidateEvaluationResource,
        GpuRecommendationRequest, GpuRecommendationResource, PlatformGpuInventoryResource,
    },
    types::AppState,
};

/// Keep file contention bounded on API requests. Never change the solver's
/// registry handle or detach the session's in-memory recovery queues.
pub(crate) fn session_gpu_registry(state: &AppState) -> GpuReservationRegistry {
    state
        .gpu_reservations
        .clone()
        .with_file_lock_timeout(std::time::Duration::from_millis(250))
}

pub(crate) async fn discover_platform_gpu_inventory(
    state: &AppState,
) -> Result<GpuInventorySnapshot, ApiError> {
    let registry = session_gpu_registry(state);
    #[cfg(test)]
    let override_devices = state
        .test_gpu_inventory_override
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    tokio::task::spawn_blocking(move || {
        let active_reservations = match registry
            .reconcile_pending_releases()
            .and_then(|_| registry.list_active())
        {
            Ok(active) => active,
            Err(error) => {
                tracing::debug!(%error, "GPU reservation inventory unavailable");
                return GpuInventorySnapshot {
                    status: "unavailable".into(),
                    reason: Some("GPU reservation registry unavailable".into()),
                    sample_time_unix_ms: fullmag_runner::gpu_reservations::now_unix_ms(),
                    compiled_cuda_architectures: Vec::new(),
                    cuda_visible_devices_mask: None,
                    devices: Vec::new(),
                    active_reservations: Vec::new(),
                };
            }
        };
        #[cfg(test)]
        if let Some(mut devices) = override_devices {
            for dev in &mut devices {
                dev.reservation = active_reservations
                    .iter()
                    .find(|rec| rec.gpu_uuid == dev.uuid)
                    .cloned();
            }
            return GpuInventorySnapshot {
                status: "ok".to_string(),
                reason: None,
                sample_time_unix_ms: fullmag_runner::gpu_reservations::now_unix_ms(),
                compiled_cuda_architectures: vec!["sm_75".to_string(), "sm_86".to_string()],
                cuda_visible_devices_mask: None,
                devices,
                active_reservations,
            };
        }
        discover_host_gpus_with_reservations(active_reservations, &GpuInventoryOptions::default())
    })
    .await
    .map_err(|err| ApiError::internal(format!("GPU inventory probe task failed: {err}")))
}

#[utoipa::path(
    get,
    path = "/v2/platform/gpus",
    responses(
        (status = 200, description = "Live physical host GPU inventory, compiled CUDA compatibility, active reservations, and smart recommendation", body = PlatformGpuInventoryResource),
    ),
    tag = "platform"
)]
pub async fn get_platform_gpus(
    State(state): State<Arc<AppState>>,
) -> Result<Json<PlatformGpuInventoryResource>, ApiError> {
    let current_session_id = {
        let guard = state.current_live_state.read().await;
        guard
            .as_ref()
            .map(|snap| snap.session.session_id.clone())
    };
    let current_owner_generation = current_session_id.as_ref().map(|_| {
        let epoch = state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire);
        format!("{}:{epoch}", state.request_scope_instance_id)
    });
    let expected_prior_reservation = if current_session_id.is_some() {
        state.active_gpu_reservation_target.read().await.clone()
    } else {
        None
    };
    let snapshot = discover_platform_gpu_inventory(&state).await?;
    let request = GpuSelectionRequest {
        current_owner_id: current_session_id,
        current_owner_generation,
        expected_prior_reservation,
        ..Default::default()
    };
    let (evaluations, recommended_uuid, recommendation_reason) =
        match select_gpu(&snapshot, &request) {
            Ok(decision) => (
                decision.candidates,
                Some(decision.selected.uuid),
                Some(decision.selection_reason),
            ),
            Err(err) => {
                let evals = if err.candidates.is_empty() {
                    evaluate_gpu_candidates(&snapshot, &request)
                } else {
                    err.candidates
                };
                (evals, None, Some(err.message))
            }
        };
    Ok(Json(build_platform_gpu_inventory_resource(
        &snapshot,
        &evaluations,
        recommended_uuid,
        recommendation_reason,
    )))
}

#[utoipa::path(
    post,
    path = "/v2/platform/gpus/recommend",
    request_body = GpuRecommendationRequest,
    responses(
        (status = 200, description = "Stateless deterministic GPU placement recommendation and per-GPU eligibility breakdown", body = GpuRecommendationResource),
        (status = 400, description = "Invalid GPU recommendation request"),
    ),
    tag = "platform"
)]
pub async fn post_recommend_gpu(
    State(state): State<Arc<AppState>>,
    Json(req): Json<GpuRecommendationRequest>,
) -> Result<Json<GpuRecommendationResource>, ApiError> {
    let live_session_id = {
        let guard = state.current_live_state.read().await;
        guard
            .as_ref()
            .map(|snap| snap.session.session_id.clone())
    };
    let current_session_id = req.owner_id.clone().or_else(|| live_session_id.clone());
    let matches_live_session = current_session_id.is_some() && current_session_id == live_session_id;
    let current_owner_generation = if matches_live_session {
        let epoch = state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire);
        Some(format!("{}:{epoch}", state.request_scope_instance_id))
    } else {
        None
    };
    let expected_prior_reservation = if matches_live_session {
        state.active_gpu_reservation_target.read().await.clone()
    } else {
        None
    };

    if req.min_vram_bytes == Some(0) {
        return Err(ApiError::bad_request(
            "min_vram_bytes must be a positive integer",
        ));
    }
    let selector = req
        .selector
        .map(fullmag_ir::GpuSelectorIR::from)
        .unwrap_or(fullmag_ir::GpuSelectorIR::AnyCompatible);
    let mut normalized_uuids = Vec::with_capacity(req.device_uuids.len());
    for raw in &req.device_uuids {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let norm = fullmag_runner::gpu_reservations::normalize_gpu_uuid(trimmed)
            .ok_or_else(|| ApiError::bad_request(format!("invalid GPU UUID '{trimmed}'")))?;
        normalized_uuids.push(norm);
    }

    let snapshot = discover_platform_gpu_inventory(&state).await?;
    let selection_request = GpuSelectionRequest {
        selector,
        device_uuids: normalized_uuids,
        requested_device_index: None,
        selection_policy: req.selection_policy.unwrap_or_default().into(),
        allocation_mode: fullmag_ir::GpuAllocationModeIR::OnCompute,
        min_vram_bytes: req.min_vram_bytes,
        current_owner_id: current_session_id,
        current_owner_generation,
        expected_prior_reservation,
        transferable_owner_id: None,
        transferable_owner_generation: None,
        transferable_owner_target: None,
        require_process_cuda_visibility: true,
    };

    let response = match select_gpu(&snapshot, &selection_request) {
        Ok(decision) => GpuRecommendationResource {
            schema_version: "fullmag.gpu_recommendation.v1".to_string(),
            eligible: true,
            recommended_gpu_uuid: Some(decision.selected.uuid),
            recommended_gpu_name: Some(decision.selected.name),
            recommended_cuda_ordinal: decision.selected.cuda_ordinal,
            selection_reason: Some(decision.selection_reason),
            error_code: None,
            error_message: None,
            candidates: decision
                .candidates
                .iter()
                .map(GpuCandidateEvaluationResource::from)
                .collect(),
        },
        Err(err) => GpuRecommendationResource {
            schema_version: "fullmag.gpu_recommendation.v1".to_string(),
            eligible: false,
            recommended_gpu_uuid: None,
            recommended_gpu_name: None,
            recommended_cuda_ordinal: None,
            selection_reason: None,
            error_code: Some(err.code),
            error_message: Some(err.message),
            candidates: err
                .candidates
                .iter()
                .map(GpuCandidateEvaluationResource::from)
                .collect(),
        },
    };
    Ok(Json(response))
}
