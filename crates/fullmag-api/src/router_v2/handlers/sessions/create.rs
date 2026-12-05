use axum::{extract::State, http::StatusCode, Json};
use fullmag_authoring::{SceneDocument, SceneMetadata, SceneStudyState};
use serde_json::json;
use std::sync::{atomic::Ordering, Arc};

use crate::{
    current_live_realtime_state_from_snapshot, default_current_live_state,
    publish_current_live_realtime_batch_changed, reset_current_live_session_resources,
    schemas::{
        authoring::SceneResource,
        sessions::{
            CreateSessionRequest, CreateSessionResponse, ScratchSceneDocumentResource,
            ScratchSessionRevisionsResource, ScratchSessionStatusResource,
            SessionExecutionResource,
        },
    },
    types::{AppState, CurrentLiveSnapshotRequest, SessionManifest},
    unix_time_millis_now, uuid_v4_hex, ApiError,
};

#[utoipa::path(
    post,
    path = "/v2/sessions",
    request_body = CreateSessionRequest,
    responses((status = 201, body = CreateSessionResponse), (status = 400), (status = 409)),
    tag = "sessions"
)]
pub async fn create(
    State(state): State<Arc<AppState>>,
    Json(request): Json<CreateSessionRequest>,
) -> Result<(StatusCode, Json<CreateSessionResponse>), ApiError> {
    let name = request.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request("session name must not be empty"));
    }
    let execution = validated_execution(&request)?;
    let validated_gpu_ir = if let Some(ref gpu_sel) = request.gpu_selection {
        if execution.device.eq_ignore_ascii_case("cpu") {
            return Err(ApiError::bad_request(
                "gpu_selection cannot be combined with device='cpu'",
            ));
        }
        Some(gpu_sel.to_gpu_resources_ir().map_err(ApiError::bad_request)?)
    } else {
        None
    };

    let mut scene_document = create_empty_scene_document(&request)?;
    if let Some(ref gpu_ir) = validated_gpu_ir {
        let mut resources = scene_document
            .study
            .compute_resources
            .clone()
            .unwrap_or_default();
        resources.gpu = Some(gpu_ir.clone());
        scene_document.study.compute_resources = Some(resources);
    }
    let session_id = scene_document.scene.id.clone();

    let _transition = state.current_live_session_transition.lock().await;
    let previous_session_id = {
        let guard = state.current_live_state.read().await;
        guard.as_ref().map(|snap| snap.session.session_id.clone())
    };
    let replacing = previous_session_id.is_some();
    if replacing && !request.replace_current {
        return Err(ApiError::conflict_with_code(
            "session_already_active",
            "an active local session already exists; set replace_current to replace it",
        ));
    }

    // If the caller requested immediate session-scoped GPU reservation, acquire
    // it before mutating current_live_state. When replacing an existing session,
    // first check if the old session holds a reservation so self-replacement on
    // the same GPU succeeds cleanly.
    let wants_reservation = validated_gpu_ir
        .as_ref()
        .is_some_and(|gpu| gpu.allocation_mode == fullmag_ir::GpuAllocationModeIR::SessionReserved);

    let mut previous_reservation_backup = None;
    if wants_reservation {
        if let Some(ref old_id) = previous_session_id {
            previous_reservation_backup = state
                .gpu_reservations
                .find_for_owner(
                    fullmag_runner::gpu_reservations::GpuReservationOwnerKind::Session,
                    old_id,
                )
                .ok()
                .flatten();
            if previous_reservation_backup.is_some() {
                let _ = state.gpu_reservations.release_by_owner(
                    fullmag_runner::gpu_reservations::GpuReservationOwnerKind::Session,
                    old_id,
                );
            }
        }
    }

    let acquired_reservation = if wants_reservation {
        let gpu_ir = validated_gpu_ir.as_ref().expect("checked above");
        let reserve_req = crate::schemas::gpu::SessionGpuReservationRequest {
            selector: Some(gpu_ir.selector.into()),
            device_uuids: gpu_ir.device_uuids.clone(),
            selection_policy: Some(gpu_ir.selection_policy.into()),
            min_vram_bytes: gpu_ir.vram_per_device_bytes,
            ttl_ms: None,
            label: Some(format!("Session '{name}'")),
        };
        match crate::router_v2::handlers::sessions::gpu_reservation::acquire_session_gpu_reservation(
            &state,
            &session_id,
            name,
            &reserve_req,
        )
        .await
        {
            Ok((record, _reason)) => {
                // Record the exact reserved GPU UUID in the scene's compute_resources
                // if caller chose any_compatible + session_reserved.
                if let Some(resources) = scene_document.study.compute_resources.as_mut() {
                    if let Some(gpu) = resources.gpu.as_mut() {
                        if gpu.selector == fullmag_ir::GpuSelectorIR::AnyCompatible
                            && gpu.device_uuids.is_empty()
                        {
                            gpu.selector = fullmag_ir::GpuSelectorIR::Required;
                            gpu.device_uuids = vec![record.gpu_uuid.clone()];
                        }
                    }
                }
                Some(record)
            }
            Err(err) => {
                // Restore previous session's GPU reservation if we released it
                // optimistically before a failed replacement reservation.
                if let Some(old_record) = previous_reservation_backup {
                    let _ = state.gpu_reservations.reserve(
                        fullmag_runner::gpu_reservations::GpuReservationRequest {
                            gpu_uuid: old_record.gpu_uuid,
                            gpu_name: old_record.gpu_name,
                            gpu_ordinal_hint: old_record.gpu_ordinal_hint,
                            owner_kind: old_record.owner_kind,
                            owner_id: old_record.owner_id,
                            owner_label: old_record.owner_label,
                            api_instance_id: old_record.api_instance_id,
                            ttl_ms: None,
                            replace_owner_reservations: true,
                        },
                    );
                }
                return Err(err);
            }
        }
    } else {
        None
    };

    let snapshot = scratch_snapshot(&session_id, name, &execution, scene_document.clone());

    if replacing {
        reset_current_live_session_resources(&state).await;
    }
    {
        let mut current = state.current_live_state.write().await;
        state
            .current_live_session_epoch
            .fetch_add(1, Ordering::AcqRel);
        *current = Some(snapshot.clone());
    }

    let display_revision = state.current_display_selection.read().await.revision;
    let realtime_state =
        current_live_realtime_state_from_snapshot(state.as_ref(), &snapshot, display_revision)
            .await;
    publish_current_live_realtime_batch_changed(state.as_ref(), &realtime_state, false, 0).await?;

    let scene = SceneResource::from_scene_document(scene_document).map_err(|error| {
        ApiError::internal(format!(
            "failed to serialize empty authoring scene: {error}"
        ))
    })?;
    Ok((
        StatusCode::CREATED,
        Json(CreateSessionResponse {
            session_id,
            status: ScratchSessionStatusResource {
                requested_execution: execution.clone(),
                effective_execution: execution,
                fallback: None,
            },
            scene_document: ScratchSceneDocumentResource {
                schema_version: "0.3".to_string(),
                version: scene.version,
                revision: scene.revision,
                scene: scene.scene,
                objects: scene.objects,
            },
            revisions: ScratchSessionRevisionsResource {
                state_version: snapshot.state_version,
                scene_revision: snapshot
                    .scene_document
                    .as_ref()
                    .map(|scene| scene.revision)
                    .unwrap_or_default(),
            },
            gpu_reservation: acquired_reservation
                .as_ref()
                .map(crate::schemas::gpu::GpuReservationResource::from),
        }),
    ))
}

fn validated_execution(
    request: &CreateSessionRequest,
) -> Result<SessionExecutionResource, ApiError> {
    if fullmag_runner::scratch_authoring_capabilities(
        &request.backend,
        &request.device,
        &request.precision,
    )
    .is_none()
    {
        return Err(ApiError::bad_request(
            "supported scratch execution is fdm|fem cpu|auto|gpu double or fdm auto|gpu single",
        ));
    }
    Ok(SessionExecutionResource {
        backend: request.backend.clone(),
        device: request.device.clone(),
        precision: request.precision.clone(),
    })
}

pub(crate) fn create_empty_scene_document(
    request: &CreateSessionRequest,
) -> Result<SceneDocument, ApiError> {
    let name = request.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request("session name must not be empty"));
    }
    let output_storage = request
        .output_storage
        .as_ref()
        .map(|settings| settings.validated_ir().map_err(ApiError::bad_request))
        .transpose()?;
    Ok(SceneDocument {
        version: "scene.v2".to_string(),
        revision: 0,
        scene: SceneMetadata {
            id: format!("session-{}", uuid_v4_hex()),
            name: name.to_string(),
            source_of_truth: "ui".to_string(),
            authoring_schema: "0.3".to_string(),
        },
        universe: None,
        objects: Vec::new(),
        couplings: Vec::new(),
        materials: Vec::new(),
        magnetization_assets: Vec::new(),
        field_drives: Default::default(),
        monitors: Default::default(),
        selections: Vec::new(),
        magnetization_constraints: Vec::new(),
        current_modules: Default::default(),
        current_transports: Vec::new(),
        spin_transports: Vec::new(),
        spin_torques: Vec::new(),
        oersted_fields: Vec::new(),
        antenna_port_modes: Vec::new(),
        antenna_field_solve_stages: Vec::new(),
        antenna_target_projections: Vec::new(),
        solved_antenna_drives: Vec::new(),
        antenna_spectrum_requests: Vec::new(),
        elasticity_modules: Vec::new(),
        magnetoelastic_modules: Vec::new(),
        piezoelectric_modules: Vec::new(),
        electric_bcs: Vec::new(),
        acoustic_drives: Vec::new(),
        mechanical_bcs: Vec::new(),
        mechanical_interfaces: Vec::new(),
        study: SceneStudyState {
            shared_domain_mesh_source: None,
            requested_backend: request.backend.clone(),
            requested_device: request.device.clone(),
            requested_precision: request.precision.clone(),
            requested_mode: "strict".to_string(),
            output_storage,
            ..Default::default()
        },
        outputs: Default::default(),
        editor: Default::default(),
        analysis: Default::default(),
    })
}

fn scratch_snapshot(
    session_id: &str,
    name: &str,
    execution: &SessionExecutionResource,
    scene_document: SceneDocument,
) -> crate::types::SessionStateResponse {
    let now = unix_time_millis_now();
    let manifest = SessionManifest {
        session_id: session_id.to_string(),
        run_id: format!("run-{session_id}"),
        status: "awaiting_command".to_string(),
        interactive_session_requested: true,
        script_path: String::new(),
        problem_name: name.to_string(),
        requested_backend: execution.backend.clone(),
        explicit_selection: true,
        authored_requested_device: execution.device.clone(),
        requested_device: execution.device.clone(),
        requested_precision: execution.precision.clone(),
        requested_mode: "strict".to_string(),
        requested_cpu_threads: None,
        execution_mode: "strict".to_string(),
        precision: execution.precision.clone(),
        resolved_backend: Some(execution.backend.clone()),
        resolved_device: if execution.device.eq_ignore_ascii_case("auto") {
            None
        } else {
            Some(execution.device.clone())
        },
        resolved_precision: Some(execution.precision.clone()),
        resolved_mode: Some("strict".to_string()),
        // Scratch authoring publishes a lane capability preview; no executable
        // runtime has been resolved or launched yet. Keep runtime provenance
        // empty until the first real resolution instead of inventing a family.
        resolved_runtime_family: None,
        resolved_engine_id: None,
        resolved_worker: None,
        resolved_cpu_threads: None,
        resolved_fallback: None,
        fem_crossover_decision: None,
        artifact_dir: String::new(),
        started_at_unix_ms: now,
        finished_at_unix_ms: 0,
        plan_summary: json!({
            "requested_execution": execution,
            "effective_execution": execution,
            "fallback": null,
        }),
    };
    let mut snapshot = default_current_live_state(&CurrentLiveSnapshotRequest {
        frozen_spins_runtime_status: None,
        session_id: session_id.to_string(),
        session: Some(manifest),
        session_status: None,
        metadata: None,
        mesh_workspace: None,
        stage_execution: None,
        simulation_preparation: None,
        run: None,
        live_state: None,
        coupled_checkpoint: None,
        latest_scalar_row: None,
        latest_fields: None,
        replace_latest_fields: false,
        field_generation: None,
        preview_fields: None,
        clear_preview_cache: true,
        engine_log: None,
        solver_profile: None,
        fem_mesh: None,
    });
    snapshot.capabilities = fullmag_runner::scratch_authoring_capabilities(
        &execution.backend,
        &execution.device,
        &execution.precision,
    );
    snapshot.metadata = Some(json!({
        "requested_execution": execution,
        "effective_execution": execution,
        "fallback": null,
    }).into());
    snapshot.scene_document = Some(scene_document);
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_empty_scene_document_uses_request_name_and_generates_session_id() {
        let request = CreateSessionRequest {
            name: " Scratch ".to_string(),
            backend: "fdm".to_string(),
            device: "cpu".to_string(),
            precision: "double".to_string(),
            replace_current: false,
            output_storage: None,
            gpu_selection: None,
        };

        let scene = create_empty_scene_document(&request).expect("request must create a scene");

        assert_eq!(scene.scene.name, "Scratch");
        assert!(scene.scene.id.starts_with("session-"));
        assert!(scene.objects.is_empty());
        assert_eq!(scene.study.requested_backend, "fdm");
        assert_eq!(scene.study.requested_device, "cpu");
        assert_eq!(scene.study.requested_precision, "double");
    }

    #[test]
    fn scratch_snapshot_publishes_cpu_lane_capabilities_before_first_command() {
        let request = CreateSessionRequest {
            name: "Scratch".to_string(),
            backend: "fdm".to_string(),
            device: "cpu".to_string(),
            precision: "double".to_string(),
            replace_current: false,
            output_storage: None,
            gpu_selection: None,
        };
        let execution = validated_execution(&request).expect("scratch execution must validate");
        let scene = create_empty_scene_document(&request).expect("scene must be created");
        let snapshot = scratch_snapshot("session-test", "Scratch", &execution, scene);
        let capabilities = snapshot
            .capabilities
            .expect("scratch sessions need a lane capability snapshot before authoring");

        assert_eq!(snapshot.session.resolved_backend.as_deref(), Some("fdm"));
        assert!(snapshot.session.resolved_runtime_family.is_none());
        assert!(snapshot.session.resolved_engine_id.is_none());
        assert_eq!(capabilities.engine_id.as_str(), "fdm_cpu_reference");
        assert!(capabilities
            .supported_terms
            .iter()
            .any(|term| term == "exchange"));
    }

    #[test]
    fn scratch_snapshot_publishes_fem_cpu_lane_capabilities_before_first_command() {
        let request = CreateSessionRequest {
            name: "Scratch FEM".to_string(),
            backend: "fem".to_string(),
            device: "cpu".to_string(),
            precision: "double".to_string(),
            replace_current: false,
            output_storage: None,
            gpu_selection: None,
        };
        let execution = validated_execution(&request).expect("scratch execution must validate");
        let scene = create_empty_scene_document(&request).expect("scene must be created");
        let snapshot = scratch_snapshot("session-test", "Scratch FEM", &execution, scene);
        let capabilities = snapshot
            .capabilities
            .expect("FEM scratch sessions need a lane capability snapshot before authoring");

        assert_eq!(snapshot.session.resolved_backend.as_deref(), Some("fem"));
        assert!(snapshot.session.resolved_runtime_family.is_none());
        assert!(snapshot.session.resolved_engine_id.is_none());
        assert_eq!(capabilities.engine_id.as_str(), "fem_cpu_native");
        assert!(capabilities
            .supported_terms
            .iter()
            .any(|term| term == "exchange"));
    }
}
