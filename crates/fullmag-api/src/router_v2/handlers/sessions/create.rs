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
    let scene_document = create_empty_scene_document(&request)?;
    let session_id = scene_document.scene.id.clone();
    let snapshot = scratch_snapshot(&session_id, name, &execution, scene_document.clone());

    if request.create_new_slot {
        let _transition = state.current_live_session_transition.lock().await;
        let use_bound_slot = state.current_session_id().is_none()
            && state.bound_session.current_live_state.read().await.is_none();
        if use_bound_slot {
            {
                let mut current = state.current_live_state.write().await;
                state
                    .current_live_session_epoch
                    .fetch_add(1, Ordering::AcqRel);
                *current = Some(snapshot.clone());
            }
            state.insert_live_session(session_id.clone(), state.bound_session.clone(), true);
            crate::live_accepted_projection::spawn_for_session(state.clone(), session_id.clone());

            let display_revision = state.current_display_selection.read().await.revision;
            let realtime_state = current_live_realtime_state_from_snapshot(
                state.as_ref(),
                &snapshot,
                display_revision,
            )
            .await;
            publish_current_live_realtime_batch_changed(state.as_ref(), &realtime_state, false, 0)
                .await?;
        } else {
            let new_ctx = Arc::new(crate::types::LiveSessionContext::new(
                256,
                u64::try_from(unix_time_millis_now()).unwrap_or(u64::MAX),
            ));
            {
                let mut current = new_ctx.current_live_state.write().await;
                new_ctx
                    .current_live_session_epoch
                    .fetch_add(1, Ordering::AcqRel);
                *current = Some(snapshot.clone());
            }
            let make_current = state.current_session_id().is_none();
            state.insert_live_session(session_id.clone(), new_ctx.clone(), make_current);
            let session_state = state.with_live_session(new_ctx);
            crate::live_accepted_projection::spawn_for_session(
                session_state.clone(),
                session_id.clone(),
            );

            let display_revision = session_state.current_display_selection.read().await.revision;
            let realtime_state = current_live_realtime_state_from_snapshot(
                session_state.as_ref(),
                &snapshot,
                display_revision,
            )
            .await;
            publish_current_live_realtime_batch_changed(
                session_state.as_ref(),
                &realtime_state,
                false,
                0,
            )
            .await?;
        }
    } else {
        let _transition = state.current_live_session_transition.lock().await;
        let previous_id = state
            .current_live_state
            .read()
            .await
            .as_ref()
            .map(|existing| existing.session.session_id.clone());
        let replacing = previous_id.is_some();
        if replacing && !request.replace_current {
            return Err(ApiError::conflict_with_code(
                "session_already_active",
                "an active local session already exists; set replace_current to replace it or create_new_slot to open a concurrent session",
            ));
        }
        if let Some(prev_id) = previous_id {
            // Remove only the replaced current slot, leaving other concurrent sessions intact.
            state.remove_live_session(&prev_id);
            reset_current_live_session_resources(&state).await;
        }
        {
            let mut current = state.current_live_state.write().await;
            state
                .current_live_session_epoch
                .fetch_add(1, Ordering::AcqRel);
            *current = Some(snapshot.clone());
        }
        state.insert_live_session(session_id.clone(), state.bound_session.clone(), true);
        crate::live_accepted_projection::spawn_for_session(state.clone(), session_id.clone());

        let display_revision = state.current_display_selection.read().await.revision;
        let realtime_state =
            current_live_realtime_state_from_snapshot(state.as_ref(), &snapshot, display_revision)
                .await;
        publish_current_live_realtime_batch_changed(state.as_ref(), &realtime_state, false, 0)
            .await?;
    }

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
        }),
    ))
}

#[utoipa::path(
    delete,
    path = "/v2/sessions/{session_id}",
    params(("session_id" = String, Path, description = "Live session identifier")),
    responses((status = 204), (status = 404)),
    tag = "sessions"
)]
pub async fn delete_session(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(session_id): axum::extract::Path<String>,
) -> Result<StatusCode, ApiError> {
    if let Some(ctx) = state.remove_live_session(&session_id) {
        if Arc::ptr_eq(&ctx, &state.bound_session) {
            let _transition = ctx.current_live_session_transition.lock().await;
            let bound_state = state.with_live_session(ctx.clone());
            reset_current_live_session_resources(&bound_state).await;
            *ctx.current_live_state.write().await = None;
            ctx.current_live_session_epoch.fetch_add(1, Ordering::AcqRel);
        }
        return Ok(StatusCode::NO_CONTENT);
    }
    let matches_bound = state
        .bound_session
        .current_live_state
        .read()
        .await
        .as_ref()
        .is_some_and(|snapshot| snapshot.session.session_id == session_id);
    if matches_bound {
        state.cancel_session_projector(&session_id);
        let _transition = state.bound_session.current_live_session_transition.lock().await;
        reset_current_live_session_resources(&state).await;
        *state.bound_session.current_live_state.write().await = None;
        state
            .bound_session
            .current_live_session_epoch
            .fetch_add(1, Ordering::AcqRel);
        return Ok(StatusCode::NO_CONTENT);
    }
    Err(ApiError::not_found_with_code(
        "session_not_found",
        format!("live session '{session_id}' was not found"),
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
            "supported scratch execution is fdm|fem cpu double, fdm gpu single|double, or fem gpu double",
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
        resolved_device: Some(execution.device.clone()),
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
            create_new_slot: false,
            output_storage: None,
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
            create_new_slot: false,
            output_storage: None,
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
            create_new_slot: false,
            output_storage: None,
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
