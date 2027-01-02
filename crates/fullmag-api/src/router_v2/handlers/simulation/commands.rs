//! POST /v2/sessions/current/simulation/commands — submit a command.

use std::path::Path;
use std::sync::Arc;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;

use crate::error::ApiError;
use crate::live_compute_request::LiveComputeRequest;
use crate::router_v2::handlers::data::field_resolution::is_fdm_backend_kind;
use crate::router_v2::handlers::sessions::status::domain_generation_id;
use crate::schemas::commands::{
    CommandExecutionBinding, CommandResponse, RuntimeCommandIntent, RuntimeCommandPrecondition,
    RuntimeCommandRunPrecondition, RuntimeCommandTarget, SolverPolicyRequest,
    StructuredCommandRequest,
};
use crate::schemas::runtime::FieldMaterializationRequirement;
use crate::session::effective_runtime_status_code;
use crate::types::{
    AppState, CommandLifecycleState, CurrentLiveSnapshotRequest, RunManifest, SessionCommand,
    SessionStateResponse, TrackedCommandRecord,
};
use fullmag_authoring::{
    geometry_blocks_solver_run, realize_geometry_scene, GeometryBackendTarget,
    GeometryRealizationSnapshot, SceneDocument, SceneGeometry, SceneObject,
};
use fullmag_ir::{
    GeometryEntryIR, InitialMagnetizationIR, MagnetIR, MaterialIR, ObjectRegionIR, RegionIR,
};
use fullmag_quantities::quantity_spec;

use super::remesh_admission::{
    has_active_mesh_command, is_active_mesh_or_compute_command, is_compute_command,
    remesh_disabled_reason,
};
use crate::schemas::relaxation::MU0_T_PER_APM;

#[utoipa::path(
    post,
    path = "/v2/sessions/current/simulation/commands",
    request_body = StructuredCommandRequest,
    responses(
        (status = 200, description = "Command accepted", body = CommandResponse),
        (status = 404, description = "No active workspace"),
    ),
    tag = "simulation"
)]
pub async fn submit_command(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<StructuredCommandRequest>,
) -> Result<Json<CommandResponse>, ApiError> {
    let context = crate::capture_current_live_request_context(&state).await?;
    // A proxy timeout must not cancel publication after a durable Compute
    // release. This task keeps the existing session fence and admission checks
    // and finishes exactly this command even if its HTTP caller disconnects.
    let response = tokio::spawn(async move {
        submit_structured_command_impl_with_context(state, &headers, req, Some(&context)).await
    })
    .await
    .map_err(|error| {
        tracing::error!(error = %error, "command submission task failed");
        ApiError::internal("command submission outcome is unknown; inspect runtime diagnostics")
    })??;
    Ok(Json(response))
}

async fn submit_structured_command_impl_with_context(
    state: Arc<AppState>,
    headers: &HeaderMap,
    req: StructuredCommandRequest,
    context: Option<&crate::types::CurrentLiveRequestContext>,
) -> Result<CommandResponse, ApiError> {
    reject_imported_read_only_command(&state).await?;
    let request_key = command_request_key(headers);
    let durable_request = if let Some(context) = context.filter(|_| crate::live_accepted_execution::docker_api_only_runtime()) {
        let request = LiveComputeRequest::capture(
            context, &req, request_key.as_deref(), command_request_id(headers),
        )?;
        if let Some(request) = &request {
            let _transition = state.current_live_session_transition.lock().await;
            if let Some(response) = request.replay_under_transition(&state, context).await? {
                return Ok(response);
            }
        }
        request
    } else {
        None
    };

    // Durable Compute is bound to its RunIntent or release grant. The legacy
    // header-only RAM cache cannot prove that it belongs to this request.
    let mut uncached_headers;
    let command_headers = if durable_request.is_some() {
        uncached_headers = headers.clone();
        uncached_headers.remove("idempotency-key");
        &uncached_headers
    } else {
        headers
    };
    // Dispatch can suspend in several large preparation paths. Keep its
    // future out of the submission task's inline state so their polling
    // frames do not exhaust the Tokio worker stack.
    let result = Box::pin(submit_new_structured_command(
        Arc::clone(&state),
        command_headers,
        req,
        context,
        request_key,
        durable_request.as_ref(),
    ))
    .await;
    if let (Err(error), Some(request), Some(context)) = (&result, &durable_request, context) {
        // The durable commit or release can succeed before the journal or
        // realtime publication fails. Read the exact receipt under the same
        // owner fence before reporting a submission failure to the caller.
        if error.status == axum::http::StatusCode::CONFLICT || error.status.is_server_error() {
            let _transition = state.current_live_session_transition.lock().await;
            if let Some(response) = request.replay_under_transition(&state, context).await? {
                if error.status.is_server_error() {
                    tracing::warn!(
                        command_id = %response.command_id,
                        error = %error.message,
                        "returning durable Compute acceptance after a publication error"
                    );
                }
                return Ok(response);
            }
        }
    }
    result
}

async fn submit_new_structured_command(
    state: Arc<AppState>,
    headers: &HeaderMap,
    mut req: StructuredCommandRequest,
    context: Option<&crate::types::CurrentLiveRequestContext>,
    request_key: Option<String>,
    durable_request: Option<&LiveComputeRequest>,
) -> Result<CommandResponse, ApiError> {
    validate_initial_state_command(&req)?;
    validate_optional_request_context(&state, context).await?;
    // R21: Hold shared `flock(LOCK_SH | LOCK_NB)` on the compiled-verification
    // mutex across Compute / Solve / preparation admission so a running
    // compiled verification gate (holding `LOCK_EX`) rejects new Compute with
    // HTTP 409 `compiled_verification_in_progress`, while concurrent Solves
    // share `LOCK_SH` without blocking each other.
    let _compiled_verification_guard = if matches!(
        &req,
        StructuredCommandRequest::Run { .. }
            | StructuredCommandRequest::Relax { .. }
            | StructuredCommandRequest::Solve { .. }
            | StructuredCommandRequest::Resume { .. }
            | StructuredCommandRequest::MeshBuild { .. }
            | StructuredCommandRequest::FdmGridRefresh { .. }
            | StructuredCommandRequest::ComputeFields { .. }
            | StructuredCommandRequest::ComputeEnergies { .. }
    ) {
        Some(crate::compiled_verification_lock::acquire_compute_admission_guard()?)
    } else {
        None
    };
    let mesh_replay = if let Some(ctx) = context.filter(|_| crate::live_accepted_execution::docker_api_only_runtime()) {
        crate::live_mesh_refinement::MeshReplay::capture(ctx, &req, request_key.as_deref())?
    } else {
        None
    };
    if let Some(replay) = &mesh_replay {
        let _transition = state.current_live_session_transition.lock().await;
        validate_optional_request_context(&state, context).await?;
        let cache = state.current_command_responses.lock().await;
        if let Some(response) = replay.lookup(&cache)? {
            return Ok(response);
        }
    }
    let accepted_observations = crate::live_accepted_execution::docker_api_only_runtime()
        && matches!(&req, StructuredCommandRequest::ComputeFields { .. }
            | StructuredCommandRequest::ComputeEnergies { .. });
    let allow_prepared_fields = context.is_some()
        && matches!(&req, StructuredCommandRequest::ComputeFields { .. });
    enforce_session_command_admission(&state, accepted_observations, allow_prepared_fields).await?;
    validate_optional_request_context(&state, context).await?;
    validate_authored_run_target(&req)?;
    validate_relax_command_controls(&req)?;
    validate_solver_policy_controls(&req)?;
    match &mut req {
        StructuredCommandRequest::MeshBuild {
            mesh_options: Some(options),
            ..
        }
        | StructuredCommandRequest::FdmGridRefresh {
            mesh_options: Some(options),
            ..
        } => {
            if let Some(options) = options.as_object_mut() {
                options.remove("canonical_policy_snapshot");
            }
        }
        _ => {}
    }
    if request_has_adaptive_solver_policy(&req) {
        if let Some(scene) = current_authoring_gate_scene_with_context(&state, context).await? {
            validate_solver_policy_lane(
                &req,
                &scene.study.requested_backend,
                &scene.study.requested_device,
                &scene.study.requested_precision,
            )?;
        }
    }
    validate_optional_request_context(&state, context).await?;
    if let Some((scene, realization)) =
        validate_authoring_gate_for_command_with_context(&state, &req, context).await?
    {
        attach_geometry_realization_to_mesh_request(&mut req, &scene, &realization)?;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let command_id = format!("fm-{}", uuid::Uuid::new_v4());
    let mut command = command_from_structured(req, command_id, now);
    attach_frozen_spins_runtime_plan_binding(&state, &mut command).await?;
    validate_optional_request_context(&state, context).await?;
    if command.kind == "fdm_grid_refresh" {
        if let Some(reason) = fdm_grid_refresh_rejection_reason(&state).await? {
            return reject_session_command_impl_with_context(
                state, headers, command, reason, context,
            )
            .await;
        }
        let has_scene_problem_patch = command
            .mesh_options
            .as_ref()
            .and_then(|options| options.get("scene_problem_patch"))
            .is_some();
        if !has_scene_problem_patch {
            return reject_session_command_impl_with_context(
                state,
                headers,
                command,
                "FDM grid refresh requires a materialized authoring scene.".into(),
                context,
            )
            .await;
        }
    }

    // A published v2 execution profile owns the durable accepted-run path.
    // Keep the legacy journal/queue path for v1 CPU scenes, while ensuring a
    // Docker API-only process never publishes a second scratch command for an
    // accepted run.
    if mesh_replay.is_none() {
        if let Some(response) = cached_command_response(&state, headers).await {
            return Ok(response);
        }
    }
    if let Some(context) = context {
        // Scene export may need the transition fence itself, so complete it
        // before taking the fence that spans accepted RunIntent and journal
        // publication.
        if !matches!(command.kind.as_str(), "remesh" | "fdm_grid_refresh") {
            crate::get_or_load_current_live_scene_document_for_context(&state, context).await?;
        }
        // ADR 0074. Quality refinement also commits an authored rule under
        // this fence, before the background build captures its input hash.
        if crate::live_accepted_execution::docker_api_only_runtime() && command.kind == "remesh" {
            let transition = state.current_live_session_transition.lock().await;
            return publish_geometry_mesh_build_under_transition(
                Arc::clone(&state), headers, command, context, &transition, mesh_replay.as_ref(),
            ).await;
        }
        let transition_guard = state
            .current_live_session_transition
            .clone()
            .lock_owned()
            .await;
        if let Some(request) = durable_request {
            if let Some(response) = request.replay_under_transition(&state, context).await? {
                return Ok(response);
            }
        }
        if crate::live_accepted_execution::docker_api_only_runtime()
            && matches!(command.kind.as_str(), "remesh" | "fdm_grid_refresh")
        {
            // Reject stale mesh/preparation commands before creating or rebinding
            // the durable accepted RunIntent. This keeps admission failures
            // side-effect free for the current live workspace.
            let admission_snapshot =
                accepted_command_admission_snapshot(&state, context, &command).await?;
            let accepted_context =
                crate::live_accepted_execution::ensure_live_accepted_study_with_transition(
                    &state,
                    context,
                    &command.command_id,
                )
                .await?;
            command.target = Some(RuntimeCommandTarget::Run {
                run_id: accepted_context.run_id.clone(),
            });
            let command_kind = command.kind.clone();
            // Reserve the accepted command journal entry before the transition
            // fence is dropped for preparation polling. The admission above
            // captured the immutable pre-preparation snapshot; the accepted
            // RunIntent publication may change state-version fields before the
            // journal record is written, so validation uses that snapshot.
            let _ = publish_accepted_preparation_command_impl_with_context_under_transition(
                Arc::clone(&state),
                headers,
                command.clone(),
                &accepted_context,
                &admission_snapshot,
            )
            .await?;
            // Preparation may wait for an admitted native receipt. Do not
            // hold the session transition across that bounded wait; the
            // preparation helper fences each receipt attempt independently.
            drop(transition_guard);
            let preparation_result = Box::pin(
                crate::live_scene_preparation::publish_accepted_frontier_preparation(
                    &state,
                    &accepted_context,
                    &command_kind,
                    Some(&command.command_id),
                ),
            )
            .await;
            if let Err(error) = preparation_result {
                let _transition = state.current_live_session_transition.lock().await;
                let completion = if error.code.as_deref()
                    == Some("accepted_preparation_run_stopped")
                {
                    crate::types::CommandCompletionState::Cancelled
                } else {
                    crate::types::CommandCompletionState::Failed
                };
                // A replacement session/run must never receive the old
                // command's terminal journal mutation. The helper fences the
                // exact accepted context before touching the record.
                let _ = mark_reserved_preparation_command_terminal_if_current(
                    &state,
                    &accepted_context,
                    &command.command_id,
                    completion,
                    &error.message,
                )
                .await;
                return Err(error);
            }
            let _transition = state.current_live_session_transition.lock().await;
            crate::validate_current_live_request_context(&state, &accepted_context).await?;
            return publish_completed_preparation_command_impl_with_context_under_transition(
                Arc::clone(&state),
                headers,
                command,
                &accepted_context,
            )
            .await;
        }
        if crate::live_accepted_execution::docker_api_only_runtime() && command.kind == "stop" {
            let compute_preparation_in_progress = {
                let ledger = state.current_command_ledger.lock().await;
                has_active_unbound_accepted_compute(&*ledger, None)
            };
            if compute_preparation_in_progress {
                return Err(ApiError::conflict_with_code(
                    "accepted_compute_preparation_not_cancellable",
                    "Accepted Compute preparation cannot be cancelled while its blocking scene export is running. Stop becomes available only after the RunIntent has been published.",
                ));
            }
            validate_accepted_command_admission(&state, context, &command).await?;
            let requested_run_id = match &command.target {
                Some(RuntimeCommandTarget::Run { run_id }) => run_id.clone(),
                _ => None,
            };
            let accepted = crate::live_accepted_execution::submit_live_stop_with_transition(
                &state,
                context,
                &command.command_id,
                command.reason.as_deref().unwrap_or("user requested stop"),
                requested_run_id.as_deref(),
            )
            .await?;
            command.target = Some(RuntimeCommandTarget::Run {
                run_id: Some(accepted.run_id),
            });
            return publish_accepted_session_command_impl_with_context_under_transition(
                Arc::clone(&state),
                headers,
                command,
                context,
            )
            .await;
        }
        if crate::live_accepted_execution::docker_api_only_runtime()
            && matches!(command.kind.as_str(), "pause" | "skip" | "close")
        {
            // Only a CLI host drains the control queue and the Docker
            // API-only runtime has none, so these must not be queued.
            let reason = match command.kind.as_str() {
                "pause" => "accepted_control_unsupported: Docker accepted workers expose durable Stop; Pause is unavailable until a worker pause command is published.",
                "skip" => super::runtime::ACCEPTED_SKIP_UNSUPPORTED_REASON,
                _ => super::runtime::DOCKER_CLOSE_UNSUPPORTED_REASON,
            };
            return reject_session_command_impl_with_context(
                Arc::clone(&state),
                headers,
                command,
                reason.into(),
                // The enclosing transition fence is already held. Passing no
                // context avoids reacquiring that non-reentrant mutex while
                // retaining the captured request fence above.
                None,
            )
            .await;
        }
        if crate::live_accepted_execution::docker_api_only_runtime() && command.kind == "set_solver_profile" {
            return configure_accepted_solver_profile_under_transition(Arc::clone(&state), headers, command, context).await;
        }
        if crate::live_accepted_execution::docker_api_only_runtime()
            && matches!(command.kind.as_str(), "compute_fields" | "compute_energies")
        {
            return publish_materialized_fields_under_transition(
                Arc::clone(&state), headers, command, context,
            ).await;
        }
        if matches!(command.kind.as_str(), "run" | "relax" | "solve" | "resume") {
            let receipt = durable_request.map(|request| request.receipt(command.command_id.clone()));
            let request_key = receipt.as_ref().map(|receipt| receipt.key_sha256.clone()).or(request_key);
            let (accepted_result, _transition_guard, has_preparation_reservation) = Box::pin(
                crate::live_accepted_execution::submit_live_command_with_owned_transition(
                    &state,
                    &command,
                    context,
                    request_key,
                    receipt,
                    headers,
                    transition_guard,
                ),
            )
            .await?;
            if let Some((accepted, admission_snapshot)) = accepted_result {
                command.execution_binding = Some(CommandExecutionBinding {
                    requested_target: command.target.take(),
                    run_id: accepted.run_id.clone(),
                    step_id: accepted.selected_step_id,
                });
                let accepted_context = crate::types::CurrentLiveRequestContext {
                    run_id: Some(accepted.run_id.clone()),
                    ..context.clone()
                };
                command.target = Some(RuntimeCommandTarget::Run {
                    run_id: Some(accepted.run_id),
                });
                if has_preparation_reservation {
                    return publish_reserved_accepted_compute_command_under_transition(
                        Arc::clone(&state),
                        command,
                        &accepted_context,
                    )
                    .await;
                }
                return publish_accepted_session_command_impl_with_context_under_transition_validated(
                    Arc::clone(&state),
                    headers,
                    command,
                    &accepted_context,
                    Some(&admission_snapshot),
                )
                .await;
            }
        }
    }
    if command.kind == "run" && command.until_seconds.is_none() {
        return Err(ApiError::unprocessable_with_code(
            "authored_stage_execution_lane_unsupported",
            "an authored Run without a horizon override requires an accepted Study",
        ));
    }
    if command.initial_state.is_some() {
        return Err(ApiError::unprocessable_with_code(
            "initial_state_execution_lane_unsupported",
            "explicit initial state requires the durable accepted Study execution lane",
        ));
    }
    enqueue_session_command_impl_with_context(state, headers, command, context).await
}

async fn cached_command_response(
    state: &Arc<AppState>,
    headers: &HeaderMap,
) -> Option<CommandResponse> {
    let key = command_request_key(headers)?;
    state
        .current_command_responses
        .lock()
        .await
        .iter()
        .find(|(cached, _)| cached == &key)
        .map(|(_, response)| response.clone())
}

async fn validate_optional_request_context(
    state: &Arc<AppState>,
    context: Option<&crate::types::CurrentLiveRequestContext>,
) -> Result<(), ApiError> {
    if let Some(context) = context {
        crate::validate_current_live_request_context(state, context).await?;
    }
    Ok(())
}

pub(super) fn is_terminal_run_status(status: &str) -> bool {
    matches!(
        crate::session::accepted_runtime_lifecycle_state(status),
        crate::types::RuntimeLifecycleState::Completed
            | crate::types::RuntimeLifecycleState::Failed
            | crate::types::RuntimeLifecycleState::Cancelled
    )
}

async fn enforce_session_command_admission(
    state: &Arc<AppState>,
    accepted_observations: bool,
    allow_prepared_fields: bool,
) -> Result<(), ApiError> {
    let (terminal_status, run_terminal) = {
        let current = state.current_live_state.read().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        if snapshot.session.status == "closed" {
            return Err(ApiError::conflict("session_closed_read_only: closed sessions reject commands"));
        }
        // A session awaiting its next command keeps the finished run's stage
        // state as history; that state must not close the session.
        let effective = if snapshot.session.status == "awaiting_command" {
            snapshot.session.status.clone()
        } else {
            effective_runtime_status_code(snapshot)
        };
        let terminal_status = [effective.as_str(), snapshot.session.status.as_str()]
            .into_iter()
            .find(|status| matches!(*status, "completed" | "failed" | "cancelled" | "closed"))
            .map(str::to_string);
        let run_terminal = snapshot
            .run
            .as_ref()
            .is_some_and(|run| is_terminal_run_status(&run.status));
        if accepted_observations && allow_prepared_fields
            && crate::live_prepared_fields::uses_prepared_field_input(snapshot)
        {
            crate::live_prepared_fields::disabled_reason(snapshot).map_err(|reason| {
                ApiError::conflict_with_code("prepared_field_evaluation_unavailable", reason)
            })?;
            return Ok(());
        }
        (terminal_status, run_terminal)
    };
    if accepted_observations && !run_terminal {
        // Same rule as the published readiness: accepted observations are
        // materialized from a finished run. Reject before ACK instead of
        // accepting a command whose background task can only fail.
        return Err(ApiError::conflict_with_code(
            "accepted_materialization_run_active",
            "accepted observations require a terminal run",
        ));
    }
    if accepted_observations && terminal_status.as_deref() != Some("closed") {
        // This route reads immutable accepted-worker results. It needs no
        // connected solver, and closed/imported sessions stay read-only.
        // Source ownership and terminal-run checks remain in the adopter.
        return Ok(());
    }
    if let Some(status) = terminal_status {
        return Err(ApiError::conflict(format!(
            "session_{status}_read_only: terminal sessions reject all mutating commands"
        )));
    }

    let connectivity =
        crate::router_v2::handlers::sessions::status::refresh_current_live_connectivity(state)
            .await;
    let connectivity_code = match connectivity {
        crate::schemas::status::SessionConnectivity::Connected => None,
        crate::schemas::status::SessionConnectivity::Degraded => Some("degraded"),
        crate::schemas::status::SessionConnectivity::Disconnected => Some("disconnected"),
    };
    if let Some(connectivity_code) = connectivity_code {
        return Err(ApiError::conflict(format!(
            "session_connectivity_{connectivity_code}: mutating commands require a connected runner publication path"
        )));
    }
    Ok(())
}
async fn reject_imported_read_only_command(state: &Arc<AppState>) -> Result<(), ApiError> {
    let current = state.current_live_state.read().await;
    let snapshot = current
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    if snapshot.runtime_status.code == "imported_read_only" {
        return Err(ApiError::conflict(format!(
            "imported_read_only: simulation commands are unavailable for an imported snapshot"
        )));
    }
    Ok(())
}

async fn fdm_grid_refresh_rejection_reason(
    state: &Arc<AppState>,
) -> Result<Option<String>, ApiError> {
    let current = state.current_live_state.read().await;
    let snapshot = current
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    if !fdm_grid_refresh_targets_active_fdm_lane(snapshot) {
        return Ok(Some(
            "FDM grid refresh is only applicable to an FDM structured-grid session.".into(),
        ));
    }
    if snapshot.scene_document.is_none() {
        return Ok(Some(
            "FDM grid refresh requires a materialized authoring scene.".into(),
        ));
    }
    Ok(None)
}

/// Adopt only worker-evaluated immutable fields. The caller holds the existing
/// session transition fence; there is no legacy queue consumer or HTTP-side
/// native compute. Every accepted command gets a durable terminal outcome.
/// Configure only future RunIntent admission; accepted specifications stay immutable.
async fn configure_accepted_solver_profile_under_transition(
    state: Arc<AppState>, headers: &HeaderMap, mut command: SessionCommand,
    context: &crate::types::CurrentLiveRequestContext,
) -> Result<CommandResponse, ApiError> {
    if let Some(response) = cached_command_response(&state, headers).await { return Ok(response); }
    let value = command.profile.clone().ok_or_else(|| ApiError::unprocessable("solver profile config missing"))?;
    let object = value.as_object().ok_or_else(|| ApiError::unprocessable("solver profile config must be an object"))?;
    const KEYS: &[&str] = &["enabled", "sample_every", "sample_interval_wall_ms", "max_samples", "emit_engine_log", "persist_artifact"];
    if object.keys().any(|key| !KEYS.contains(&key.as_str())) { return Err(ApiError::unprocessable("unknown solver profile config key")); }
    let config: fullmag_runner::SolverProfileConfig = serde_json::from_value(value)
        .map_err(|error| ApiError::unprocessable(error.to_string()))?;
    let config = config.normalized();
    crate::accepted_solver_profile::parameter(config.clone())
        .map_err(|error| ApiError::unprocessable(error.to_string()))?;
    command.profile = Some(serde_json::to_value(&config).map_err(|error| ApiError::internal(error.to_string()))?);
    let snapshot = state.current_live_state.read().await.as_ref().cloned()
        .ok_or_else(|| ApiError::not_found("no current workspace"))?;
    crate::ensure_current_live_request_context(&snapshot, context,
        state.current_live_session_epoch.load(std::sync::atomic::Ordering::Acquire))?;
    let command_id = command.command_id.clone();
    let request_id = command_request_id(headers);
    let mut next_sequence = state.current_control_next_seq.lock().await;
    let sequence = next_sequence.checked_add(1).ok_or_else(|| ApiError::internal("command sequence exhausted"))?;
    command.seq = sequence;
    crate::live_command_journal::mutate(&state, &snapshot, |ledger| {
        validate_runtime_command_contract(state.current_command_journal_revision.load(std::sync::atomic::Ordering::Acquire), &snapshot, ledger, &command)?;
        reserve_command_ledger_entry(ledger)?;
        ledger.push_back(TrackedCommandRecord { command, request_id: request_id.clone(),
            status: CommandLifecycleState::Completed, dispatched_at_unix_ms: None,
            completed_at_unix_ms: Some(crate::session::unix_time_millis_now()),
            completion_status: Some(crate::types::CommandCompletionState::Completed), error: None });
        Ok(((), true))
    }).await?;
    *next_sequence = sequence;
    drop(next_sequence);
    {
        let mut guard = state.current_live_state.write().await;
        let current = guard.as_mut().ok_or_else(|| ApiError::not_found("no current workspace"))?;
        crate::ensure_current_live_request_context(current, context,
            state.current_live_session_epoch.load(std::sync::atomic::Ordering::Acquire))?;
        current.solver_profile.config = serde_json::from_value(serde_json::to_value(&config)
            .map_err(|error| ApiError::internal(error.to_string()))?)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        current.solver_profile.state = if config.enabled { "enabled" } else { "disabled" }.into();
        if !config.enabled { current.solver_profile.operation_samples.clear(); }
        current.solver_profile.revision = current.solver_profile.revision.wrapping_add(1);
    }
    let response = CommandResponse { accepted: true, command_id, request_id, execution_binding: None, error: None };
    if let Some(key) = command_request_key(headers) {
        let mut responses = state.current_command_responses.lock().await;
        responses.push_back((key, response.clone()));
        while responses.len() > 128 { responses.pop_front(); }
    }
    let snapshot = { state.current_live_state.read().await.as_ref().cloned() };
    if let Some(snapshot) = snapshot {
        let display_revision = state.current_display_selection.read().await.revision;
        let realtime = crate::current_live_realtime_state_from_snapshot(&state, &snapshot, display_revision).await;
        crate::publish_current_live_realtime_batch_changed(&state, &realtime, false, 0).await?;
    }
    Ok(response)
}

async fn publish_materialized_fields_under_transition(
    state: Arc<AppState>,
    headers: &HeaderMap,
    mut command: SessionCommand,
    context: &crate::types::CurrentLiveRequestContext,
) -> Result<CommandResponse, ApiError> {
    let key = command_request_key(headers);
    if let Some(key) = key.as_ref() {
        if let Some((_, response)) = state.current_command_responses.lock().await.iter()
            .find(|(cached, _)| cached == key) { return Ok(response.clone()); }
    }
    let snapshot = state.current_live_state.read().await.as_ref().cloned()
        .ok_or_else(|| ApiError::not_found("no current workspace"))?;
    crate::ensure_current_live_request_context(&snapshot, context,
        state.current_live_session_epoch.load(std::sync::atomic::Ordering::Acquire))?;
    let prepared = command.kind == "compute_fields"
        && crate::live_prepared_fields::uses_prepared_field_input(&snapshot);
    if prepared {
        crate::live_prepared_fields::disabled_reason(&snapshot).map_err(ApiError::conflict)?;
    } else if command.kind == "compute_fields" {
        command.field_materialization_requirements =
            compute_fields_materialization_requirements(&snapshot);
    }
    let energies_only = command.kind == "compute_energies";
    let requirements = command.field_materialization_requirements.clone();
    if !prepared && !energies_only && requirements.is_empty() {
        return reject_session_command_impl_with_context(state, headers, command,
            "accepted_materialization_requirements_unavailable: no trusted resolved quantity requirements are published".into(),
            None).await;
    }
    let command_id = command.command_id.clone();
    let request_id = command_request_id(headers);
    let mut next_sequence = state.current_control_next_seq.lock().await;
    let seq = next_sequence.checked_add(1).ok_or_else(|| ApiError::internal("command sequence exhausted"))?;
    command.seq = seq;
    crate::live_command_journal::mutate(&state, &snapshot, |ledger| {
        validate_runtime_command_contract(state.current_command_journal_revision.load(std::sync::atomic::Ordering::Acquire), &snapshot, ledger, &command)?;
        if ledger.iter().any(is_active_mesh_or_compute_command) {
            return Err(ApiError::conflict("A runtime or mesh command is already active."));
        }
        reserve_command_ledger_entry(ledger)?;
        ledger.push_back(TrackedCommandRecord { command, request_id: request_id.clone(),
            status: CommandLifecycleState::Accepted, dispatched_at_unix_ms: None,
            completed_at_unix_ms: None, completion_status: None, error: None });
        Ok(((), true))
    }).await?;
    *next_sequence = seq;
    drop(next_sequence);
    // Adoption may read a large CAS object. Own its completion independently
    // of the HTTP future, so a client timeout cannot strand an accepted command
    // or trigger another evaluator. The existing transition fence is reacquired
    // by the task after this request publishes its ACK and releases the fence.
    let task_state = Arc::clone(&state);
    let task_context = context.clone();
    let task_command_id = command_id.clone();
    tokio::spawn(async move {
        let outcome = if prepared {
            crate::live_prepared_fields::evaluate_and_publish(
                &task_state, &task_context, snapshot, &task_command_id,
            ).await
        } else {
            let _transition = task_state.current_live_session_transition.lock().await;
            match crate::validate_current_live_request_context(&task_state, &task_context).await {
                Ok(()) => crate::accepted_field_materialization::adopt_current_bundle(
                    &task_state, energies_only, &requirements,
                ).await,
                Err(error) => Err(error),
            }
        };
        let _transition = task_state.current_live_session_transition.lock().await;
        let result = complete_field_materialization_under_transition(
            &task_state, &task_context, &task_command_id, outcome,
        ).await;
        if let Err(error) = result {
            tracing::warn!(command_id = %task_command_id, error = %error,
                "accepted quantity adoption could not publish its terminal outcome");
        }
    });
    let response = CommandResponse { accepted: true, command_id, request_id, execution_binding: None, error: None };
    if let Some(key) = key {
        let mut responses = state.current_command_responses.lock().await;
        responses.push_back((key, response.clone()));
        while responses.len() > 128 { responses.pop_front(); }
    }
    Ok(response)
}

async fn complete_field_materialization_under_transition(
    state: &Arc<AppState>,
    context: &crate::types::CurrentLiveRequestContext,
    command_id: &str,
    outcome: Result<(), ApiError>,
) -> Result<(), ApiError> {
    let error = outcome.err().map(|error| error.message);
    let completed = error.is_none();
    let snapshot = state.current_live_state.read().await.as_ref().cloned()
        .ok_or_else(|| ApiError::not_found("no current workspace"))?;
    crate::ensure_current_live_request_context(&snapshot, context,
        state.current_live_session_epoch.load(std::sync::atomic::Ordering::Acquire))?;
    crate::live_command_journal::mutate(state, &snapshot, |ledger| {
        let record = ledger.iter_mut().find(|record| record.command.command_id == command_id)
            .ok_or_else(|| ApiError::conflict("materialization command record missing"))?;
        record.status = if completed { CommandLifecycleState::Completed } else { CommandLifecycleState::Failed };
        record.completed_at_unix_ms = Some(crate::session::unix_time_millis_now());
        record.completion_status = Some(if completed { crate::types::CommandCompletionState::Completed }
            else { crate::types::CommandCompletionState::Failed });
        record.error = error.clone();
        Ok(((), true))
    }).await?;
    let display_revision = state.current_display_selection.read().await.revision;
    let realtime = crate::current_live_realtime_state_from_snapshot(state, &snapshot, display_revision).await;
    crate::publish_current_live_realtime_batch_changed(state, &realtime, completed, 0).await
}

/// Journal a geometry-only mesh build (ADR 0074) and run it detached from the
/// HTTP request, as accepted quantity adoption does: the record is Accepted
/// before the ACK and reaches its terminal state when the mesh is published.
async fn publish_geometry_mesh_build_under_transition(
    state: Arc<AppState>,
    headers: &HeaderMap,
    mut command: SessionCommand,
    context: &crate::types::CurrentLiveRequestContext,
    transition: &tokio::sync::MutexGuard<'_, ()>,
    replay: Option<&crate::live_mesh_refinement::MeshReplay>,
) -> Result<CommandResponse, ApiError> {
    if let Some(replay) = replay {
        let cache = state.current_command_responses.lock().await;
        if let Some(response) = replay.lookup(&cache)? {
            return Ok(response);
        }
    }
    let key = replay.map(|item| item.key());
    let snapshot = state.current_live_state.read().await.as_ref().cloned()
        .ok_or_else(|| ApiError::not_found("no current workspace"))?;
    crate::ensure_current_live_request_context(&snapshot, context,
        state.current_live_session_epoch.load(std::sync::atomic::Ordering::Acquire))?;
    let mut task_scene = snapshot.scene_document.clone()
        .ok_or_else(|| ApiError::not_found("no scene document available for meshing"))?;
    let refine_quality = command.mesh_reason.as_deref() == Some("quality_threshold_refinement");
    if refine_quality {
        {
            let ledger = state.current_command_ledger.lock().await;
            validate_accepted_command_admission_against_snapshot(
                state.current_command_journal_revision.load(std::sync::atomic::Ordering::Acquire),
                &snapshot, &ledger, &command,
            )?;
            if ledger.iter().any(is_active_mesh_or_compute_command) {
                return Err(ApiError::conflict("A runtime or mesh command is already active."));
            }
        }
        let options = command.mesh_options.as_ref()
            .ok_or_else(|| ApiError::bad_request("Missing quality refinement options."))?;
        crate::live_mesh_refinement::prepare_quality_rule(&mut task_scene, &snapshot, options)?;
    } else if command.mesh_options.as_ref().is_some_and(|options|
        options.get("quality_refinement").is_some() ||
        options.get("size_fields").is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()))) {
        return Err(ApiError::bad_request("Save local size fields in an object policy before building."));
    }
    if task_scene.study.automatic_mesh.is_none() {
        if let Some(reason) = fullmag_authoring::geometry_blocks_mesh_build(
            &task_scene,
            fullmag_authoring::GeometryBackendTarget::Fem,
        ) {
            return Err(ApiError::unprocessable_with_code(
                "GEOMETRY_OBJECT_OUTSIDE_UNIVERSE",
                reason,
            ));
        }
    }
    let command_id = command.command_id.clone();
    let request_id = command_request_id(headers);
    let mut next_sequence = state.current_control_next_seq.lock().await;
    let seq = next_sequence.checked_add(1).ok_or_else(|| ApiError::internal("command sequence exhausted"))?;
    command.seq = seq;
    crate::live_command_journal::mutate(&state, &snapshot, |ledger| {
        validate_runtime_command_contract(state.current_command_journal_revision.load(std::sync::atomic::Ordering::Acquire), &snapshot, ledger, &command)?;
        if ledger.iter().any(is_active_mesh_or_compute_command) {
            return Err(ApiError::conflict("A runtime or mesh command is already active."));
        }
        reserve_command_ledger_entry(ledger)?;
        ledger.push_back(TrackedCommandRecord { command, request_id: request_id.clone(),
            status: CommandLifecycleState::Accepted, dispatched_at_unix_ms: None,
            completed_at_unix_ms: None, completion_status: None, error: None });
        Ok(((), true))
    }).await?;
    *next_sequence = seq;
    drop(next_sequence);
    // Persist the accepted record before editing the scene. The HTTP handler
    // runs this submission in its own task, even if the caller disconnects.
    if refine_quality {
        task_scene = match Box::pin(crate::commit_current_live_scene_document_for_context_under_transition_lock(
            &state, context, task_scene, transition,
        )).await {
            Ok(scene) => scene,
            Err(error) => {
                crate::live_geometry_mesh_build::finalize_geometry_mesh_build_terminal_under_transition(
                    &state, context, &command_id, false, Some(error.message.clone()),
                ).await?;
                return Err(error);
            }
        };
    }
    let build_handle = crate::live_geometry_mesh_build::begin_geometry_mesh_build_under_transition(
        &state,
        context,
        &command_id,
        task_scene.revision,
    )
    .await?;
    let task_state = Arc::clone(&state);
    let task_context = context.clone();
    let task_command_id = command_id.clone();
    // Meshing may take minutes; the session transition fence is taken only to
    // publish, so scene edits and Stop are not blocked while Gmsh runs.
    tokio::spawn(async move {
        let result = complete_geometry_mesh_build(
            &task_state,
            &task_context,
            &task_command_id,
            task_scene,
            build_handle,
        )
        .await;
        if let Err(error) = result {
            tracing::warn!(command_id = %task_command_id, error = %error,
                "geometry-only mesh build could not publish its terminal outcome");
        }
    });
    let response = CommandResponse { accepted: true, command_id, request_id, execution_binding: None, error: None };
    if let Some(key) = key {
        let mut responses = state.current_command_responses.lock().await;
        responses.push_back((key, response.clone()));
        while responses.len() > 128 { responses.pop_front(); }
    }
    Ok(response)
}

async fn complete_geometry_mesh_build(
    state: &Arc<AppState>,
    context: &crate::types::CurrentLiveRequestContext,
    command_id: &str,
    scene: SceneDocument,
    build_handle: crate::types::ActiveGeometryMeshBuildHandle,
) -> Result<(), ApiError> {
    let cancel_handle = build_handle.cancel.clone();
    let outcome = crate::live_geometry_mesh_build::build_and_publish_geometry_mesh_with_handle(
        state,
        context,
        command_id,
        scene,
        build_handle,
    )
    .await;
    let (cancelled, error_message) = match outcome {
        Ok(()) => (false, None),
        Err(error) => {
            let is_cancelled = cancel_handle.is_cancelled()
                || error.code.as_deref() == Some(crate::script::PYTHON_HELPER_CANCELLED_CODE);
            if is_cancelled {
                (true, None)
            } else {
                (false, Some(error.message))
            }
        }
    };
    let _ = crate::live_geometry_mesh_build::finish_geometry_mesh_build(
        state,
        context,
        command_id,
        cancelled,
        error_message,
    )
    .await?;
    Ok(())
}

fn fdm_grid_refresh_targets_active_fdm_lane(snapshot: &SessionStateResponse) -> bool {
    if let Some(resolved_backend) = snapshot.session.resolved_backend.as_deref() {
        return backend_label_is_fdm(resolved_backend);
    }

    if let Some(backend_kind) = snapshot
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("execution_plan"))
        .and_then(|plan| plan.get("backend_plan"))
        .and_then(|backend_plan| backend_plan.get("kind"))
    {
        return backend_kind
            .as_str()
            .is_some_and(backend_label_is_fdm);
    }

    snapshot.session.explicit_selection
        && backend_label_is_fdm(&snapshot.session.requested_backend)
}

fn backend_label_is_fdm(label: &str) -> bool {
    if is_fdm_backend_kind(label) {
        return true;
    }

    let Some((realization, backend_kind)) = label.trim().split_once('-') else {
        return false;
    };
    matches!(realization.trim().to_ascii_lowercase().as_str(), "cpu" | "gpu")
        && is_fdm_backend_kind(backend_kind)
}

fn request_has_adaptive_solver_policy(req: &StructuredCommandRequest) -> bool {
    matches!(
        req,
        StructuredCommandRequest::Run {
            solver_policy: Some(
                SolverPolicyRequest::AdaptiveMaxError { .. }
                    | SolverPolicyRequest::AdaptiveAdvanced { .. }
            ),
            ..
        } | StructuredCommandRequest::Relax {
            solver_policy: Some(
                SolverPolicyRequest::AdaptiveMaxError { .. }
                    | SolverPolicyRequest::AdaptiveAdvanced { .. }
            ),
            ..
        }
    )
}

fn validate_solver_policy_lane(
    req: &StructuredCommandRequest,
    requested_backend: &str,
    requested_device: &str,
    requested_precision: &str,
) -> Result<(), ApiError> {
    if request_has_adaptive_solver_policy(req) && requested_precision != "double" {
        return Err(ApiError::bad_request(
            "Adaptive execution is qualified only for double precision",
        ));
    }
    if request_has_adaptive_solver_policy(req)
        && requested_backend != "fem"
        && requested_device != "cpu"
    {
        return Err(ApiError::bad_request(
            "Adaptive FDM execution requires an explicit CPU device; auto/gpu may select the non-lossless CUDA ABI",
        ));
    }
    Ok(())
}

fn validate_authored_run_target(
    request: &StructuredCommandRequest,
) -> Result<(), ApiError> {
    let StructuredCommandRequest::Run { intent, until_seconds: None, .. } = request else {
        return Ok(());
    };
    if matches!(intent.target.as_ref(),
        Some(RuntimeCommandTarget::StageId { stage_id }) if !stage_id.trim().is_empty())
    {
        return Ok(());
    }
    Err(ApiError::bad_request(
        "Run requires until_seconds unless it targets an exact authored stage in an accepted Study",
    ))
}

fn validate_solver_policy_controls(req: &StructuredCommandRequest) -> Result<(), ApiError> {
    let (solver_policy, legacy_integrator, legacy_fixed, legacy_max_error) = match req {
        StructuredCommandRequest::Run {
            solver_policy,
            integrator,
            fixed_timestep,
            ..
        } => (solver_policy, integrator, fixed_timestep, &None),
        StructuredCommandRequest::Relax {
            solver_policy,
            fixed_timestep,
            max_error,
            ..
        } => (solver_policy, &None, fixed_timestep, max_error),
        _ => return Ok(()),
    };
    let Some(policy) = solver_policy else {
        return Ok(());
    };
    if legacy_integrator.is_some() || legacy_fixed.is_some() || legacy_max_error.is_some() {
        return Err(ApiError::bad_request(
            "legacy integrator/fixed_timestep/max_error controls cannot be mixed with solver_policy",
        ));
    }

    match policy {
        SolverPolicyRequest::Fixed { fix_dt, .. } => {
            require_positive_finite("solver_policy.fix_dt", *fix_dt)?;
        }
        SolverPolicyRequest::AdaptiveMaxError {
            dt_initial,
            dt_min,
            dt_max,
            max_err,
            ..
        } => {
            validate_adaptive_bounds(*dt_initial, *dt_min, *dt_max)?;
            require_positive_finite("solver_policy.max_err", *max_err)?;
        }
        SolverPolicyRequest::AdaptiveAdvanced {
            dt_initial,
            dt_min,
            dt_max,
            atol,
            rtol,
            safety,
            growth_limit,
            shrink_limit,
            max_spin_rotation,
            norm_tolerance,
            ..
        } => {
            validate_adaptive_bounds(*dt_initial, *dt_min, *dt_max)?;
            if !atol.is_finite()
                || !rtol.is_finite()
                || *atol < 0.0
                || *rtol < 0.0
                || (*atol == 0.0 && *rtol == 0.0)
            {
                return Err(ApiError::bad_request(
                    "advanced solver_policy requires finite nonnegative atol/rtol with at least one positive tolerance",
                ));
            }
            if !safety.is_finite() || *safety <= 0.0 || *safety > 1.0 {
                return Err(ApiError::bad_request(
                    "solver_policy.safety must be finite and in (0, 1]",
                ));
            }
            if !growth_limit.is_finite() || *growth_limit <= 1.0 {
                return Err(ApiError::bad_request(
                    "solver_policy.growth_limit must be finite and greater than one",
                ));
            }
            if !shrink_limit.is_finite() || *shrink_limit <= 0.0 || *shrink_limit >= 1.0 {
                return Err(ApiError::bad_request(
                    "solver_policy.shrink_limit must be finite and in (0, 1)",
                ));
            }
            for (name, value) in [
                ("solver_policy.max_spin_rotation", max_spin_rotation),
                ("solver_policy.norm_tolerance", norm_tolerance),
            ] {
                if let Some(value) = value {
                    require_positive_finite(name, *value)?;
                }
            }
        }
    }
    Ok(())
}

fn validate_adaptive_bounds(
    dt_initial: Option<f64>,
    dt_min: f64,
    dt_max: f64,
) -> Result<(), ApiError> {
    require_positive_finite("solver_policy.dt_min", dt_min)?;
    require_positive_finite("solver_policy.dt_max", dt_max)?;
    if dt_max < dt_min {
        return Err(ApiError::bad_request(
            "solver_policy.dt_max must be greater than or equal to dt_min",
        ));
    }
    if let Some(value) = dt_initial {
        require_positive_finite("solver_policy.dt_initial", value)?;
        if value < dt_min || value > dt_max {
            return Err(ApiError::bad_request(
                "solver_policy.dt_initial must lie within [dt_min, dt_max]",
            ));
        }
    }
    Ok(())
}

fn require_positive_finite(name: &str, value: f64) -> Result<(), ApiError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(ApiError::bad_request(format!(
            "{name} must be finite and greater than zero"
        )));
    }
    Ok(())
}

fn validate_relax_command_controls(req: &StructuredCommandRequest) -> Result<(), ApiError> {
    let StructuredCommandRequest::Relax {
        until_seconds,
        max_relaxation_time_s,
        max_steps,
        torque_tolerance_apm,
        torque_tolerance_t,
        torque_tolerance,
        energy_tolerance,
        energy_tolerance_j,
        relax_algorithm,
        relax_alpha,
        fixed_timestep,
        max_error,
        solver_policy,
        ..
    } = req
    else {
        return Ok(());
    };

    for (name, value) in [
        ("torque_tolerance_apm", *torque_tolerance_apm),
        ("torque_tolerance_T", *torque_tolerance_t),
        ("torque_tolerance", *torque_tolerance),
        ("energy_tolerance_j", *energy_tolerance_j),
        ("energy_tolerance", *energy_tolerance),
        ("max_relaxation_time_s", *max_relaxation_time_s),
        ("until_seconds", *until_seconds),
        ("relax_alpha", *relax_alpha),
        ("fixed_timestep", *fixed_timestep),
        ("max_error", *max_error),
    ] {
        if value.is_some_and(|value| !value.is_finite() || value <= 0.0) {
            return Err(ApiError::bad_request(format!(
                "{name} must be finite and greater than zero"
            )));
        }
    }
    if max_steps.is_some_and(|value| value == 0) {
        return Err(ApiError::bad_request("max_steps must be greater than zero"));
    }

    let torque_tolerance_t_apm = torque_tolerance_t.map(|value| value / MU0_T_PER_APM);
    if torque_tolerance_t_apm.is_some_and(|value| !value.is_finite()) {
        return Err(ApiError::bad_request(
            "torque_tolerance_T does not convert to a finite A/m value",
        ));
    }
    let torque_values_apm = [
        *torque_tolerance_apm,
        *torque_tolerance,
        torque_tolerance_t_apm,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    if torque_values_apm
        .windows(2)
        .any(|pair| !physically_equal(pair[0], pair[1]))
    {
        return Err(ApiError::bad_request(
            "torque_tolerance_apm, torque_tolerance_T, and deprecated torque_tolerance conflict",
        ));
    }

    if until_seconds.is_some()
        && max_relaxation_time_s.is_some()
        && !physically_equal(
            until_seconds.unwrap_or_default(),
            max_relaxation_time_s.unwrap_or_default(),
        )
    {
        return Err(ApiError::bad_request(
            "max_relaxation_time_s conflicts with deprecated until_seconds",
        ));
    }
    if energy_tolerance.is_some()
        && energy_tolerance_j.is_some()
        && !physically_equal(
            energy_tolerance.unwrap_or_default(),
            energy_tolerance_j.unwrap_or_default(),
        )
    {
        return Err(ApiError::bad_request(
            "energy_tolerance_j conflicts with deprecated energy_tolerance",
        ));
    }

    let is_llg = relax_algorithm.as_ref().is_none_or(|algorithm| {
        matches!(
            algorithm,
            crate::schemas::relaxation::RelaxationAlgorithm::LlgOverdamped
        )
    });
    if !is_llg
        && (until_seconds.is_some()
            || max_relaxation_time_s.is_some()
            || relax_alpha.is_some()
            || fixed_timestep.is_some()
            || max_error.is_some()
            || solver_policy.is_some())
    {
        return Err(ApiError::bad_request(
            "max_relaxation_time_s, relax_alpha, fixed_timestep, max_error, and solver_policy are valid only for llg_overdamped relaxation",
        ));
    }
    Ok(())
}

fn physically_equal(left: f64, right: f64) -> bool {
    let scale = left.abs().max(right.abs()).max(f64::MIN_POSITIVE);
    (left - right).abs() <= 16.0 * f64::EPSILON * scale
}

fn validate_runtime_command_contract(
    durable_journal_revision: u64,
    snapshot: &SessionStateResponse,
    ledger: &std::collections::VecDeque<TrackedCommandRecord>,
    command: &SessionCommand,
) -> Result<(), ApiError> {
    if matches!(
        command.kind.as_str(),
        "run" | "relax" | "solve" | "compute_fields" | "compute_energies"
    )
        && snapshot.session.status == "activating"
    {
        return Err(ApiError::conflict_with_code(
            "startup_activation_in_progress",
            "Compute commands are unavailable while startup activation is preparing the study",
        ));
    }
    validate_runtime_command_preconditions(durable_journal_revision, snapshot, ledger, command)?;

    if is_stage_control_command(command.kind.as_str()) {
        validate_stage_control_state(&snapshot, command)?;
        validate_stage_control_target(&snapshot, command)?;
    }

    if matches!(command.kind.as_str(), "remesh" | "fdm_grid_refresh") {
        if let Some(reason) = remesh_disabled_reason(Some(snapshot), ledger) {
            return Err(ApiError::conflict(reason));
        }
    } else if is_compute_command(&command.kind) {
        if has_active_unbound_accepted_compute(ledger, Some(&command.command_id)) {
            return Err(ApiError::conflict_with_code(
                "accepted_compute_preparation_in_progress",
                "An accepted Compute request is preparing its run definition. Wait for that same request to finish before submitting another Compute.",
            ));
        }
        if has_active_mesh_command(ledger) {
            return Err(ApiError::conflict("A mesh command is already active."));
        }
        if matches!(command.kind.as_str(), "solve" | "run" | "relax") && ledger.iter().any(|record| {
            record.command.kind == "compute_fields" && is_active_mesh_or_compute_command(record)
        }) {
            return Err(ApiError::conflict("Wait for Compute Fields to finish before starting the Study."));
        }
    }

    Ok(())
}

fn has_active_unbound_accepted_compute(
    ledger: &std::collections::VecDeque<TrackedCommandRecord>,
    except_command_id: Option<&str>,
) -> bool {
    ledger.iter().any(|record| {
        except_command_id != Some(record.command.command_id.as_str())
            && matches!(record.command.kind.as_str(), "run" | "relax" | "solve")
            && record.command.execution_binding.is_none()
            && is_active_mesh_or_compute_command(record)
    })
}

/// Validate an accepted command against the snapshot captured before durable
/// Run publication. The accepted path must finish this check before it can
/// bind a command to a RunIntent; the capacity probe is deliberately made on
/// a clone so a rejected command cannot leave a journal reservation behind.
fn validate_accepted_command_admission_against_snapshot(
    durable_journal_revision: u64,
    snapshot: &SessionStateResponse,
    ledger: &std::collections::VecDeque<TrackedCommandRecord>,
    command: &SessionCommand,
) -> Result<(), ApiError> {
    if command.kind == "stop" {
        // Accepted Stop is a durable task cancellation. Its run may still be
        // waiting for the explicit Compute gate or for FEM preparation, so the
        // stage-control validator is intentionally narrower than this lane.
        validate_runtime_command_preconditions(durable_journal_revision, snapshot, ledger, command)?;
        let run_status = snapshot
            .run
            .as_ref()
            .map(|run| run.status.as_str())
            .ok_or_else(|| {
                ApiError::conflict_with_code(
                    "accepted_control_run_missing",
                    "accepted Stop requires a durable live run",
                )
            })?;
        if matches!(
            run_status,
            "completed" | "succeeded" | "failed" | "cancelled" | "stopped"
        ) {
            return Err(ApiError::conflict_with_code(
                "accepted_control_run_terminal",
                format!("accepted Stop cannot target terminal run status `{run_status}`"),
            ));
        }
    } else {
        validate_runtime_command_contract(durable_journal_revision, snapshot, ledger, command)?;
    }
    let mut capacity_probe = ledger.clone();
    reserve_command_ledger_entry(&mut capacity_probe)?;
    Ok(())
}

pub(crate) fn validate_command_domain_precondition(
    snapshot: &SessionStateResponse,
    expected: Option<&str>,
) -> Result<(), ApiError> {
    if expected.is_some_and(|expected| expected != domain_generation_id(snapshot)) {
        return Err(ApiError::conflict_with_code(
            "command_domain_generation_changed",
            "The domain changed after the command was requested. Review the current mesh or grid and run again.",
        ));
    }
    Ok(())
}

fn validate_runtime_command_preconditions(
    durable_journal_revision: u64,
    snapshot: &SessionStateResponse,
    ledger: &std::collections::VecDeque<TrackedCommandRecord>,
    command: &SessionCommand,
) -> Result<(), ApiError> {
    if let Some(precondition) = command.precondition.as_ref() {
        if let Some(expected) = precondition.current_run.as_ref() {
            let expected = match expected {
                RuntimeCommandRunPrecondition::None => None,
                RuntimeCommandRunPrecondition::Run { run_id } => Some(run_id.as_str()),
            };
            let actual = snapshot.run.as_ref().map(|run| run.run_id.as_str());
            if actual != expected {
                return Err(ApiError::conflict_with_code(
                    "command_current_run_changed",
                    "The current run changed after the command was requested. Review the current source and run again.",
                ));
            }
        }

        let runtime_state = runtime_state_for_command_validation(&snapshot);
        if precondition
            .runtime_state
            .as_deref()
            .is_some_and(|expected| expected != runtime_state.as_str())
        {
            return Err(ApiError::conflict(format!(
                "runtime_state precondition failed: expected {}, got {}",
                precondition.runtime_state.as_deref().unwrap_or_default(),
                runtime_state
            )));
        }

        if let Some(expected) = precondition.stage_execution_revision {
            if snapshot.stage_execution.is_none() || snapshot.state_version != expected {
                return Err(ApiError::conflict(format!(
                    "stage_execution_revision precondition failed: expected {}, got {}",
                    expected,
                    if snapshot.stage_execution.is_some() {
                        snapshot.state_version
                    } else {
                        0
                    }
                )));
            }
        }

        if let Some(expected) = precondition.mesh_revision {
            if snapshot.mesh_revision != expected {
                return Err(ApiError::conflict(format!(
                    "mesh_revision precondition failed: expected {}, got {}",
                    expected, snapshot.mesh_revision
                )));
            }
        }

        validate_command_domain_precondition(snapshot, precondition.domain_generation_id.as_deref())?;

        let region_revisions = snapshot.region_realization_revisions;
        for (name, expected, actual) in [
            (
                "region_topology_revision",
                precondition.region_topology_revision,
                region_revisions.topology,
            ),
            (
                "region_membership_revision",
                precondition.region_membership_revision,
                region_revisions.membership,
            ),
            (
                "region_coefficients_revision",
                precondition.region_coefficients_revision,
                region_revisions.coefficients,
            ),
            (
                "region_initial_state_revision",
                precondition.region_initial_state_revision,
                region_revisions.initial_state,
            ),
        ] {
            if let Some(expected) = expected {
                if actual != expected {
                    return Err(ApiError::conflict(format!(
                        "{name} precondition failed: expected {expected}, got {actual}"
                    )));
                }
            }
        }

        if let Some(expected) = precondition.scene_revision {
            let actual = snapshot.scene_document.as_ref().map(|scene| scene.revision);
            if actual != Some(expected) {
                return Err(ApiError::conflict(format!(
                    "scene_revision precondition failed: expected {}, got {}",
                    expected,
                    actual
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "missing".to_string())
                )));
            }
        }

        if let Some(expected) = precondition.command_revision {
            let actual = crate::session::command_ledger_revisions(ledger, durable_journal_revision).commands_revision;
            if actual != expected {
                return Err(ApiError::conflict(format!(
                    "command_revision precondition failed: expected {}, got {}",
                    expected, actual
                )));
            }
        }
    }
    Ok(())
}

/// Validate the command journal admission before an accepted RunIntent is
/// committed. The accepted path holds the session transition fence while it
/// calls this helper and performs durable publication, so a full ledger or a
/// stale mesh/compute precondition cannot leave an executable orphan run.
pub(crate) async fn validate_accepted_command_admission(
    state: &Arc<AppState>,
    context: &crate::types::CurrentLiveRequestContext,
    command: &SessionCommand,
) -> Result<(), ApiError> {
    accepted_command_admission_snapshot(state, context, command)
        .await
        .map(|_| ())
}

/// Capture and validate the immutable live snapshot used to admit an accepted
/// command. Callers that perform an accepted preparation outside the transition
/// fence retain this snapshot so completion cannot re-interpret its optimistic
/// preconditions against the preparation's newly published mesh revisions.
pub(crate) async fn accepted_command_admission_snapshot(
    state: &Arc<AppState>,
    context: &crate::types::CurrentLiveRequestContext,
    command: &SessionCommand,
) -> Result<SessionStateResponse, ApiError> {
    let current = state.current_live_state.read().await;
    let snapshot = current
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;
    let ledger = state.current_command_ledger.lock().await;
    validate_accepted_command_admission_against_snapshot(state.current_command_journal_revision.load(std::sync::atomic::Ordering::Acquire), snapshot, &ledger, command)?;
    Ok(snapshot.clone())
}

fn accepted_compute_preparation_snapshot(
    command_id: &str,
    revision: u64,
    started_at_unix_ms: u64,
) -> crate::types::SimulationPreparationSnapshot {
    use crate::types::{
        SimulationPreparationLogEntrySnapshot, SimulationPreparationSnapshot,
        SimulationPreparationStageSnapshot,
    };

    const STAGES: [(&str, &str); 9] = [
        ("runtime_startup", "Runtime startup"),
            ("script_materialization", "Accepted Compute preparation"),
        ("validation", "Validation"),
        ("planning", "Planning"),
        ("domain_preparation", "Domain preparation"),
        ("meshing", "Meshing"),
        ("mesh_postprocessing", "Mesh postprocessing"),
        ("solver_initialization", "Solver initialization"),
        ("ready", "Ready"),
    ];
    let active_stage_id = "script_materialization";
    let stages = STAGES
        .into_iter()
        .map(|(id, label)| {
            let active = id == active_stage_id;
            let skipped = id == "runtime_startup";
            SimulationPreparationStageSnapshot {
                id: id.into(),
                label: label.into(),
                detail: if active {
                    "Exporting the canonical scene and materializing geometry assets. Compute remains held; the solver has not started.".into()
                } else if skipped {
                    "The existing live API session is already running; this request does not start a new runtime.".into()
                } else {
                    "This stage has not started; no completion or progress evidence is available yet.".into()
                },
                status: if active {
                    "active".into()
                } else if skipped {
                    "skipped".into()
                } else {
                    "pending".into()
                },
                started_at_unix_ms: active.then_some(started_at_unix_ms),
                completed_at_unix_ms: None,
                duration_ms: None,
                clock_adjustment: None,
                progress_percent: None,
                progress_label: None,
            }
        })
        .collect();
    SimulationPreparationSnapshot {
        preparation_id: format!("live-command-{command_id}"),
        revision,
        status: "running".into(),
        active_stage_id: Some(active_stage_id.into()),
        started_at_unix_ms,
        completed_at_unix_ms: None,
        stages,
        log_tail: vec![SimulationPreparationLogEntrySnapshot {
            timestamp_unix_ms: started_at_unix_ms,
            level: "info".into(),
            stage_id: active_stage_id.into(),
            message: "Accepted Compute is preparing the canonical scene and geometry assets. The run is held and the solver has not started.".into(),
        }],
        failure: None,
    }
}

fn accepted_compute_preparation_failure(
    preparation: &crate::types::SimulationPreparationSnapshot,
    error: &ApiError,
    completed_at_unix_ms: u64,
) -> crate::types::SimulationPreparationSnapshot {
    use crate::types::{
        SimulationPreparationFailureSnapshot, SimulationPreparationLogEntrySnapshot,
    };

    let mut preparation = preparation.clone();
    preparation.revision = preparation.revision.saturating_add(1).max(1);
    preparation.status = "failed".into();
    preparation.active_stage_id = None;
    preparation.completed_at_unix_ms = Some(completed_at_unix_ms);
    if let Some(stage) = preparation
        .stages
        .iter_mut()
        .find(|stage| stage.id == "script_materialization")
    {
        stage.status = "failed".into();
        stage.completed_at_unix_ms = Some(completed_at_unix_ms);
        stage.duration_ms = stage
            .started_at_unix_ms
            .and_then(|started| completed_at_unix_ms.checked_sub(started));
        stage.detail = "Canonical scene or geometry asset preparation failed; the solver was not started.".into();
    }
    let error_code = error
        .code
        .as_deref()
        .unwrap_or("accepted_compute_preparation_failed")
        .chars()
        .take(128)
        .collect::<String>();
    let summary = "Compute preparation failed. The solver was not started.".to_string();
    let detail = error.message.chars().take(1024).collect::<String>();
    preparation.log_tail.push(SimulationPreparationLogEntrySnapshot {
        timestamp_unix_ms: completed_at_unix_ms,
        level: "error".into(),
        stage_id: "script_materialization".into(),
        message: detail.clone(),
    });
    if preparation.log_tail.len() > 200 {
        preparation.log_tail.drain(..preparation.log_tail.len() - 200);
    }
    preparation.failure = Some(SimulationPreparationFailureSnapshot {
        error_code,
        summary,
        detail: Some(detail),
        stage_id: "script_materialization".into(),
        diagnostics_correlation_id: None,
    });
    preparation
}

/// Complete the aggregate accepted-Compute preparation projection. This path
/// does not emit per-stage telemetry, so stages other than script
/// materialization are explicitly marked skipped rather than assigned
/// invented progress or timings.
pub(crate) fn complete_accepted_compute_preparation_in_snapshot(
    snapshot: &mut SessionStateResponse,
    command_id: &str,
    completed_at_unix_ms: u64,
) -> bool {
    use crate::types::SimulationPreparationLogEntrySnapshot;

    let Some(preparation) = snapshot.simulation_preparation.as_mut() else {
        return false;
    };
    if preparation.preparation_id != format!("live-command-{command_id}")
        || preparation.status != "running"
    {
        return false;
    }
    let revision = snapshot.simulation_preparation_revision.saturating_add(1).max(1);
    preparation.revision = revision;
    preparation.status = "ready".into();
    preparation.active_stage_id = None;
    preparation.completed_at_unix_ms = Some(completed_at_unix_ms);
    for stage in &mut preparation.stages {
        match stage.id.as_str() {
            "script_materialization" => {
                stage.status = "completed".into();
                stage.completed_at_unix_ms = Some(completed_at_unix_ms);
                stage.duration_ms = stage
                    .started_at_unix_ms
                    .and_then(|started| completed_at_unix_ms.checked_sub(started));
                stage.detail = "Accepted run definition and geometry assets were prepared as one aggregate operation; no separate stage progress is emitted.".into();
            }
            "runtime_startup" => {
                stage.status = "skipped".into();
                stage.detail = "The existing live API session was already running; no runtime restart was requested.".into();
            }
            "ready" => {
                stage.status = "completed".into();
                stage.started_at_unix_ms.get_or_insert(completed_at_unix_ms);
                stage.completed_at_unix_ms = Some(completed_at_unix_ms);
                stage.duration_ms = Some(0);
                stage.detail = "The accepted RunIntent is durable. Solver progress is reported by the run resources.".into();
            }
            "solver_initialization" => {
                stage.status = "skipped".into();
                stage.detail = "This resource reports run preparation; solver initialization and execution are reported separately.".into();
            }
            _ => {
                stage.status = "skipped".into();
                stage.detail = "No separate stage timing or progress is emitted for accepted Compute preparation.".into();
            }
        }
        stage.progress_percent = None;
        stage.progress_label = None;
    }
    preparation.log_tail.push(SimulationPreparationLogEntrySnapshot {
        timestamp_unix_ms: completed_at_unix_ms,
        level: "info".into(),
        stage_id: "ready".into(),
        message: "Accepted run preparation completed. Solver progress is reported separately.".into(),
    });
    if preparation.log_tail.len() > 200 {
        preparation.log_tail.drain(..preparation.log_tail.len() - 200);
    }
    snapshot.simulation_preparation_revision = revision;
    true
}

/// Mark a reserved accepted Compute failed while the caller owns the session
/// transition. A replacement session is never updated with the old request's
/// preparation or journal outcome.
pub(crate) async fn fail_accepted_compute_preparation_under_transition(
    state: &Arc<AppState>,
    command: &SessionCommand,
    context: &crate::types::CurrentLiveRequestContext,
    receipt: Option<&fullmag_session::LiveComputeRequestReceipt>,
    error: &ApiError,
) {
    {
        let mut pending = state.current_live_compute_preparations.lock().await;
        if let Some(receipt) = receipt {
            if pending.get(&receipt.key_sha256).is_some_and(|entry| {
                entry.command_id == command.command_id
                    && entry.session_id == context.session_id
                    && entry.session_epoch == context.session_epoch
            }) {
                pending.remove(&receipt.key_sha256);
            }
        }
    }

    let mut realtime_snapshot = None;
    {
        let mut current = state.current_live_state.write().await;
        let Some(snapshot) = current.as_mut() else {
            return;
        };
        if crate::ensure_current_live_request_context(
            snapshot,
            context,
            state
                .current_live_session_epoch
                .load(std::sync::atomic::Ordering::Acquire),
        )
        .is_err()
        {
            return;
        }
        let Some(preparation) = snapshot
            .simulation_preparation
            .as_ref()
            .filter(|preparation| {
                preparation.preparation_id == format!("live-command-{}", command.command_id)
                    && preparation.status == "running"
            })
            .cloned()
        else {
            drop(current);
            let _ = mark_reserved_preparation_command_terminal_if_current(
                state,
                context,
                &command.command_id,
                crate::types::CommandCompletionState::Failed,
                &error.message,
            )
            .await;
            return;
        };
        let failed = accepted_compute_preparation_failure(
            &preparation,
            error,
            u64::try_from(crate::session::unix_time_millis_now()).unwrap_or(u64::MAX),
        );
        if crate::session::apply_current_live_snapshot(
            snapshot,
            CurrentLiveSnapshotRequest {
                session_id: context.session_id.clone(),
                session: None,
                session_status: None,
                metadata: None,
                mesh_workspace: None,
                stage_execution: None,
                simulation_preparation: Some(failed),
                run: None,
                live_state: None,
                frozen_spins_runtime_status: None,
                coupled_checkpoint: None,
                latest_scalar_row: None,
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .is_ok()
        {
            realtime_snapshot = current.as_ref().cloned();
        }
    }

    let _ = mark_reserved_preparation_command_terminal_if_current(
        state,
        context,
        &command.command_id,
        crate::types::CommandCompletionState::Failed,
        &error.message,
    )
    .await;
    if let Some(snapshot) = realtime_snapshot {
        let display_revision = state.current_display_selection.read().await.revision;
        let realtime =
            crate::current_live_realtime_state_from_snapshot(state, &snapshot, display_revision)
                .await;
        if let Err(publish_error) =
            crate::publish_current_live_realtime_batch_changed(state, &realtime, false, 0).await
        {
            tracing::warn!(command_id = %command.command_id, error = %publish_error,
                "failed to publish accepted Compute preparation failure status");
        }
    }
}

/// Bind the command journal reservation to its already committed RunIntent.
/// The reservation's sequence and request identity are preserved.
pub(crate) async fn publish_reserved_accepted_compute_command_under_transition(
    state: Arc<AppState>,
    command: SessionCommand,
    context: &crate::types::CurrentLiveRequestContext,
) -> Result<CommandResponse, ApiError> {
    let current = state.current_live_state.read().await;
    let snapshot = current
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;
    let binding = command.execution_binding.clone().ok_or_else(|| {
        ApiError::internal("accepted Compute command is missing its execution binding")
    })?;
    if !matches!(command.target.as_ref(), Some(RuntimeCommandTarget::Run { run_id: Some(run_id) }) if run_id == &binding.run_id)
        || snapshot.session.run_id != binding.run_id
    {
        return Err(ApiError::conflict_with_code(
            "accepted_compute_preparation_run_changed",
            "The current run no longer matches the accepted Compute reservation.",
        ));
    }
    let request_id = crate::live_command_journal::mutate(state.as_ref(), snapshot, |ledger| {
        let Some(record) = ledger
            .iter_mut()
            .find(|record| record.command.command_id == command.command_id)
        else {
            return Err(ApiError::conflict_with_code(
                "accepted_compute_preparation_reservation_missing",
                "The accepted Compute reservation is no longer available for RunIntent binding.",
            ));
        };
        if record.status != CommandLifecycleState::Accepted
            || record.command.execution_binding.is_some()
        {
            return Err(ApiError::conflict_with_code(
                "accepted_compute_preparation_reservation_changed",
                "The accepted Compute reservation changed before RunIntent binding.",
            ));
        }
        let seq = record.command.seq;
        let request_id = record.request_id.clone();
        let mut bound = command.clone();
        bound.seq = seq;
        record.command = bound;
        Ok((request_id, true))
    })
    .await?;
    drop(current);
    let response = CommandResponse {
        accepted: true,
        command_id: command.command_id,
        request_id,
        execution_binding: command.execution_binding,
        error: None,
    };
    if let Some(snapshot) = state.current_live_state.read().await.as_ref().cloned() {
        let display_revision = state.current_display_selection.read().await.revision;
        let realtime =
            crate::current_live_realtime_state_from_snapshot(&state, &snapshot, display_revision)
                .await;
        crate::publish_current_live_realtime_batch_changed(&state, &realtime, false, 0).await?;
    }
    Ok(response)
}

/// Reserve the accepted command and expose the existing preparation resource
/// before the expensive canonical-scene export. The caller holds the session
/// transition fence, which remains the admission boundary through this write.
pub(crate) async fn reserve_accepted_compute_preparation_under_transition(
    state: &Arc<AppState>,
    headers: &HeaderMap,
    command: &SessionCommand,
    context: &crate::types::CurrentLiveRequestContext,
    request_receipt: Option<&fullmag_session::LiveComputeRequestReceipt>,
) -> Result<u64, ApiError> {
    let journal_revision_before = state
        .current_command_journal_revision
        .load(std::sync::atomic::Ordering::Acquire);
    let snapshot = {
        let current = state.current_live_state.read().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            context,
            state
                .current_live_session_epoch
                .load(std::sync::atomic::Ordering::Acquire),
        )?;
        snapshot.clone()
    };

    if let Some(receipt) = request_receipt {
        if receipt.command_id != command.command_id {
            return Err(ApiError::conflict_with_code(
                "live_compute_request_command_mismatch",
                "The accepted Compute request receipt is bound to a different command.",
            ));
        }
        if state
            .current_live_compute_preparations
            .lock()
            .await
            .contains_key(&receipt.key_sha256)
        {
            return Err(ApiError::conflict_with_code(
                "accepted_compute_preparation_in_progress",
                "This idempotent Compute request is already being prepared.",
            ));
        }
    }

    let mut next_sequence = state.current_control_next_seq.lock().await;
    let seq = next_sequence
        .checked_add(1)
        .ok_or_else(|| ApiError::internal("current command sequence exhausted"))?;
    let mut accepted = command.clone();
    accepted.seq = seq;
    let request_id = command_request_id(headers);
    crate::live_command_journal::mutate(state, &snapshot, |ledger| {
        validate_accepted_command_admission_against_snapshot(
            journal_revision_before,
            &snapshot,
            ledger,
            command,
        )?;
        reserve_command_ledger_entry(ledger)?;
        ledger.push_back(TrackedCommandRecord {
            command: accepted,
            request_id: request_id.clone(),
            status: CommandLifecycleState::Accepted,
            dispatched_at_unix_ms: None,
            completed_at_unix_ms: None,
            completion_status: None,
            error: None,
        });
        Ok(((), true))
    })
    .await?;
    *next_sequence = seq;
    drop(next_sequence);

    if let Some(receipt) = request_receipt {
        state.current_live_compute_preparations.lock().await.insert(
            receipt.key_sha256.clone(),
            crate::types::PendingLiveComputePreparation {
                request_sha256: receipt.request_sha256.clone(),
                command_id: command.command_id.clone(),
                request_id: receipt.request_id.clone(),
                session_id: context.session_id.clone(),
                session_epoch: context.session_epoch,
            },
        );
    }

    let started_at_unix_ms =
        u64::try_from(crate::session::unix_time_millis_now()).unwrap_or(u64::MAX);
    let realtime_snapshot = async {
        let mut current = state.current_live_state.write().await;
        match current.as_mut() {
            None => Err(ApiError::not_found("no active local live workspace")),
            Some(snapshot) => {
                crate::ensure_current_live_request_context(
                    snapshot,
                    context,
                    state
                        .current_live_session_epoch
                        .load(std::sync::atomic::Ordering::Acquire),
                )?;
                let preparation = accepted_compute_preparation_snapshot(
                    &command.command_id,
                    snapshot
                        .simulation_preparation_revision
                        .saturating_add(1)
                        .max(1),
                    started_at_unix_ms,
                );
                crate::session::apply_current_live_snapshot(
                    snapshot,
                    CurrentLiveSnapshotRequest {
                        session_id: context.session_id.clone(),
                        session: None,
                        session_status: None,
                        metadata: None,
                        mesh_workspace: None,
                        stage_execution: None,
                        simulation_preparation: Some(preparation),
                        run: None,
                        live_state: None,
                        frozen_spins_runtime_status: None,
                        coupled_checkpoint: None,
                        latest_scalar_row: None,
                        latest_fields: None,
                        replace_latest_fields: false,
                        field_generation: None,
                        preview_fields: None,
                        clear_preview_cache: false,
                        engine_log: None,
                        solver_profile: None,
                        fem_mesh: None,
                    },
                )
                ?;
                current
                    .as_ref()
                    .cloned()
                    .ok_or_else(|| ApiError::not_found("no active local live workspace"))
            }
        }
    }
    .await;
    let realtime_snapshot = match realtime_snapshot {
        Ok(snapshot) => Some(snapshot),
        Err(error) => {
            fail_accepted_compute_preparation_under_transition(
                state,
                command,
                context,
                request_receipt,
                &error,
            )
            .await;
            return Err(error);
        }
    };
    if let Some(snapshot) = realtime_snapshot {
        let display_revision = state.current_display_selection.read().await.revision;
        let realtime =
            crate::current_live_realtime_state_from_snapshot(state, &snapshot, display_revision)
                .await;
        if let Err(error) =
            crate::publish_current_live_realtime_batch_changed(state, &realtime, false, 0).await
        {
            tracing::warn!(command_id = %command.command_id, error = %error,
                "failed to publish accepted Compute preparation status");
        }
    }
    Ok(journal_revision_before)
}

/// Revalidate every mutable admission input after preparation has run without
/// the session fence. The candidate RunIntent cannot commit if the scene,
/// independent region products, mesh, live run, or command journal moved.
pub(crate) async fn validate_accepted_compute_preparation_commit(
    state: &Arc<AppState>,
    command: &SessionCommand,
    context: &crate::types::CurrentLiveRequestContext,
    admission_snapshot: &SessionStateResponse,
    journal_revision_before: u64,
) -> Result<(), ApiError> {
    let current = state.current_live_state.read().await;
    let snapshot = current
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;
    if snapshot.scene_document != admission_snapshot.scene_document
        || snapshot.session.status != admission_snapshot.session.status
        || snapshot.session.run_id != admission_snapshot.session.run_id
        || snapshot.run.as_ref().map(|run| (&run.run_id, &run.status, run.total_steps))
            != admission_snapshot
                .run
                .as_ref()
                .map(|run| (&run.run_id, &run.status, run.total_steps))
        || snapshot.stage_execution != admission_snapshot.stage_execution
        || snapshot.mesh_revision != admission_snapshot.mesh_revision
        || snapshot.mesh_build_revision != admission_snapshot.mesh_build_revision
        || snapshot.region_realization_revisions != admission_snapshot.region_realization_revisions
        || snapshot.applied_script != admission_snapshot.applied_script
        || snapshot.mesh_workspace != admission_snapshot.mesh_workspace
        || snapshot.simulation_preparation_revision
            != admission_snapshot.simulation_preparation_revision.saturating_add(1).max(1)
        || snapshot.simulation_preparation.as_ref().is_none_or(|preparation| {
            preparation.preparation_id != format!("live-command-{}", command.command_id)
                || preparation.status != "running"
        })
        || domain_generation_id(snapshot) != domain_generation_id(admission_snapshot)
    {
        return Err(ApiError::conflict_with_code(
            "accepted_compute_preparation_inputs_changed",
            "The authored scene, region realization, or mesh changed while Compute was preparing. Review the current model and submit Compute again.",
        ));
    }

    let expected_journal_revision = journal_revision_before
        .checked_add(1)
        .ok_or_else(|| ApiError::internal("live command journal revision exhausted"))?;
    if state
        .current_command_journal_revision
        .load(std::sync::atomic::Ordering::Acquire)
        != expected_journal_revision
    {
        return Err(ApiError::conflict_with_code(
            "accepted_compute_preparation_journal_changed",
            "Another runtime command changed the accepted Compute admission while preparation was running. Submit Compute again after reviewing the current command state.",
        ));
    }

    let ledger = state.current_command_ledger.lock().await;
    let Some(reservation) = ledger
        .iter()
        .find(|record| record.command.command_id == command.command_id)
    else {
        return Err(ApiError::conflict_with_code(
            "accepted_compute_preparation_reservation_missing",
            "The accepted Compute preparation reservation is no longer available.",
        ));
    };
    if reservation.status != CommandLifecycleState::Accepted
        || reservation.command.execution_binding.is_some()
    {
        return Err(ApiError::conflict_with_code(
            "accepted_compute_preparation_reservation_changed",
            "The accepted Compute preparation reservation changed before RunIntent commit.",
        ));
    }
    let mut admission_ledger = ledger.clone();
    admission_ledger.retain(|record| record.command.command_id != command.command_id);
    validate_runtime_command_contract(
        journal_revision_before,
        snapshot,
        &admission_ledger,
        command,
    )
}

async fn attach_frozen_spins_runtime_plan_binding(
    state: &Arc<AppState>,
    command: &mut SessionCommand,
) -> Result<(), ApiError> {
    if !matches!(
        command.kind.as_str(),
        "run" | "relax" | "solve" | "apply_frozen_spins"
    ) {
        return Ok(());
    }

    let (scene, source_state_revision) = {
        let guard = state.current_live_state.read().await;
        let Some(snapshot) = guard.as_ref() else {
            return Ok(());
        };
        let Some(scene) = snapshot.scene_document.clone() else {
            return Ok(());
        };
        (scene, snapshot.field_quantity_revisions.get("m").copied())
    };

    let precondition = command.precondition.get_or_insert_with(Default::default);
    if let Some(expected) = precondition.scene_revision {
        if expected != scene.revision {
            return Err(ApiError::conflict(format!(
                "scene_revision precondition failed while binding frozen spins: expected {expected}, got {}",
                scene.revision
            )));
        }
    } else {
        precondition.scene_revision = Some(scene.revision);
    }

    command.frozen_spins_runtime_plan_binding = Some(fullmag_ir::FrozenSpinsRuntimePlanBindingIR {
        schema_version: fullmag_ir::FROZEN_SPINS_RUNTIME_PLAN_BINDING_SCHEMA_VERSION.to_string(),
        launch_command_id: command.command_id.clone(),
        source_scene_revision: scene.revision,
        source_state_revision,
        selection_definitions: scene.selections,
        magnetization_constraints: scene.magnetization_constraints,
    });
    Ok(())
}

pub(crate) async fn enqueue_frozen_spins_runtime_replan_if_running_with_context(
    state: &Arc<AppState>,
    context: &crate::types::CurrentLiveRequestContext,
    source_scene_revision: u64,
) -> Result<Option<String>, ApiError> {
    enqueue_frozen_spins_runtime_replan_if_running_inner(
        state,
        source_scene_revision,
        Some(context),
    )
    .await
}

async fn enqueue_frozen_spins_runtime_replan_if_running_inner(
    state: &Arc<AppState>,
    source_scene_revision: u64,
    context: Option<&crate::types::CurrentLiveRequestContext>,
) -> Result<Option<String>, ApiError> {
    if let Some(context) = context {
        crate::validate_current_live_request_context(state, context).await?;
    }
    let is_running = state
        .current_live_state
        .read()
        .await
        .as_ref()
        .is_some_and(|snapshot| {
            if let Some(context) = context {
                if crate::ensure_current_live_request_context(
                    snapshot,
                    context,
                    state
                        .current_live_session_epoch
                        .load(std::sync::atomic::Ordering::Acquire),
                )
                .is_err()
                {
                    return false;
                }
            }
            runtime_state_for_command_validation(snapshot) == "running"
        });
    if !is_running {
        if let Some(context) = context {
            crate::validate_current_live_request_context(state, context).await?;
        }
        return Ok(None);
    }

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let command_id = format!("fm-frozen-replan-{}", uuid::Uuid::new_v4());
    let mut command = new_session_command(command_id.clone(), "apply_frozen_spins", now);
    command.target = Some(RuntimeCommandTarget::CurrentStage { stage_id: None });
    command.reason = Some("frozen_spins_authoring_commit".to_string());
    command.precondition = Some(RuntimeCommandPrecondition {
        scene_revision: Some(source_scene_revision),
        runtime_state: Some("running".to_string()),
        ..Default::default()
    });

    if let Err(error) = attach_frozen_spins_runtime_plan_binding(state, &mut command).await {
        eprintln!(
            "[fullmag-api] frozen spins runtime replan was not queued: {}",
            error.message
        );
        return Ok(None);
    }
    if let Some(context) = context {
        crate::validate_current_live_request_context(state, context).await?;
    }
    let headers = HeaderMap::new();
    let enqueue_result = if let Some(context) = context {
        enqueue_session_command_impl_with_context(
            Arc::clone(state),
            &headers,
            command,
            Some(context),
        )
        .await
    } else {
        enqueue_session_command_impl(Arc::clone(state), &headers, command).await
    };
    match enqueue_result {
        Ok(response) => Ok(Some(response.command_id)),
        Err(error) => {
            if context.is_some() && error.message == "request_context_stale" {
                return Err(error);
            }
            let was_queued = state
                .current_command_ledger
                .lock()
                .await
                .iter()
                .any(|record| record.command.command_id == command_id);
            eprintln!(
                "[fullmag-api] frozen spins runtime replan publication warning: {}",
                error.message
            );
            Ok(was_queued.then_some(command_id))
        }
    }
}

fn is_stage_control_command(kind: &str) -> bool {
    matches!(kind, "pause" | "resume" | "stop" | "skip")
}

fn validate_stage_control_state(
    snapshot: &crate::types::SessionStateResponse,
    command: &SessionCommand,
) -> Result<(), ApiError> {
    let runtime_state = runtime_state_for_command_validation(snapshot);
    let allowed = match command.kind.as_str() {
        "pause" => runtime_state == "running",
        "resume" => runtime_state == "paused",
        "stop" => runtime_state == "running" || runtime_state == "paused",
        "skip" => runtime_state == "running" || runtime_state == "paused",
        _ => true,
    };
    if !allowed {
        return Err(ApiError::conflict(format!(
            "{} command requires a compatible runtime state; got {}",
            command.kind, runtime_state
        )));
    }

    if command.kind == "skip" && active_stage_index(snapshot).is_none() {
        return Err(ApiError::conflict(
            "skip command requires an active stage target",
        ));
    }

    Ok(())
}

fn validate_stage_control_target(
    snapshot: &crate::types::SessionStateResponse,
    command: &SessionCommand,
) -> Result<(), ApiError> {
    let active_index = active_stage_index(snapshot);
    let Some(target) = command.target.as_ref() else {
        return Ok(());
    };

    match target {
        RuntimeCommandTarget::CurrentStage { stage_id } => {
            validate_current_stage_target(snapshot, active_index, stage_id.as_deref())
        }
        RuntimeCommandTarget::StageIndex { stage_index } => {
            validate_stage_index_target(active_index, *stage_index)
        }
        RuntimeCommandTarget::StageId { stage_id } => {
            validate_current_stage_target(snapshot, active_index, Some(stage_id.as_str()))
        }
        RuntimeCommandTarget::Study
        | RuntimeCommandTarget::Run { .. }
        | RuntimeCommandTarget::CommandId { .. } => Err(ApiError::conflict(format!(
            "{} command target must reference the active stage",
            command.kind
        ))),
    }
}

fn validate_current_stage_target(
    snapshot: &SessionStateResponse,
    active_index: Option<usize>,
    stage_id: Option<&str>,
) -> Result<(), ApiError> {
    let Some(active_index) = active_index else {
        return Err(ApiError::conflict(
            "stage control command requires an active stage",
        ));
    };
    if let Some(stage_id) = stage_id {
        let expected = snapshot.stage_execution.as_ref()
            .and_then(|execution| execution.stages.get(active_index))
            .and_then(|stage| stage.stage_id.clone())
            .unwrap_or_else(|| stage_id_for_command_validation(active_index));
        if stage_id != expected {
            return Err(ApiError::conflict(format!(
                "stage target mismatch: expected {}, got {}",
                expected, stage_id
            )));
        }
    }
    Ok(())
}

fn validate_stage_index_target(
    active_index: Option<usize>,
    requested_index: u32,
) -> Result<(), ApiError> {
    let Some(active_index) = active_index else {
        return Err(ApiError::conflict(
            "stage control command requires an active stage",
        ));
    };
    if active_index as u32 != requested_index {
        return Err(ApiError::conflict(format!(
            "stage target mismatch: expected stage_index {}, got {}",
            active_index, requested_index
        )));
    }
    Ok(())
}

fn active_stage_index(snapshot: &crate::types::SessionStateResponse) -> Option<usize> {
    snapshot
        .stage_execution
        .as_ref()
        .and_then(|stage| stage.active_stage_index)
}

fn runtime_state_for_command_validation(snapshot: &crate::types::SessionStateResponse) -> String {
    effective_runtime_status_code(snapshot)
}

fn stage_id_for_command_validation(index: usize) -> String {
    format!("stage-{index:03}")
}

async fn validate_authoring_gate_for_command_with_context(
    state: &Arc<AppState>,
    req: &StructuredCommandRequest,
    context: Option<&crate::types::CurrentLiveRequestContext>,
) -> Result<Option<(SceneDocument, GeometryRealizationSnapshot)>, ApiError> {
    let should_check_mesh = matches!(
        req,
        StructuredCommandRequest::MeshBuild { .. }
            | StructuredCommandRequest::FdmGridRefresh { .. }
    );
    let should_check_run = matches!(
        req,
        StructuredCommandRequest::Run { .. }
            | StructuredCommandRequest::Relax { .. }
            | StructuredCommandRequest::Solve { .. }
            | StructuredCommandRequest::ComputeFields { .. }
            | StructuredCommandRequest::ComputeEnergies { .. }
    );
    if !should_check_mesh && !should_check_run {
        return Ok(None);
    }
    // Mesh admission must inspect only the already-materialized canonical
    // scene. Loading a script here mutates the live snapshot before runtime
    // admission, so a rejected paused/active remesh would no longer be
    // side-effect free and a missing-scene FDM refresh could be admitted from
    // an unrelated script path.
    let scene = if should_check_mesh {
        current_materialized_authoring_scene_with_context(state, context).await?
    } else {
        current_authoring_gate_scene_with_context(state, context).await?
    };
    let Some(scene) = scene else {
        return Ok(None);
    };
    let backend_target = GeometryBackendTarget::from_scene(&scene);
    if should_check_mesh {
        let realization = realize_geometry_scene(&scene, backend_target);
        // A blocked realization may be blocked for Compute only (missing
        // material or initial state); meshing needs geometry alone (ADR 0074).
        if let Some(diagnostic) = realization
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.blocks.iter().any(|block| block == "build_mesh"))
        {
            return Err(ApiError::bad_request(diagnostic.message.clone()));
        }
        return Ok(Some((scene, realization)));
    }
    for object in fullmag_authoring::scene_solve_objects(&scene) {
        fullmag_authoring::resolve_scene_object_solve_material(&scene, object)
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
    }
    if let Some(reason) = geometry_blocks_solver_run(&scene, backend_target) {
        return Err(ApiError::conflict(reason));
    }
    Ok(None)
}

async fn current_authoring_gate_scene_with_context(
    state: &Arc<AppState>,
    context: Option<&crate::types::CurrentLiveRequestContext>,
) -> Result<Option<fullmag_authoring::SceneDocument>, ApiError> {
    let (scene_document, script_path) = {
        let current = state.current_live_state.read().await;
        let Some(snapshot) = current.as_ref() else {
            return Err(ApiError::not_found("no active local live workspace"));
        };
        if let Some(context) = context {
            crate::ensure_current_live_request_context(
                snapshot,
                context,
                state
                    .current_live_session_epoch
                    .load(std::sync::atomic::Ordering::Acquire),
            )?;
        }
        (
            snapshot.scene_document.clone(),
            snapshot.session.script_path.trim().to_string(),
        )
    };

    if let Some(scene) = scene_document {
        return Ok(Some(scene));
    }

    if script_path.is_empty() || !Path::new(&script_path).is_file() {
        return Ok(None);
    }

    let loaded = match context {
        Some(context) => {
            crate::get_or_load_current_live_scene_document_for_context(state, context).await
        }
        None => crate::get_or_load_current_live_scene_document(state).await,
    };
    match loaded {
        Ok(scene) => Ok(Some(scene)),
        Err(error) if error.status == axum::http::StatusCode::NOT_FOUND => Ok(None),
        Err(error) => Err(error),
    }
}

async fn current_materialized_authoring_scene_with_context(
    state: &Arc<AppState>,
    context: Option<&crate::types::CurrentLiveRequestContext>,
) -> Result<Option<SceneDocument>, ApiError> {
    let current = state.current_live_state.read().await;
    let Some(snapshot) = current.as_ref() else {
        return Err(ApiError::not_found("no active local live workspace"));
    };
    if let Some(context) = context {
        crate::ensure_current_live_request_context(
            snapshot,
            context,
            state
                .current_live_session_epoch
                .load(std::sync::atomic::Ordering::Acquire),
        )?;
    }
    Ok(snapshot.scene_document.clone())
}

fn attach_geometry_realization_to_mesh_request(
    req: &mut StructuredCommandRequest,
    scene: &SceneDocument,
    realization: &GeometryRealizationSnapshot,
) -> Result<(), ApiError> {
    // The Docker mesh build reads the scene directly and must not lower
    // physics (ADR 0074); the legacy journal and FDM refresh still need the
    // ProblemIR patch.
    let mesh_build = matches!(req, StructuredCommandRequest::MeshBuild { .. });
    let geometry_only_mesh_build = mesh_build && crate::live_accepted_execution::docker_api_only_runtime();
    let (intent, mesh_options) = match req {
        StructuredCommandRequest::MeshBuild {
            intent,
            mesh_options,
            ..
        }
        | StructuredCommandRequest::FdmGridRefresh {
            intent,
            mesh_options,
        } => (intent, mesh_options),
        _ => return Ok(()),
    };
    intent
        .precondition
        .get_or_insert_with(Default::default)
        .scene_revision
        .get_or_insert(scene.revision);
    let mut options = mesh_options.take().unwrap_or_else(|| serde_json::json!({}));
    if !options.is_object() {
        options = serde_json::json!({ "user_options": options });
    }
    let Some(options_object) = options.as_object_mut() else {
        return Err(ApiError::internal("failed to prepare mesh options payload"));
    };
    options_object.insert(
        "geometry_realization".to_string(),
        serde_json::json!({
            "source_scene_revision": realization.source_scene_revision,
            "realization_revision": realization.realization_revision,
            "backend_target": realization.backend_target,
            "status": realization.status,
        }),
    );
    options_object.insert(
        "source_scene_revision".to_string(),
        serde_json::json!(realization.source_scene_revision),
    );
    if !options_object.contains_key("per_geometry") {
        if let Some(per_geometry) = scene_per_geometry_mesh_options(scene)? {
            options_object.insert("per_geometry".to_string(), per_geometry);
        }
    }
    if !geometry_only_mesh_build {
        if mesh_build && realization.backend_target == GeometryBackendTarget::Fem {
            options_object.insert(
                "authored_mesh_input_sha256".to_string(),
                fullmag_session::canonical_json_sha256(&crate::scene_mesh_signature(scene)).into(),
            );
        }
        options_object.insert(
            "scene_problem_patch".to_string(),
            scene_problem_patch_for_mesh(scene)?,
        );
    }
    options_object.insert(
        "canonical_policy_snapshot".to_string(),
        canonical_mesh_policy_snapshot(scene),
    );
    *mesh_options = Some(options);
    Ok(())
}

pub(crate) fn canonical_mesh_policy_snapshot(scene: &SceneDocument) -> serde_json::Value {
    let objects = scene
        .objects
        .iter()
        .map(|object| {
            (
                object.id.as_str(),
                object
                    .object_mesh
                    .as_ref()
                    .or(object.mesh_override.as_ref()),
            )
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let regions = scene
        .objects
        .iter()
        .flat_map(|object| object.regions.iter())
        .collect::<Vec<_>>();
    let mut snapshot = serde_json::json!({
        "objects": objects,
        "universe": scene.study.universe_mesh.as_ref().or(scene.universe.as_ref()),
        "shared_domain": scene.study.shared_domain_mesh,
        "mesh_defaults": scene.study.mesh_defaults,
        "pbc": scene.study.pbc,
        "mesh_interfaces": scene.study.mesh_interfaces,
        "regions": regions,
    });
    if let (Some(automatic), Some(obj)) = (
        scene.study.automatic_mesh.as_ref(),
        snapshot.as_object_mut(),
    ) {
        obj.insert("automatic_mesh".to_string(), serde_json::json!(automatic));
    }
    if let Some(order) = scene.study.fem_geometry_order {
        snapshot["fem_geometry_order"] = serde_json::json!(order);
    }
    snapshot
}

pub(crate) fn scene_per_geometry_mesh_options(
    scene: &SceneDocument,
) -> Result<Option<serde_json::Value>, ApiError> {
    let mut entries = Vec::new();

    for object in &scene.objects {
        let Some(mesh) = object
            .object_mesh
            .as_ref()
            .or(object.mesh_override.as_ref())
        else {
            continue;
        };
        let mut value = serde_json::to_value(mesh).map_err(|error| {
            ApiError::internal(format!(
                "failed to serialize mesh policy for object '{}': {error}",
                object.id
            ))
        })?;
        let Some(map) = value.as_object_mut() else {
            return Err(ApiError::internal(format!(
                "mesh policy for object '{}' did not serialize as an object",
                object.id
            )));
        };
        // Match direct Compute. Inactive object sizes remain in the canonical
        // history, but must not clamp locally authored targets under inheritance.
        if mesh.mode.trim().eq_ignore_ascii_case("inherit") {
            map.retain(|key, _| matches!(key.as_str(), "mode" | "size_fields" | "build_requested"));
        }
        map.insert(
            "geometry".to_string(),
            serde_json::Value::String(object.id.clone()),
        );
        map.insert(
            "geometry_name".to_string(),
            serde_json::Value::String(object.id.clone()),
        );
        map.insert(
            "object_id".to_string(),
            serde_json::Value::String(object.id.clone()),
        );
        if !object.name.trim().is_empty() {
            map.insert(
                "object_name".to_string(),
                serde_json::Value::String(object.name.clone()),
            );
        }
        // Normalize ObjectCoreRelaxation (and any per-object size field / operation)
        // GeometryName aliases from display name or blank to canonical object.id.
        for list_key in ["size_fields", "operations"] {
            if let Some(items) = map.get_mut(list_key).and_then(serde_json::Value::as_array_mut) {
                for item in items {
                    let is_core_relax = item
                        .get("kind")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|kind| kind.eq_ignore_ascii_case("ObjectCoreRelaxation"));
                    if let Some(params) = item
                        .get_mut("params")
                        .and_then(serde_json::Value::as_object_mut)
                    {
                        let current_name = params
                            .get("GeometryName")
                            .or_else(|| params.get("geometry_name"))
                            .and_then(serde_json::Value::as_str)
                            .map(str::trim)
                            .unwrap_or("");
                        if (is_core_relax && current_name.is_empty())
                            || (!current_name.is_empty()
                                && !object.name.trim().is_empty()
                                && current_name == object.name.trim())
                        {
                            params.insert(
                                "GeometryName".to_string(),
                                serde_json::Value::String(object.id.clone()),
                            );
                        }
                    }
                }
            }
        }
        entries.push(value);
    }

    if entries.is_empty() {
        Ok(None)
    } else {
        Ok(Some(serde_json::Value::Array(entries)))
    }
}

fn scene_problem_patch_for_mesh(scene: &SceneDocument) -> Result<serde_json::Value, ApiError> {
    let mut geometry_entries = Vec::with_capacity(scene.objects.len());
    let mut regions = Vec::with_capacity(scene.objects.len());
    let mut materials = Vec::with_capacity(scene.objects.len());
    let mut magnets = Vec::with_capacity(scene.objects.len());

    let mut object_regions = Vec::new();

    for object in fullmag_authoring::scene_solve_objects(scene) {
        let geometry_name = object.id.clone();
        let region_name = object.id.clone();
        let material_name = format!("material:{}", object.id);
        let material = fullmag_authoring::resolve_scene_object_solve_material(scene, object)
            .map_err(|error| ApiError::bad_request(error.to_string()))?;
        let material_asset = material.asset;

        geometry_entries.push(scene_object_geometry_entry(object, &geometry_name)?);
        regions.push(RegionIR {
            geometry: geometry_name,
            name: region_name.clone(),
        });
        for region in &object.regions {
            let ir: ObjectRegionIR = region.clone().into();
            object_regions.push(ir);
        }
        let uniaxial_entry = object.physics_stack.iter().find(|entry| {
            entry.enabled
                && entry.kind == fullmag_authoring::ScriptBuilderMagneticInteractionKind::UniaxialAnisotropy
        });
        let uniaxial_params = uniaxial_entry.and_then(|entry| entry.params.as_ref());
        let uniaxial_anisotropy = uniaxial_params
            .and_then(|params| optional_number_param(params, "ku1"))
            .or(material_asset.properties.ku1);
        let uniaxial_anisotropy_k2 = uniaxial_params
            .and_then(|params| optional_number_param(params, "ku2"))
            .filter(|value| *value != 0.0)
            .or(material_asset.properties.ku2);
        let anisotropy_axis = uniaxial_params.and_then(|params| vec3_param(params, "axis"));

        let cubic_entry = object.physics_stack.iter().find(|entry| {
            entry.enabled
                && entry.kind == fullmag_authoring::ScriptBuilderMagneticInteractionKind::CubicAnisotropy
        });
        let cubic_params = cubic_entry.and_then(|entry| entry.params.as_ref());
        let cubic_anisotropy_kc1 = cubic_params
            .and_then(|params| optional_number_param(params, "kc1"))
            .or(material_asset.properties.kc1);
        let cubic_anisotropy_kc2 = cubic_params
            .and_then(|params| optional_number_param(params, "kc2"))
            .or(material_asset.properties.kc2);
        let cubic_anisotropy_kc3 = cubic_params
            .and_then(|params| optional_number_param(params, "kc3"))
            .or(material_asset.properties.kc3);
        let cubic_anisotropy_axis1 = cubic_params.and_then(|params| vec3_param(params, "axis1"));
        let cubic_anisotropy_axis2 = cubic_params.and_then(|params| vec3_param(params, "axis2"));

        let exchange_entry = object.physics_stack.iter().find(|entry| {
            entry.enabled
                && entry.kind == fullmag_authoring::ScriptBuilderMagneticInteractionKind::Exchange
        });
        let exchange_params = exchange_entry.and_then(|entry| entry.params.as_ref());
        let exchange_stiffness_perp = exchange_params
            .and_then(|params| optional_number_param(params, "a_perp"))
            .or(material_asset.properties.a_perp);

        materials.push(MaterialIR {
            alpha_field: None,
            a_field: None,
            a_perp_field: None,
            cubic_anisotropy_axis1,
            cubic_anisotropy_axis2,
            cubic_anisotropy_kc1,
            cubic_anisotropy_kc2,
            cubic_anisotropy_kc3,
            curie_temperature: material_asset.properties.tc,
            curie_temperature_field: None,
            damping: material_asset.properties.alpha.unwrap_or(0.0),
            exchange_stiffness: material.exchange_stiffness,
            exchange_stiffness_perp,
            kc1_field: None,
            kc2_field: None,
            kc3_field: None,
            ku2_field: None,
            ku_field: None,
            ms_field: None,
            name: material_name.clone(),
            saturation_magnetisation: material.saturation_magnetisation,
            uniaxial_anisotropy,
            uniaxial_anisotropy_k2,
            anisotropy_axis,
            interfacial_dmi: material_asset.properties.dind,
            bulk_dmi: material_asset.properties.dbulk,
            dind_field: None,
            dbulk_field: None,
        });
        magnets.push(MagnetIR {
            object_id: Some(object.id.clone()),
            absorbing_boundary: object.absorbing_boundary.clone(),
            initial_magnetization: Some(initial_magnetization_for_object(scene, object)),
            material: material_name,
            name: object.id.clone(),
            region: region_name,
        });
    }

    let mut patch = serde_json::json!({
        "geometry_entries": geometry_entries,
        "magnets": magnets,
        "materials": materials,
        "regions": regions,
        "object_regions": object_regions,
        "source_scene_revision": scene.revision,
        "universe": study_universe_for_problem_patch(scene)?,
        "fdm": scene.study.fdm,
        "runtime_selection": {
            "backend": scene.study.requested_backend,
            "device": scene.study.requested_device,
            "precision": scene.study.requested_precision,
            "mode": scene.study.requested_mode,
            "cpu_threads": scene.study.requested_cpu_threads,
            "explicit_selection": scene.study.requested_backend != "auto"
                || scene.study.requested_device != "auto"
                || scene.study.requested_precision != "double"
                || scene.study.requested_mode != "strict"
                || scene.study.requested_cpu_threads.is_some(),
        },
    });
    if let Some(order) = scene.study.fem_geometry_order {
        patch["runtime_selection"]["fem_geometry_order"] = serde_json::json!(order);
    }
    if let Some(order) = scene.study.fem_magnetization_order {
        patch["runtime_selection"]["fem_magnetization_order"] = serde_json::json!(order);
    }
    if let Some(formulation) = scene.study.fem_p2_formulation {
        patch["runtime_selection"]["fem_p2_formulation"] = serde_json::json!(formulation);
    }
    Ok(patch)
}

pub(crate) fn study_universe_for_problem_patch(
    scene: &SceneDocument,
) -> Result<Option<serde_json::Value>, ApiError> {
    let Some(universe) = scene
        .study
        .universe_mesh
        .as_ref()
        .or(scene.universe.as_ref())
    else {
        return Ok(None);
    };
    let mut value = serde_json::to_value(universe).map_err(|error| {
        ApiError::internal(format!(
            "failed to serialize scene universe for mesh patch: {error}"
        ))
    })?;
    if let Some(object) = value.as_object_mut() {
        let mode = object
            .get("mode")
            .and_then(|candidate| candidate.as_str())
            .unwrap_or("auto");
        if mode == "box" {
            object.insert(
                "mode".to_string(),
                serde_json::Value::String("manual".to_string()),
            );
        }
    }
    Ok(Some(value))
}

const MAX_LOWERING_DEPTH: usize = 16;
const MAX_LOWERING_OPERANDS: usize = 256;

pub(crate) fn scene_object_geometry_entry(
    object: &SceneObject,
    geometry_name: &str,
) -> Result<GeometryEntryIR, ApiError> {
    let base = scene_geometry_entry(&object.geometry, geometry_name, &object.id, 0)?;
    wrap_geometry_with_transform(base, &object.transform, geometry_name, &object.id)
}

fn wrap_geometry_with_transform(
    child: GeometryEntryIR,
    transform: &fullmag_authoring::Transform3D,
    geometry_name: &str,
    object_id: &str,
) -> Result<GeometryEntryIR, ApiError> {
    if !transform.translation.iter().all(|v| v.is_finite())
        || !transform.pivot.iter().all(|v| v.is_finite())
        || !transform.rotation_quat.iter().all(|v| v.is_finite())
        || transform.scale.iter().any(|v| !v.is_finite() || *v <= 0.0)
    {
        return Err(ApiError::bad_request(format!(
            "object '{}' has invalid non-finite or non-positive transform parameters",
            object_id
        )));
    }
    let q = transform.rotation_quat;
    let q_norm = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if !q_norm.is_finite() || q_norm <= 1e-12 {
        return Err(ApiError::bad_request(format!(
            "object '{}' transform rotation_quat must have non-zero norm",
            object_id
        )));
    }
    let norm_quat = [q[0] / q_norm, q[1] / q_norm, q[2] / q_norm, q[3] / q_norm];
    let has_rot = !is_identity_quat(norm_quat);
    let has_scale = !is_unit_scale(transform.scale);
    let has_pivot = !is_zero_vec3(transform.pivot);
    let has_trans = !is_zero_vec3(transform.translation);
    if !has_rot && !has_scale && !has_pivot {
        if has_trans {
            return Ok(GeometryEntryIR::Translate {
                base: Box::new(child),
                by: transform.translation,
                name: geometry_name.to_string(),
            });
        }
        return Ok(child);
    }
    Ok(GeometryEntryIR::Transform {
        name: geometry_name.to_string(),
        child: Box::new(child),
        translation: transform.translation,
        rotation_quat: norm_quat,
        scale: transform.scale,
        pivot: transform.pivot,
    })
}

fn scene_geometry_entry(
    geometry: &SceneGeometry,
    geometry_name: &str,
    object_id: &str,
    depth: usize,
) -> Result<GeometryEntryIR, ApiError> {
    if depth > MAX_LOWERING_DEPTH {
        return Err(ApiError::bad_request(format!(
            "geometry tree for object '{}' exceeds maximum nesting depth ({MAX_LOWERING_DEPTH})",
            object_id
        )));
    }
    let params = &geometry.geometry_params;
    match geometry.geometry_kind.as_str() {
        "ImportedGeometry" => {
            let parameters = fullmag_authoring::imported_stl_parameters(params)
                .map_err(ApiError::bad_request)?;
            if parameters.surface_only {
                return Err(ApiError::bad_request("STL surface preview cannot be used as a volume FEM mesh"));
            }
            Ok(GeometryEntryIR::ImportedGeometry {
                name: geometry_name.to_string(), source: parameters.source,
                format: "stl".to_string(),
                scale: fullmag_ir::ImportedGeometryScaleIR::Anisotropic(parameters.scale),
            })
        },
        "Box" => Ok(GeometryEntryIR::Box {
            name: geometry_name.to_string(),
            size: vec3_param(params, "size")
                .or_else(|| vec3_param(params, "dimensions"))
                .ok_or_else(|| {
                    ApiError::bad_request(format!(
                        "Box object '{}' is missing size/dimensions",
                        object_id
                    ))
                })?,
        }),
        "Cylinder" => Ok(GeometryEntryIR::Cylinder {
            height: number_param(params, "height", object_id)?,
            name: geometry_name.to_string(),
            radius: number_param(params, "radius", object_id)?,
            axis: cylinder_axis_param(params, object_id)?,
        }),
        "Cone" => Ok(GeometryEntryIR::Cone {
            name: geometry_name.to_string(),
            radius_bottom: number_param(params, "radius_bottom", object_id)?,
            radius_top: number_param(params, "radius_top", object_id)?,
            height: match optional_number_param(params, "height") {
                Some(h) => h,
                None => number_param(params, "length", object_id)?,
            },
            axis: cylinder_axis_param(params, object_id)?,
        }),
        "Torus" => Ok(GeometryEntryIR::Torus {
            name: geometry_name.to_string(),
            major_radius: number_param(params, "major_radius", object_id)?,
            minor_radius: number_param(params, "minor_radius", object_id)?,
            axis: cylinder_axis_param(params, object_id)?,
        }),
        "PolygonPrism" => {
            let raw_vertices = params
                .get("vertices_xy")
                .and_then(|value| value.as_array())
                .ok_or_else(|| {
                    ApiError::bad_request(format!(
                        "PolygonPrism object '{}' is missing 'vertices_xy' array",
                        object_id
                    ))
                })?;
            let mut vertices_xy = Vec::with_capacity(raw_vertices.len());
            for item in raw_vertices {
                let pair = item.as_array().ok_or_else(|| {
                    ApiError::bad_request(format!(
                        "PolygonPrism object '{}' vertices_xy entries must be [x, y] pairs",
                        object_id
                    ))
                })?;
                if pair.len() != 2 {
                    return Err(ApiError::bad_request(format!(
                        "PolygonPrism object '{}' vertices_xy entries must have 2 coordinates",
                        object_id
                    )));
                }
                let x = finite_json_number(&pair[0]).ok_or_else(|| {
                    ApiError::bad_request(format!(
                        "PolygonPrism object '{}' vertices_xy must contain finite numbers",
                        object_id
                    ))
                })?;
                let y = finite_json_number(&pair[1]).ok_or_else(|| {
                    ApiError::bad_request(format!(
                        "PolygonPrism object '{}' vertices_xy must contain finite numbers",
                        object_id
                    ))
                })?;
                vertices_xy.push([x, y]);
            }
            Ok(GeometryEntryIR::PolygonPrism {
                name: geometry_name.to_string(),
                vertices_xy,
                thickness: number_param(params, "thickness", object_id)?,
            })
        }
        "SinWaveguide" => Ok(GeometryEntryIR::SinWaveguide {
            amplitude: number_param(params, "amplitude", object_id)?,
            height: number_param(params, "height", object_id)?,
            length: number_param(params, "length", object_id)?,
            name: geometry_name.to_string(),
            period: number_param(params, "period", object_id)?,
            phase: optional_number_param(params, "phase").unwrap_or(0.0),
            width: number_param(params, "width", object_id)?,
            z0: optional_number_param(params, "z0").unwrap_or(0.0),
        }),
        "ArchWaveguide" => Ok(GeometryEntryIR::ArchWaveguide {
            arch_height: number_param(params, "arch_height", object_id)?,
            height: number_param(params, "height", object_id)?,
            length: number_param(params, "length", object_id)?,
            name: geometry_name.to_string(),
            width: number_param(params, "width", object_id)?,
            z0: optional_number_param(params, "z0").unwrap_or(0.0),
        }),
        "Woodpile" | "woodpile" => {
            let spec = fullmag_ir::WoodpileSpecIR::from_parameters(params)
                .map_err(|reason| ApiError::bad_request(format!("Object '{object_id}': {reason}")))?;
            spec.validate_topology()
                .map_err(|reason| ApiError::bad_request(format!("Object '{object_id}': {reason}")))?;
            Ok(GeometryEntryIR::Woodpile {
                name: geometry_name.to_string(),
                spec,
            })
        }
        "WrinkleShell" | "wrinkle_shell" => {
            let profile_expr = params
                .get("profile_expr")
                .or_else(|| params.get("profile"))
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    ApiError::bad_request(format!(
                        "WrinkleShell object '{}' is missing non-empty 'profile_expr'",
                        object_id
                    ))
                })?
                .to_string();
            Ok(GeometryEntryIR::WrinkleShell {
                name: geometry_name.to_string(),
                width: number_param(params, "width", object_id)?,
                period_y: number_param(params, "period_y", object_id)?,
                thickness: number_param(params, "thickness", object_id)?,
                profile_expr,
                membrane_strain: optional_number_param(params, "membrane_strain").unwrap_or(0.0),
                c13_over_c33: optional_number_param(params, "c13_over_c33").unwrap_or(0.25),
                z0: optional_number_param(params, "z0").unwrap_or(0.0),
            })
        }
        "Ellipsoid" => Ok(GeometryEntryIR::Ellipsoid {
            name: geometry_name.to_string(),
            radii: match vec3_param(params, "radii") {
                Some(radii) => radii,
                None => [
                    number_param(params, "rx", object_id)?,
                    number_param(params, "ry", object_id)?,
                    number_param(params, "rz", object_id)?,
                ],
            },
        }),
        "Sphere" => Ok(GeometryEntryIR::Sphere {
            name: geometry_name.to_string(),
            radius: number_param(params, "radius", object_id)?,
        }),
        "Ellipse" => Ok(GeometryEntryIR::Ellipse {
            height: number_param(params, "height", object_id)?,
            name: geometry_name.to_string(),
            radii: match vec2_param(params, "radii") {
                Some(radii) => radii,
                None => [
                    number_param(params, "rx", object_id)?,
                    number_param(params, "ry", object_id)?,
                ],
            },
        }),
        "Translate" => {
            let offset = vec3_param(params, "offset")
                .or_else(|| vec3_param(params, "by"))
                .ok_or_else(|| {
                    ApiError::bad_request(format!(
                        "Translate object '{}' is missing finite 3-vector 'offset'/'by'",
                        object_id
                    ))
                })?;
            let child_geom = nested_scene_geometry_param_any(params, &["child", "base"], object_id)?;
            let child = scene_geometry_entry(
                &child_geom,
                &format!("{geometry_name}_child"),
                object_id,
                depth + 1,
            )?;
            Ok(GeometryEntryIR::Translate {
                name: geometry_name.to_string(),
                base: Box::new(child),
                by: offset,
            })
        }
        "Transform" => {
            let patch: fullmag_authoring::Transform3DPatch = if let Some(raw) = params.get("transform") {
                serde_json::from_value(raw.clone()).map_err(|error| {
                    ApiError::bad_request(format!(
                        "Transform object '{}' has invalid 'transform': {error}",
                        object_id
                    ))
                })?
            } else {
                serde_json::from_value(params.clone()).map_err(|error| {
                    ApiError::bad_request(format!(
                        "Transform object '{}' has invalid transform parameters: {error}",
                        object_id
                    ))
                })?
            };
            let mut transform = fullmag_authoring::Transform3D::default();
            transform.apply_patch(patch).map_err(|error| {
                ApiError::bad_request(format!(
                    "Transform object '{}' has invalid transform: {error}",
                    object_id
                ))
            })?;
            let child_geom = nested_scene_geometry_param_any(params, &["child", "base"], object_id)?;
            // The identity transform is elided, so the child must keep the
            // name used by regions that refer to this geometry.
            let child = scene_geometry_entry(&child_geom, geometry_name, object_id, depth + 1)?;
            wrap_geometry_with_transform(child, &transform, geometry_name, object_id)
        }
        "SlicePlane" => {
            let origin = vec3_param(params, "plane_origin_m")
                .or_else(|| vec3_param(params, "plane_origin"))
                .ok_or_else(|| {
                    ApiError::bad_request(format!(
                        "SlicePlane object '{}' is missing finite 'plane_origin_m'",
                        object_id
                    ))
                })?;
            let raw_normal = vec3_param(params, "plane_normal").ok_or_else(|| {
                ApiError::bad_request(format!(
                    "SlicePlane object '{}' is missing finite 'plane_normal'",
                    object_id
                ))
            })?;
            let normal_norm = (raw_normal[0] * raw_normal[0]
                + raw_normal[1] * raw_normal[1]
                + raw_normal[2] * raw_normal[2])
                .sqrt();
            if !normal_norm.is_finite() || normal_norm <= 1e-12 {
                return Err(ApiError::bad_request(format!(
                    "SlicePlane object '{}' 'plane_normal' must have non-zero norm (> 1e-12)",
                    object_id
                )));
            }
            let keep_side = params
                .get("keep_side")
                .and_then(|value| value.as_str())
                .unwrap_or("positive");
            if !matches!(keep_side, "positive" | "negative") {
                return Err(ApiError::bad_request(format!(
                    "SlicePlane object '{}' 'keep_side' must be 'positive' or 'negative'",
                    object_id
                )));
            }
            let child_geom = nested_scene_geometry_param_any(params, &["child", "base"], object_id)?;
            let child = scene_geometry_entry(
                &child_geom,
                &format!("{geometry_name}_child"),
                object_id,
                depth + 1,
            )?;
            Ok(GeometryEntryIR::SlicePlane {
                name: geometry_name.to_string(),
                child: Box::new(child),
                plane_origin: origin,
                plane_normal: [
                    raw_normal[0] / normal_norm,
                    raw_normal[1] / normal_norm,
                    raw_normal[2] / normal_norm,
                ],
                keep_side: keep_side.to_string(),
            })
        }
        "Union" | "Difference" | "Intersection" | "Xor" | "Csg" => {
            lower_boolean_geometry_entry(
                geometry.geometry_kind.as_str(),
                params,
                geometry_name,
                object_id,
                depth,
            )
        }
        "Array3D" => {
            let raw_axes = params.get("axes").ok_or_else(|| {
                ApiError::bad_request(format!(
                    "Array3D object '{}' is missing 'axes' array of 3 axis specs",
                    object_id
                ))
            })?;
            let parsed_axes: [fullmag_authoring::SceneArrayAxisSpec; 3] =
                serde_json::from_value(raw_axes.clone()).map_err(|error| {
                    ApiError::bad_request(format!(
                        "Array3D object '{}' has invalid 'axes': {error}",
                        object_id
                    ))
                })?;
            let (ordered_axes, total_instances) =
                fullmag_authoring::validate_and_order_array_axes(&parsed_axes).map_err(|error| {
                    ApiError::bad_request(format!("Array3D object '{}': {error}", object_id))
                })?;
            if total_instances > fullmag_ir::MAX_ARRAY_INSTANCES_FDM {
                return Err(ApiError::bad_request(format!(
                    "Array3D object '{}' total instances ({total_instances}) exceeds MAX_ARRAY_INSTANCES_FDM ({})",
                    object_id,
                    fullmag_ir::MAX_ARRAY_INSTANCES_FDM
                )));
            }
            let child_geom = nested_scene_geometry_param_any(params, &["child", "base"], object_id)?;
            let child_name = format!("{geometry_name}_child");
            let mut lowered_child =
                scene_geometry_entry(&child_geom, &child_name, object_id, depth + 1)?;
            if let Some(raw_ct) = params.get("child_transform").filter(|v| !v.is_null()) {
                let patch: fullmag_authoring::Transform3DPatch =
                    serde_json::from_value(raw_ct.clone()).map_err(|error| {
                        ApiError::bad_request(format!(
                            "Array3D object '{}' has invalid 'child_transform': {error}",
                            object_id
                        ))
                    })?;
                let mut child_transform = fullmag_authoring::Transform3D::default();
                child_transform.apply_patch(patch).map_err(|error| {
                    ApiError::bad_request(format!(
                        "Array3D object '{}' has invalid 'child_transform': {error}",
                        object_id
                    ))
                })?;
                lowered_child = wrap_geometry_with_transform(
                    lowered_child,
                    &child_transform,
                    &child_name,
                    object_id,
                )?;
            }
            let merge_overlapping = params
                .get("merge_overlapping")
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            Ok(GeometryEntryIR::Array3D {
                name: geometry_name.to_string(),
                child: Box::new(lowered_child),
                axes: [
                    ordered_axes[0].to_ir(),
                    ordered_axes[1].to_ir(),
                    ordered_axes[2].to_ir(),
                ],
                merge_overlapping,
            })
        }
        "MicrostripAntenna" | "microstrip" | "CPWAntenna" | "cpw" => {
            Err(ApiError::bad_request(format!(
                "antenna geometry object '{}' requires the conductor mesh planner; magnetic mesh lowering is not available in this command",
                object_id
            )))
        }
        other => Err(ApiError::bad_request(format!(
            "mesh build cannot lower geometry kind '{}' for object '{}'",
            other, object_id
        ))),
    }
}

fn lower_boolean_geometry_entry(
    kind: &str,
    params: &serde_json::Value,
    geometry_name: &str,
    object_id: &str,
    depth: usize,
) -> Result<GeometryEntryIR, ApiError> {
    let resolved_op = if kind == "Csg" {
        match params
            .get("op")
            .and_then(|value| value.as_str())
            .unwrap_or("")
        {
            "union" => "Union",
            "subtract" | "difference" => "Difference",
            "intersect" | "intersection" => "Intersection",
            "xor" => "Xor",
            other => {
                return Err(ApiError::bad_request(format!(
                    "Csg object '{}' uses unsupported operation '{}'",
                    object_id, other
                )));
            }
        }
    } else {
        kind
    };

    let mut enabled_specs: Vec<(usize, SceneGeometry, Option<fullmag_authoring::Transform3D>)> =
        Vec::new();
    if let Some(raw_operands) = params
        .get("operands")
        .or_else(|| params.get("children"))
        .and_then(|value| value.as_array())
    {
        if raw_operands.len() > MAX_LOWERING_OPERANDS {
            return Err(ApiError::bad_request(format!(
                "{resolved_op} object '{}' exceeds maximum operand count ({MAX_LOWERING_OPERANDS})",
                object_id
            )));
        }
        for (index, raw_operand) in raw_operands.iter().enumerate() {
            if let Ok(operand) =
                serde_json::from_value::<fullmag_authoring::SceneBooleanOperand>(raw_operand.clone())
            {
                if !operand.enabled {
                    continue;
                }
                enabled_specs.push((index, operand.geometry, operand.transform));
            } else {
                let child_geom: SceneGeometry =
                    serde_json::from_value(raw_operand.clone()).map_err(|error| {
                        ApiError::bad_request(format!(
                            "{resolved_op} object '{}' has invalid operand[{index}]: {error}",
                            object_id
                        ))
                    })?;
                enabled_specs.push((index, child_geom, None));
            }
        }
    } else {
        let (left_keys, right_keys): (&[&str], &[&str]) = match resolved_op {
            "Difference" => (&["base"], &["tool"]),
            "Xor" => (&["left", "a", "base"], &["right", "b", "tool"]),
            _ => (&["a", "base", "left"], &["b", "tool", "right"]),
        };
        let left = nested_scene_geometry_param_any(params, left_keys, object_id)?;
        let right = nested_scene_geometry_param_any(params, right_keys, object_id)?;
        enabled_specs.push((0, left, None));
        enabled_specs.push((1, right, None));
    }

    if enabled_specs.is_empty() {
        return Err(ApiError::bad_request(format!(
            "{resolved_op} object '{}' has no enabled operands",
            object_id
        )));
    }

    if enabled_specs.len() == 1 {
        let (_, child_geom, child_transform) = enabled_specs.into_iter().next().unwrap();
        let child = scene_geometry_entry(&child_geom, geometry_name, object_id, depth + 1)?;
        return match child_transform.as_ref() {
            Some(transform) => {
                wrap_geometry_with_transform(child, transform, geometry_name, object_id)
            }
            None => Ok(child),
        };
    }

    let mut lowered_operands: Vec<GeometryEntryIR> = Vec::with_capacity(enabled_specs.len());
    for (index, child_geom, child_transform) in enabled_specs {
        let op_name = format!("{geometry_name}_op{index}");
        let child = scene_geometry_entry(&child_geom, &op_name, object_id, depth + 1)?;
        let placed = match child_transform.as_ref() {
            Some(transform) => wrap_geometry_with_transform(child, transform, &op_name, object_id)?,
            None => child,
        };
        lowered_operands.push(placed);
    }

    let mut iter = lowered_operands.into_iter();
    let mut acc = iter.next().unwrap();
    let remaining: Vec<GeometryEntryIR> = iter.collect();
    let last_index = remaining.len() - 1;
    for (step, rhs) in remaining.into_iter().enumerate() {
        let node_name = if step == last_index {
            geometry_name.to_string()
        } else {
            format!("{geometry_name}_step{step}")
        };
        acc = match resolved_op {
            "Union" => GeometryEntryIR::Union {
                name: node_name,
                a: Box::new(acc),
                b: Box::new(rhs),
            },
            "Difference" => GeometryEntryIR::Difference {
                name: node_name,
                base: Box::new(acc),
                tool: Box::new(rhs),
            },
            "Intersection" => GeometryEntryIR::Intersection {
                name: node_name,
                a: Box::new(acc),
                b: Box::new(rhs),
            },
            "Xor" => GeometryEntryIR::Xor {
                name: node_name,
                left: Box::new(acc),
                right: Box::new(rhs),
            },
            _ => unreachable!(),
        };
    }
    Ok(acc)
}

fn nested_scene_geometry_param_any(
    params: &serde_json::Value,
    keys: &[&str],
    object_id: &str,
) -> Result<SceneGeometry, ApiError> {
    for key in keys {
        if let Some(value) = params.get(*key) {
            return serde_json::from_value(value.clone()).map_err(|error| {
                ApiError::bad_request(format!(
                    "CSG object '{}' has invalid '{}' geometry: {error}",
                    object_id, key
                ))
            });
        }
    }
    Err(ApiError::bad_request(format!(
        "CSG object '{}' is missing '{}' geometry",
        object_id,
        keys.join("'/'")
    )))
}

fn initial_magnetization_for_object(
    scene: &SceneDocument,
    object: &SceneObject,
) -> InitialMagnetizationIR {
    let Some(reference) = object.magnetization_ref.as_ref() else {
        return InitialMagnetizationIR::Uniform {
            value: [0.0, 0.0, 1.0],
        };
    };
    let Some(asset) = scene
        .magnetization_assets
        .iter()
        .find(|candidate| candidate.id == *reference)
    else {
        return InitialMagnetizationIR::Uniform {
            value: [0.0, 0.0, 1.0],
        };
    };

    if let Some(value) = asset
        .value
        .as_ref()
        .and_then(|values| vec3_from_f64_slice(values))
    {
        return InitialMagnetizationIR::Uniform { value };
    }
    if asset.kind == "preset_texture" {
        let preset_kind = asset
            .preset_kind
            .clone()
            .unwrap_or_else(|| "uniform".to_string());
        if preset_kind == "uniform" {
            if let Some(value) = asset
                .preset_params
                .as_ref()
                .and_then(|params| params.get("direction"))
                .and_then(|value| value.as_array())
                .and_then(|values| vec3_from_json_slice(values))
            {
                return InitialMagnetizationIR::Uniform { value };
            }
        }

        // Map non-uniform preset textures correctly
        let mut preset_params = std::collections::BTreeMap::new();
        if let Some(serde_json::Value::Object(map)) = &asset.preset_params {
            for (k, v) in map {
                preset_params.insert(k.clone(), v.clone());
            }
        }

        let mapping = fullmag_ir::TextureMappingIR {
            space: asset.mapping.space.clone(),
            projection: match asset.mapping.projection.as_str() {
                "planar_xy" | "planarXy" => fullmag_ir::TextureProjectionMode::PlanarXy,
                "planar_xz" | "planarXz" => fullmag_ir::TextureProjectionMode::PlanarXz,
                "planar_yz" | "planarYz" => fullmag_ir::TextureProjectionMode::PlanarYz,
                _ => fullmag_ir::TextureProjectionMode::ObjectLocal,
            },
            clamp_mode: asset.mapping.clamp_mode.clone(),
            tile_period: asset.mapping.tile_period,
            background_vector: asset.mapping.background_vector,
            axis_extent_mode: asset.mapping.axis_extent_mode.clone(),
            axis_thickness_m: asset.mapping.axis_thickness_m,
        };

        let texture_transform = fullmag_ir::TextureTransform3DIR {
            translation: asset.texture_transform.translation,
            rotation_quat: asset.texture_transform.rotation_quat,
            scale: asset.texture_transform.scale,
            pivot: asset.texture_transform.pivot,
            rotate_vectors: asset.texture_transform.rotate_vectors,
        };

        return InitialMagnetizationIR::PresetTexture {
            preset_kind,
            preset_version: asset.preset_version.unwrap_or(1),
            preset_params,
            mapping,
            texture_transform,
        };
    }
    InitialMagnetizationIR::Uniform {
        value: [0.0, 0.0, 1.0],
    }
}

fn number_param(params: &serde_json::Value, key: &str, object_id: &str) -> Result<f64, ApiError> {
    optional_number_param(params, key).ok_or_else(|| {
        ApiError::bad_request(format!(
            "object '{}' geometry parameter '{}' must be a finite number",
            object_id, key
        ))
    })
}

fn optional_number_param(params: &serde_json::Value, key: &str) -> Option<f64> {
    params.get(key).and_then(|value| {
        let number = value.as_f64()?;
        number.is_finite().then_some(number)
    })
}

fn vec3_param(params: &serde_json::Value, key: &str) -> Option<[f64; 3]> {
    params
        .get(key)
        .and_then(|value| value.as_array())
        .and_then(|values| vec3_from_json_slice(values))
}

fn cylinder_axis_param(params: &serde_json::Value, object_id: &str) -> Result<[f64; 3], ApiError> {
    let Some(raw) = params.get("axis") else {
        return Ok([0.0, 0.0, 1.0]);
    };
    if raw.is_null() {
        return Ok([0.0, 0.0, 1.0]);
    }
    let values = raw.as_array().ok_or_else(|| {
        ApiError::bad_request(format!(
            "Cylinder object '{}' geometry parameter 'axis' must be a 3-element array of finite numbers",
            object_id
        ))
    })?;
    if values.len() != 3 {
        return Err(ApiError::bad_request(format!(
            "Cylinder object '{}' geometry parameter 'axis' must have exactly 3 components",
            object_id
        )));
    }
    let axis = vec3_from_json_slice(values).ok_or_else(|| {
        ApiError::bad_request(format!(
            "Cylinder object '{}' geometry parameter 'axis' must contain finite numbers",
            object_id
        ))
    })?;
    let norm = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    if !norm.is_finite() || norm <= 1e-12 {
        return Err(ApiError::bad_request(format!(
            "Cylinder object '{}' geometry parameter 'axis' must have non-zero norm (> 1e-12)",
            object_id
        )));
    }
    Ok([axis[0] / norm, axis[1] / norm, axis[2] / norm])
}

fn vec2_param(params: &serde_json::Value, key: &str) -> Option<[f64; 2]> {
    let values = params.get(key)?.as_array()?;
    Some([
        finite_json_number(values.first()?)?,
        finite_json_number(values.get(1)?)?,
    ])
}

fn vec3_from_json_slice(values: &[serde_json::Value]) -> Option<[f64; 3]> {
    Some([
        finite_json_number(values.first()?)?,
        finite_json_number(values.get(1)?)?,
        finite_json_number(values.get(2)?)?,
    ])
}

fn vec3_from_f64_slice(values: &[f64]) -> Option<[f64; 3]> {
    let value = [*values.first()?, *values.get(1)?, *values.get(2)?];
    value
        .iter()
        .all(|component| component.is_finite())
        .then_some(value)
}

fn finite_json_number(value: &serde_json::Value) -> Option<f64> {
    let number = value.as_f64()?;
    number.is_finite().then_some(number)
}

fn is_zero_vec3(value: [f64; 3]) -> bool {
    value.iter().all(|component| component.abs() <= 1e-18)
}

fn is_unit_scale(value: [f64; 3]) -> bool {
    value
        .iter()
        .all(|component| (*component - 1.0).abs() <= 1e-12)
}

fn is_identity_quat(value: [f64; 4]) -> bool {
    value[0].abs() <= 1e-12
        && value[1].abs() <= 1e-12
        && value[2].abs() <= 1e-12
        && (value[3] - 1.0).abs() <= 1e-12
}

pub(crate) async fn enqueue_session_command_impl(
    state: Arc<AppState>,
    headers: &HeaderMap,
    command: SessionCommand,
) -> Result<CommandResponse, ApiError> {
    enqueue_session_command_impl_with_context(state, headers, command, None).await
}

pub(crate) async fn enqueue_session_command_impl_with_context(
    state: Arc<AppState>,
    headers: &HeaderMap,
    command: SessionCommand,
    context: Option<&crate::types::CurrentLiveRequestContext>,
) -> Result<CommandResponse, ApiError> {
    // Keep admission and queue/ledger insertion atomic. Snapshot -> ledger is
    // also the publication lock order; no snapshot may change under this check.
    // A context-bound request additionally holds the session-transition fence
    // for the complete queue insertion and realtime publication. This prevents
    // a command prepared against one current workspace from being committed to
    // a replacement workspace while the handler is awaiting ledger locks.
    let _transition = if context.is_some() {
        Some(state.current_live_session_transition.lock().await)
    } else {
        None
    };
    let current = state.current_live_state.read().await;
    let snapshot = current
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    if let Some(context) = context {
        crate::ensure_current_live_request_context(
            snapshot,
            context,
            state
                .current_live_session_epoch
                .load(std::sync::atomic::Ordering::Acquire),
        )?;
    }
    let mut responses = state.current_command_responses.lock().await;
    let idempotency_key = command_request_key(headers);
    if let Some(key) = idempotency_key.as_ref() {
        if let Some((_, response)) = responses.iter().find(|(cached, _)| cached == key) {
            return Ok(response.clone());
        }
    }
    let command_id = command.command_id.clone();
    let request_id = command_request_id(headers);

    // Publish the durable journal before exposing the command to the runner.
    // A crash after this point but before queue insertion is recovered as an
    // interrupted command and is never replayed automatically.
    let mut next_sequence = state.current_control_next_seq.lock().await;
    let seq = next_sequence
        .checked_add(1)
        .ok_or_else(|| ApiError::internal("current command sequence exhausted"))?;
    let enqueued = crate::live_command_journal::mutate(&state, snapshot, |ledger| {
        validate_runtime_command_contract(state.current_command_journal_revision.load(std::sync::atomic::Ordering::Acquire), snapshot, ledger, &command)?;
        reserve_command_ledger_entry(ledger)?;
        let mut enqueued = command;
        enqueued.seq = seq;
        if enqueued.kind == "compute_fields" {
            enqueued.field_materialization_requirements =
                compute_fields_materialization_requirements(snapshot);
        }
        ledger.push_back(TrackedCommandRecord {
            command: enqueued.clone(),
            request_id: request_id.clone(),
            status: CommandLifecycleState::Queued,
            dispatched_at_unix_ms: None,
            completed_at_unix_ms: None,
            completion_status: None,
            error: None,
        });
        Ok((enqueued, true))
    })
    .await?;
    *next_sequence = seq;

    let response = CommandResponse {
        accepted: true,
        command_id,
        request_id,
        execution_binding: None,
        error: None,
    };

    if let Some(idempotency_key) = idempotency_key {
        responses.push_back((idempotency_key, response.clone()));
        while responses.len() > 128 {
            responses.pop_front();
        }
    }
    drop(next_sequence);
    drop(responses);
    drop(current);
    state
        .current_control_queue
        .lock()
        .await
        .push_back(enqueued.clone());
    let _ = state.current_control_events.send(seq);

    if let Some(snapshot) = state.current_live_state.read().await.as_ref().cloned() {
        let display_revision = state.current_display_selection.read().await.revision;
        let realtime_state =
            crate::current_live_realtime_state_from_snapshot(&state, &snapshot, display_revision)
                .await;
        crate::publish_current_live_realtime_batch_changed(&state, &realtime_state, false, 0)
            .await?;
    }

    Ok(response)
}

async fn publish_accepted_session_command_impl_with_context_under_transition(
    state: Arc<AppState>,
    headers: &HeaderMap,
    command: SessionCommand,
    context: &crate::types::CurrentLiveRequestContext,
) -> Result<CommandResponse, ApiError> {
    publish_accepted_session_command_impl_with_context_under_transition_validated(
        state, headers, command, context, None,
    )
    .await
}

/// Reserve a Docker preparation command before the bounded receipt poll. The
/// admission snapshot was validated before the accepted RunIntent changed the
/// current read model, so use that immutable snapshot for contract validation.
async fn publish_accepted_preparation_command_impl_with_context_under_transition(
    state: Arc<AppState>,
    headers: &HeaderMap,
    command: SessionCommand,
    context: &crate::types::CurrentLiveRequestContext,
    admission_snapshot: &SessionStateResponse,
) -> Result<CommandResponse, ApiError> {
    publish_accepted_session_command_impl_with_context_under_transition_validated(
        state,
        headers,
        command,
        context,
        Some(admission_snapshot),
    )
    .await
}

async fn publish_accepted_session_command_impl_with_context_under_transition_validated(
    state: Arc<AppState>,
    headers: &HeaderMap,
    command: SessionCommand,
    context: &crate::types::CurrentLiveRequestContext,
    admission_snapshot: Option<&SessionStateResponse>,
) -> Result<CommandResponse, ApiError> {
    let current = state.current_live_state.read().await;
    let snapshot = current
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;

    let responses = state.current_command_responses.lock().await;
    let idempotency_key = command_request_key(headers);
    if let Some(key) = idempotency_key.as_ref() {
        if let Some((_, response)) = responses.iter().find(|(cached, _)| cached == key) {
            return Ok(response.clone());
        }
    }
    let mut next_sequence = state.current_control_next_seq.lock().await;
    let seq = next_sequence
        .checked_add(1)
        .ok_or_else(|| ApiError::internal("current command sequence exhausted"))?;
    let command_id = command.command_id.clone();
    let request_id = command_request_id(headers);
    let accepted_run_id = match command.target.as_ref() {
        Some(RuntimeCommandTarget::Run {
            run_id: Some(run_id),
        }) => run_id.clone(),
        _ => {
            return Err(ApiError::internal(
                "accepted live command is missing its durable run identity",
            ));
        }
    };
    let accepted_is_stop = command.kind == "stop";
    let execution_binding = command.execution_binding.clone();
    let compute_already_published = execution_binding.is_some()
        && admission_snapshot.is_some_and(|admission| admission.session.run_id != accepted_run_id)
        && snapshot.session.run_id == accepted_run_id;
    crate::live_command_journal::mutate(&state, snapshot, |ledger| {
        // Docker Stop was admitted against its stage target before the
        // accepted run identity was attached to the journal command. Reusing
        // the stage-target validator here would reject the durable Run target
        // even though the transition fence has not changed.
        if !accepted_is_stop {
            validate_runtime_command_contract(state.current_command_journal_revision.load(std::sync::atomic::Ordering::Acquire),
                admission_snapshot.unwrap_or(snapshot),
                ledger,
                &command,
            )?;
        }
        reserve_command_ledger_entry(ledger)?;
        let mut accepted = command;
        accepted.seq = seq;
        ledger.push_back(TrackedCommandRecord {
            command: accepted,
            request_id: request_id.clone(),
            status: CommandLifecycleState::Accepted,
            dispatched_at_unix_ms: None,
            completed_at_unix_ms: None,
            completion_status: None,
            error: None,
        });
        Ok(((), true))
    })
    .await?;
    *next_sequence = seq;
    drop(next_sequence);
    drop(responses);

    let accepted_session_status = if accepted_is_stop {
        "stopping"
    } else {
        "waiting_for_compute"
    };
    let accepted_total_steps = snapshot
        .run
        .as_ref()
        .filter(|run| run.run_id == accepted_run_id)
        .map(|run| run.total_steps)
        .unwrap_or(1);

    // Keep the existing current-workspace read model as the only live status
    // surface. The accepted run is already durable at this point; this
    // publication merely moves the current view behind the same scheduler
    // gate and never makes the legacy scratch queue observable to a worker.
    drop(current);
    if !compute_already_published {
        let mut current = state.current_live_state.write().await;
        let snapshot = current
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            context,
            state
                .current_live_session_epoch
                .load(std::sync::atomic::Ordering::Acquire),
        )?;
        let artifact_dir = snapshot.session.artifact_dir.clone();
        let previous_run_matches = snapshot
            .run
            .as_ref()
            .is_some_and(|run| run.run_id == accepted_run_id);
        crate::session::apply_current_live_snapshot(
            snapshot,
            CurrentLiveSnapshotRequest {
                session_id: context.session_id.clone(),
                session: None,
                session_status: Some(accepted_session_status.into()),
                metadata: None,
                mesh_workspace: None,
                stage_execution: None,
                simulation_preparation: None,
                run: Some(RunManifest {
                    run_id: accepted_run_id,
                    session_id: context.session_id.clone(),
                    status: accepted_session_status.into(),
                    total_steps: accepted_total_steps,
                    final_time: None,
                    final_e_ex: None,
                    final_e_demag: None,
                    final_e_ext: None,
                    final_e_ani: None,
                    final_e_dmi: None,
                    final_e_rotated_dmi: None,
                    final_e_total: None,
                    artifact_dir,
                }),
                live_state: None,
                frozen_spins_runtime_status: None,
                coupled_checkpoint: None,
                latest_scalar_row: None,
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )?;
        // Keep the stage read model coherent with the journaled accepted
        // transition. A replaced run must not inherit the previous run's
        // stage list; the projector publishes the new run's catalog stages.
        if previous_run_matches {
            crate::session::set_current_live_stage_runtime_state(
                snapshot,
                crate::session::accepted_runtime_lifecycle_state(accepted_session_status),
            );
        } else {
            crate::session::clear_current_live_stage_execution(snapshot);
        }
        crate::session::refresh_runtime_status(snapshot);
    }
    let response = CommandResponse {
        accepted: true,
        command_id,
        request_id,
        execution_binding,
        error: None,
    };
    if let Some(key) = idempotency_key {
        let mut responses = state.current_command_responses.lock().await;
        responses.push_back((key, response.clone()));
        while responses.len() > 128 {
            responses.pop_front();
        }
    }
    // The accepted run is consumed by the durable runtime-service scheduler;
    // do not wake the legacy scratch consumer with an empty queue entry.
    if let Some(snapshot) = state.current_live_state.read().await.as_ref().cloned() {
        let display_revision = state.current_display_selection.read().await.revision;
        let realtime_state =
            crate::current_live_realtime_state_from_snapshot(&state, &snapshot, display_revision)
                .await;
        crate::publish_current_live_realtime_batch_changed(&state, &realtime_state, false, 0)
            .await?;
    }
    Ok(response)
}

/// Apply the minimum accepted Study read model synchronously.
///
/// This helper performs no async work and no durable store write. Callers that
/// commit a prepared RunIntent must build the candidate snapshot before the
/// commit, then assign it immediately after the synchronous commit while the
/// transition fence and current-live write guard are still held. That removes
/// the cancellation window in which a durable run could exist without a
/// current-live run/metadata binding.
pub(crate) fn apply_accepted_live_study_snapshot(
    snapshot: &mut SessionStateResponse,
    context: &crate::types::CurrentLiveRequestContext,
    session_epoch: u64,
    run_id: &str,
    step_ids: &[String],
    status: &str,
    metadata: Option<serde_json::Value>,
) -> Result<(), ApiError> {
    crate::ensure_current_live_request_context(snapshot, context, session_epoch)?;
    if snapshot
        .run
        .as_ref()
        .is_some_and(|existing| existing.run_id != run_id)
    {
        return Err(ApiError::conflict(
            "accepted_live_study_run_replaced_before_publication",
        ));
    }
    apply_accepted_live_run_snapshot(snapshot, &context.session_id, run_id, step_ids, status, metadata)
}

/// Prepare a whole-Study replacement before its durable RunIntent commit.
/// Replacing a different current run is allowed only when the request context
/// pins that exact terminal predecessor; active or foreign runs stay fenced.
pub(crate) fn prepare_accepted_live_study_snapshot(
    snapshot: &SessionStateResponse,
    context: &crate::types::CurrentLiveRequestContext,
    session_epoch: u64,
    run_id: &str,
    step_ids: &[String],
    status: &str,
    metadata: Option<serde_json::Value>,
) -> Result<SessionStateResponse, ApiError> {
    crate::ensure_current_live_request_context(snapshot, context, session_epoch)?;
    if let Some(existing) = snapshot
        .run
        .as_ref()
        .filter(|existing| existing.run_id != run_id)
    {
        if context.run_id.as_deref() != Some(existing.run_id.as_str()) {
            return Err(ApiError::conflict("request_context_stale"));
        }
        if !matches!(
            existing.status.as_str(),
            "completed" | "succeeded" | "failed" | "cancelled" | "stopped" | "closed"
        ) {
            return Err(ApiError::conflict(
                "accepted_live_study_run_replaced_before_publication",
            ));
        }
    }
    let mut next = snapshot.clone();
    apply_accepted_live_run_snapshot(
        &mut next,
        &context.session_id,
        run_id,
        step_ids,
        status,
        metadata,
    )?;
    Ok(next)
}

/// Build the replacement for an explicitly admitted Compute before its durable
/// commit. The captured context pins the predecessor even if it is terminal.
pub(crate) fn prepare_accepted_live_compute_snapshot(
    snapshot: &SessionStateResponse,
    context: &crate::types::CurrentLiveRequestContext,
    session_epoch: u64,
    run_id: &str,
    step_ids: &[String],
) -> Result<SessionStateResponse, ApiError> {
    crate::ensure_current_live_request_context(snapshot, context, session_epoch)?;
    let mut next = snapshot.clone();
    apply_accepted_live_run_snapshot(
        &mut next, &context.session_id, run_id, step_ids, "waiting_for_compute", None,
    )?;
    Ok(next)
}

fn apply_accepted_live_run_snapshot(
    snapshot: &mut SessionStateResponse,
    session_id: &str,
    run_id: &str,
    step_ids: &[String],
    status: &str,
    metadata: Option<serde_json::Value>,
) -> Result<(), ApiError> {
    if step_ids.is_empty() {
        return Err(ApiError::internal("accepted run publication has no planned steps"));
    }
    if !matches!(status, "waiting_for_solve" | "waiting_for_compute" | "running") {
        return Err(ApiError::internal("accepted run publication has an invalid live status"));
    }
    let artifact_dir = snapshot.session.artifact_dir.clone();
    // A newly bound accepted run publishes its planned stage list at once so
    // `/simulation/stages/execution` is not empty while the projector waits
    // for the first durable catalog revision. A re-publication of the same
    // run keeps the projector-owned stage lifecycle and only moves the
    // runtime state below.
    let rebinding_same_run = snapshot
        .run
        .as_ref()
        .is_some_and(|existing| existing.run_id == run_id)
        && snapshot.stage_execution.is_some();
    let initial_stage_execution = (!rebinding_same_run)
        .then(|| crate::session::accepted_initial_stage_execution(step_ids, status));
    crate::session::apply_current_live_snapshot(
        snapshot,
        CurrentLiveSnapshotRequest {
            session_id: session_id.to_string(),
            session: None,
            session_status: Some(status.to_string()),
            metadata,
            mesh_workspace: None,
            stage_execution: initial_stage_execution,
            simulation_preparation: None,
            run: Some(RunManifest {
                run_id: run_id.to_string(),
                session_id: session_id.to_string(),
                status: status.to_string(),
                total_steps: step_ids.len(),
                final_time: None,
                final_e_ex: None,
                final_e_demag: None,
                final_e_ext: None,
                final_e_ani: None,
                final_e_dmi: None,
                final_e_rotated_dmi: None,
                final_e_total: None,
                artifact_dir,
            }),
            live_state: None,
            frozen_spins_runtime_status: None,
            coupled_checkpoint: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        },
    )?;
    if rebinding_same_run {
        crate::session::set_current_live_stage_runtime_state(
            snapshot,
            crate::session::accepted_runtime_lifecycle_state(status),
        );
        crate::session::refresh_runtime_status(snapshot);
    }
    Ok(())
}

/// Publish a mesh/preparation command after its canonical receipt and read
/// model have been committed. Docker API-only has no legacy queue consumer, so
/// this command is completed by the preparation adapter itself and remains
/// visible through the ordinary command journal/realtime resources.
fn complete_reserved_preparation_command_in_ledger(
    ledger: &mut std::collections::VecDeque<TrackedCommandRecord>,
    command_id: &str,
    completed_at_unix_ms: u128,
) -> (bool, bool) {
    let Some(record) = ledger
        .iter_mut()
        .find(|record| record.command.command_id == command_id)
    else {
        return (false, false);
    };
    if matches!(
        record.status,
        CommandLifecycleState::Completed
            | CommandLifecycleState::Failed
            | CommandLifecycleState::Rejected
    ) {
        return (true, false);
    }
    record.status = CommandLifecycleState::Completed;
    record.completed_at_unix_ms = Some(completed_at_unix_ms);
    record.completion_status = Some(crate::types::CommandCompletionState::Completed);
    record.error = None;
    (true, true)
}

/// Complete only the already-reserved command identified by `command_id`.
/// Preparation may advance mesh revisions, so this transition intentionally
/// does not re-run the command's admission preconditions.
async fn publish_completed_preparation_command_impl_with_context_under_transition(
    state: Arc<AppState>,
    headers: &HeaderMap,
    command: SessionCommand,
    context: &crate::types::CurrentLiveRequestContext,
) -> Result<CommandResponse, ApiError> {
    let current = state.current_live_state.read().await;
    let snapshot = current
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;

    let idempotency_key = command_request_key(headers);
    let cached_response = {
        let responses = state.current_command_responses.lock().await;
        idempotency_key.as_ref().and_then(|key| {
            responses
                .iter()
                .find(|(cached, _)| cached == key)
                .map(|(_, response)| response.clone())
        })
    };
    let command_id = command.command_id.clone();
    let request_id = command_request_id(headers);
    let completed_at_unix_ms = crate::session::unix_time_millis_now();
    let found = crate::live_command_journal::mutate(&state, snapshot, |ledger| {
        Ok(complete_reserved_preparation_command_in_ledger(
            ledger,
            &command_id,
            completed_at_unix_ms,
        ))
    })
    .await?;
    if !found {
        if let Some(response) = cached_response.as_ref() {
            drop(current);
            return Ok(response.clone());
        }
        return Err(ApiError::conflict(
            "accepted preparation command journal record is missing",
        ));
    }
    drop(current);

    let had_cached_response = cached_response.is_some();
    let response = cached_response.unwrap_or_else(|| CommandResponse {
        accepted: true,
        command_id,
        request_id,
        execution_binding: None,
        error: None,
    });
    if !had_cached_response {
        if let Some(key) = idempotency_key {
            let mut responses = state.current_command_responses.lock().await;
            responses.push_back((key, response.clone()));
            while responses.len() > 128 {
                responses.pop_front();
            }
        }
    }
    if let Some(snapshot) = state.current_live_state.read().await.as_ref().cloned() {
        let display_revision = state.current_display_selection.read().await.revision;
        let realtime_state =
            crate::current_live_realtime_state_from_snapshot(&state, &snapshot, display_revision)
                .await;
        crate::publish_current_live_realtime_batch_changed(&state, &realtime_state, false, 0)
            .await?;
    }
    Ok(response)
}

fn terminalize_reserved_preparation_command_in_ledger(
    ledger: &mut std::collections::VecDeque<TrackedCommandRecord>,
    command_id: &str,
    completion: crate::types::CommandCompletionState,
    completed_at_unix_ms: u128,
    error_message: &str,
) -> bool {
    let Some(record) = ledger
        .iter_mut()
        .find(|record| record.command.command_id == command_id)
    else {
        return false;
    };
    if matches!(
        record.status,
        CommandLifecycleState::Completed
            | CommandLifecycleState::Failed
            | CommandLifecycleState::Rejected
    ) {
        return false;
    }
    record.status = if completion == crate::types::CommandCompletionState::Failed {
        CommandLifecycleState::Failed
    } else {
        CommandLifecycleState::Completed
    };
    record.completed_at_unix_ms = Some(completed_at_unix_ms);
    record.completion_status = Some(completion);
    record.error = Some(error_message.to_string());
    true
}

/// Turn an already-reserved preparation command terminal when the accepted
/// preparation poll fails. The context fence is checked before the journal
/// mutation so a replacement session cannot inherit an old command outcome.
async fn mark_reserved_preparation_command_terminal_if_current(
    state: &Arc<AppState>,
    context: &crate::types::CurrentLiveRequestContext,
    command_id: &str,
    completion: crate::types::CommandCompletionState,
    error_message: &str,
) -> Result<(), ApiError> {
    let current = state.current_live_state.read().await;
    let Some(snapshot) = current.as_ref() else {
        return Ok(());
    };
    if crate::ensure_current_live_request_context(
        snapshot,
        context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )
    .is_err()
    {
        return Ok(());
    }
    let completed_at_unix_ms = crate::session::unix_time_millis_now();
    crate::live_command_journal::mutate(state, snapshot, |ledger| {
        Ok((
            (),
            terminalize_reserved_preparation_command_in_ledger(
                ledger,
                command_id,
                completion,
                completed_at_unix_ms,
                error_message,
            ),
        ))
    })
    .await
}

pub(crate) fn reserve_command_ledger_entry(
    ledger: &mut std::collections::VecDeque<TrackedCommandRecord>,
) -> Result<(), ApiError> {
    while ledger.len() >= 256 {
        let index = ledger
            .iter()
            .position(|record| !is_active_mesh_or_compute_command(record))
            .ok_or_else(|| {
                ApiError::conflict("The command ledger is full of active mesh or compute commands.")
            })?;
        ledger.remove(index);
    }
    Ok(())
}

async fn reject_session_command_impl_with_context(
    state: Arc<AppState>,
    headers: &HeaderMap,
    mut command: SessionCommand,
    error: String,
    context: Option<&crate::types::CurrentLiveRequestContext>,
) -> Result<CommandResponse, ApiError> {
    let _transition = if context.is_some() {
        Some(state.current_live_session_transition.lock().await)
    } else {
        None
    };
    let snapshot = {
        let current = state.current_live_state.read().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        if let Some(context) = context {
            crate::ensure_current_live_request_context(
                snapshot,
                context,
                state
                    .current_live_session_epoch
                    .load(std::sync::atomic::Ordering::Acquire),
            )?;
        }
        snapshot.clone()
    };

    if let Some(idempotency_key) = command_request_key(headers) {
        let responses = state.current_command_responses.lock().await;
        if let Some(response) = responses
            .iter()
            .find(|(key, _)| key == &idempotency_key)
            .map(|(_, response)| response.clone())
        {
            return Ok(response);
        }
    }

    let mut next_sequence = state.current_control_next_seq.lock().await;
    let seq = next_sequence
        .checked_add(1)
        .ok_or_else(|| ApiError::internal("current command sequence exhausted"))?;
    command.seq = seq;
    let command_id = command.command_id.clone();
    let request_id = command_request_id(headers);
    let completed_at_unix_ms = command.created_at_unix_ms;
    crate::live_command_journal::mutate(&state, &snapshot, |ledger| {
        reserve_command_ledger_entry(ledger)?;
        ledger.push_back(TrackedCommandRecord {
            command,
            request_id: request_id.clone(),
            status: CommandLifecycleState::Rejected,
            dispatched_at_unix_ms: None,
            completed_at_unix_ms: Some(completed_at_unix_ms),
            completion_status: Some(crate::types::CommandCompletionState::Rejected),
            error: Some(error.clone()),
        });
        Ok(((), true))
    })
    .await?;
    *next_sequence = seq;
    drop(next_sequence);

    let response = CommandResponse {
        accepted: false,
        command_id,
        request_id,
        execution_binding: None,
        error: Some(error),
    };
    if let Some(idempotency_key) = command_request_key(headers) {
        let mut responses = state.current_command_responses.lock().await;
        responses.push_back((idempotency_key, response.clone()));
        while responses.len() > 128 {
            responses.pop_front();
        }
    }

    if let Some(snapshot) = state.current_live_state.read().await.as_ref().cloned() {
        if let Some(context) = context {
            crate::ensure_current_live_request_context(
                &snapshot,
                context,
                state
                    .current_live_session_epoch
                    .load(std::sync::atomic::Ordering::Acquire),
            )?;
        }
        let display_revision = state.current_display_selection.read().await.revision;
        let realtime_state =
            crate::current_live_realtime_state_from_snapshot(&state, &snapshot, display_revision)
                .await;
        crate::publish_current_live_realtime_batch_changed(&state, &realtime_state, false, 0)
            .await?;
    }

    Ok(response)
}

fn validate_initial_state_command(req: &StructuredCommandRequest) -> Result<(), ApiError> {
    let (kind, intent, accepts_initial_state) = match req {
        StructuredCommandRequest::Run { intent, .. } => ("run", intent, true),
        StructuredCommandRequest::Relax { intent, .. } => ("relax", intent, true),
        StructuredCommandRequest::Solve { intent, .. } => ("solve", intent, true),
        StructuredCommandRequest::Pause { intent } => ("pause", intent, false),
        StructuredCommandRequest::Resume { intent } => ("resume", intent, false),
        StructuredCommandRequest::Stop { intent } => ("stop", intent, false),
        StructuredCommandRequest::Skip { intent } => ("skip", intent, false),
        StructuredCommandRequest::SaveVtk { intent } => ("save_vtk", intent, false),
        StructuredCommandRequest::ComputeFields { intent } => ("compute_fields", intent, false),
        StructuredCommandRequest::ComputeEnergies { intent } => {
            ("compute_energies", intent, false)
        }
        StructuredCommandRequest::Close { intent } => ("close", intent, false),
        StructuredCommandRequest::MeshBuild { intent, .. } => ("mesh_build", intent, false),
        StructuredCommandRequest::FdmGridRefresh { intent, .. } => {
            ("fdm_grid_refresh", intent, false)
        }
        StructuredCommandRequest::SetSolverProfile { intent, .. } => {
            ("set_solver_profile", intent, false)
        }
    };
    if !accepts_initial_state && intent.initial_state.is_some() {
        return Err(ApiError::unprocessable_with_code(
            "initial_state_command_unsupported",
            format!("initial_state is supported only for run, relax, and solve commands; got `{kind}`"),
        ));
    }
    Ok(())
}

fn command_request_key(headers: &HeaderMap) -> Option<String> {
    headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn command_request_id(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

pub(crate) fn new_session_command(command_id: String, kind: &str, created_at_unix_ms: u128) -> SessionCommand {
    SessionCommand {
        seq: 0,
        command_id,
        kind: kind.to_string(),
        created_at_unix_ms,
        target: None,
        execution_binding: None,
        reason: None,
        precondition: None,
        client_intent_id: None,
        requested_at_unix_ms: None,
        initial_state: None,
        until_seconds: None,
        max_steps: None,
        torque_tolerance: None,
        energy_tolerance: None,
        integrator: None,
        fixed_timestep: None,
        max_error: None,
        solver_policy: None,
        gpu_override: None,
        relax_algorithm: None,
        relax_alpha: None,
        mesh_options: None,
        mesh_target: None,
        mesh_reason: None,
        state_path: None,
        state_format: None,
        state_dataset: None,
        state_sample_index: None,
        display_selection: None,
        preview_config: None,
        stages: None,
        profile: None,
        frozen_spins_runtime_plan_binding: None,
        field_materialization_requirements: Vec::new(),
        allow_canonical_scene_fallback: false,
    }
}

fn compute_fields_materialization_requirements(
    snapshot: &SessionStateResponse,
) -> Vec<FieldMaterializationRequirement> {
    let has_resolved_plan_registry = snapshot
        .capabilities
        .as_ref()
        .and_then(|capabilities| capabilities.resolved_quantity_registry.as_ref())
        .is_some_and(|registry| {
            registry.source == fullmag_runner::QuantityProviderRegistrySource::ResolvedPlan
        });
    if !has_resolved_plan_registry {
        return Vec::new();
    }

    let canonical_ids = fullmag_runner::quantities::field_materialization_quantity_ids();
    let supported_quantity_ids = supported_materialization_quantity_ids(snapshot, &canonical_ids);
    if supported_quantity_ids.is_empty() {
        return Vec::new();
    }
    let is_multilayer = snapshot_is_fdm_multilayer(snapshot);
    let airbox_carriers = ["H_demag", "H_eff"].into_iter().filter_map(|quantity| {
        if !is_multilayer || !supported_quantity_ids.contains(&quantity) { return None; }
        let carrier = crate::router_v2::handlers::data::fields::load_fdm_multilayer_airbox_carrier_for_quantity(snapshot, quantity)
            .ok().flatten()?;
        if !carrier.published_quantities.contains(quantity)
            || carrier.unavailable_quantities.contains_key(quantity) { return None; }
        Some((quantity, carrier.carrier_fingerprint))
    }).collect::<Vec<_>>();
    // Layer-native demag is a full magnetic-domain quantity even when a
    // separate target-only Airbox is configured. An absent Airbox must not
    // prevent native H_demag/H_eff materialization for an ordinary stack.
    let quantity_ids = supported_quantity_ids;
    let generation_id = domain_generation_id(snapshot);
    let mut requirements = Vec::new();
    if !quantity_ids.is_empty() {
        requirements.push(FieldMaterializationRequirement {
            quantity_ids: quantity_ids.into_iter().map(ToString::to_string).collect(),
            scope_kind: "full".to_string(),
            scope_id: None,
            generation_id: generation_id.clone(),
            carrier_fingerprint: None,
        });
    }

    for (quantity, carrier_fingerprint) in airbox_carriers {
        requirements.push(FieldMaterializationRequirement {
            quantity_ids: vec![quantity.to_string()],
            scope_kind: "airbox".to_string(),
            scope_id: Some("airbox".to_string()),
            generation_id: generation_id.clone(),
            carrier_fingerprint: Some(carrier_fingerprint),
        });
    }
    requirements
}

fn supported_materialization_quantity_ids<'a>(
    snapshot: &SessionStateResponse,
    canonical_ids: &'a [&'a str],
) -> Vec<&'a str> {
    let Some(capabilities) = snapshot.capabilities.as_ref() else {
        return Vec::new();
    };
    let precision = snapshot
        .session
        .resolved_precision
        .as_deref()
        .unwrap_or(snapshot.session.precision.as_str());
    supported_materialization_quantity_ids_for_capabilities(capabilities, precision, canonical_ids)
}

fn supported_materialization_quantity_ids_for_capabilities<'a>(
    capabilities: &fullmag_runner::BackendCapabilities,
    precision: &str,
    canonical_ids: &'a [&'a str],
) -> Vec<&'a str> {
    canonical_ids
        .iter()
        .copied()
        .filter(|quantity_id| {
            let Some(spec) = quantity_spec(quantity_id) else {
                return false;
            };
            let resolved = fullmag_runner::resolve_quantity_capability(
                capabilities,
                spec,
                fullmag_runner::ResolvedQuantityCapabilityContext {
                    scope: spec.domain.as_str(),
                    precision,
                    materialization:
                        fullmag_runner::QuantityMaterializationCapability::Unmaterialized,
                    carriers: Vec::new(),
                },
            );
            resolved.request == fullmag_runner::QuantityRequestCapability::FieldVector
                && resolved.materialization
                    != fullmag_runner::QuantityMaterializationCapability::Unavailable
        })
        .collect()
}

fn snapshot_is_fdm_multilayer(snapshot: &SessionStateResponse) -> bool {
    snapshot
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("artifact_layout"))
        .and_then(|layout| layout.get("backend"))
        .and_then(serde_json::Value::as_str)
        == Some("fdm_multilayer")
        || snapshot
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.get("execution_plan"))
            .and_then(|plan| plan.get("backend_plan"))
            .and_then(|plan| plan.get("kind"))
            .and_then(serde_json::Value::as_str)
            == Some("fdm_multilayer")
}

pub(crate) fn command_from_structured(
    req: StructuredCommandRequest,
    command_id: String,
    created_at_unix_ms: u128,
) -> SessionCommand {
    match req {
        StructuredCommandRequest::Run {
            intent,
            until_seconds,
            max_steps,
            integrator,
            fixed_timestep,
            solver_policy,
            gpu_override,
        } => {
            let mut command = new_session_command(command_id, "run", created_at_unix_ms);
            apply_command_intent(
                &mut command,
                intent,
                RuntimeCommandTarget::Run { run_id: None },
            );
            command.until_seconds = until_seconds;
            command.max_steps = max_steps;
            command.integrator = integrator;
            command.fixed_timestep = fixed_timestep;
            command.solver_policy = solver_policy;
            command.gpu_override = gpu_override;
            command
        }
        StructuredCommandRequest::Relax {
            intent,
            until_seconds,
            max_relaxation_time_s,
            max_steps,
            torque_tolerance_apm,
            torque_tolerance_t,
            torque_tolerance,
            energy_tolerance,
            energy_tolerance_j,
            relax_algorithm,
            relax_alpha,
            fixed_timestep,
            max_error,
            solver_policy,
            gpu_override,
        } => {
            let mut command = new_session_command(command_id, "relax", created_at_unix_ms);
            apply_command_intent(
                &mut command,
                intent,
                RuntimeCommandTarget::Run { run_id: None },
            );
            command.until_seconds = max_relaxation_time_s.or(until_seconds);
            command.max_steps = max_steps;
            command.torque_tolerance = torque_tolerance_apm
                .or(torque_tolerance)
                .or_else(|| torque_tolerance_t.map(|value| value / MU0_T_PER_APM));
            command.energy_tolerance = energy_tolerance_j.or(energy_tolerance);
            command.relax_algorithm = relax_algorithm.map(|algorithm| algorithm.as_str().into());
            command.relax_alpha = relax_alpha;
            command.fixed_timestep = fixed_timestep;
            command.max_error = max_error;
            command.solver_policy = solver_policy;
            command.gpu_override = gpu_override;
            command
        }
        StructuredCommandRequest::Pause { intent } => {
            let mut command = new_session_command(command_id, "pause", created_at_unix_ms);
            apply_command_intent(
                &mut command,
                intent,
                RuntimeCommandTarget::CurrentStage { stage_id: None },
            );
            command
        }
        StructuredCommandRequest::Resume { intent } => {
            let mut command = new_session_command(command_id, "resume", created_at_unix_ms);
            apply_command_intent(
                &mut command,
                intent,
                RuntimeCommandTarget::CurrentStage { stage_id: None },
            );
            command
        }
        StructuredCommandRequest::Stop { intent } => {
            let mut command = new_session_command(command_id, "stop", created_at_unix_ms);
            apply_command_intent(
                &mut command,
                intent,
                RuntimeCommandTarget::CurrentStage { stage_id: None },
            );
            command
        }
        StructuredCommandRequest::Skip { intent } => {
            let mut command = new_session_command(command_id, "skip", created_at_unix_ms);
            apply_command_intent(
                &mut command,
                intent,
                RuntimeCommandTarget::CurrentStage { stage_id: None },
            );
            command
        }
        StructuredCommandRequest::SaveVtk { intent } => {
            let mut command = new_session_command(command_id, "save_vtk", created_at_unix_ms);
            apply_command_intent(
                &mut command,
                intent,
                RuntimeCommandTarget::CurrentStage { stage_id: None },
            );
            command
        }
        StructuredCommandRequest::Solve {
            intent,
            gpu_override,
        } => {
            let mut command = new_session_command(command_id, "solve", created_at_unix_ms);
            apply_command_intent(&mut command, intent, RuntimeCommandTarget::Study);
            command.gpu_override = gpu_override;
            command
        }
        StructuredCommandRequest::ComputeFields { intent } => {
            let mut command = new_session_command(command_id, "compute_fields", created_at_unix_ms);
            apply_command_intent(&mut command, intent, RuntimeCommandTarget::Study);
            command
        }
        StructuredCommandRequest::ComputeEnergies { intent } => {
            let mut command =
                new_session_command(command_id, "compute_energies", created_at_unix_ms);
            apply_command_intent(&mut command, intent, RuntimeCommandTarget::Study);
            command
        }
        StructuredCommandRequest::Close { intent } => {
            let mut command = new_session_command(command_id, "close", created_at_unix_ms);
            apply_command_intent(
                &mut command,
                intent,
                RuntimeCommandTarget::Run { run_id: None },
            );
            command
        }
        StructuredCommandRequest::MeshBuild {
            intent,
            mesh_options,
            mesh_target,
            mesh_reason,
        } => {
            let mut command = new_session_command(command_id, "remesh", created_at_unix_ms);
            apply_command_intent(&mut command, intent, RuntimeCommandTarget::Study);
            command.mesh_options = mesh_options;
            command.mesh_target = mesh_target;
            command.mesh_reason = mesh_reason;
            command
        }
        StructuredCommandRequest::FdmGridRefresh {
            intent,
            mesh_options,
        } => {
            let mut command =
                new_session_command(command_id, "fdm_grid_refresh", created_at_unix_ms);
            apply_command_intent(&mut command, intent, RuntimeCommandTarget::Study);
            command.mesh_options = mesh_options;
            command
        }
        StructuredCommandRequest::SetSolverProfile { intent, profile } => {
            let mut command =
                new_session_command(command_id, "set_solver_profile", created_at_unix_ms);
            apply_command_intent(&mut command, intent, RuntimeCommandTarget::Study);
            command.profile =
                Some(serde_json::to_value(profile).unwrap_or(serde_json::Value::Null));
            command
        }
    }
}

fn apply_command_intent(
    command: &mut SessionCommand,
    intent: RuntimeCommandIntent,
    default_target: RuntimeCommandTarget,
) {
    command.target = Some(intent.target.unwrap_or(default_target));
    command.reason = intent
        .reason
        .map(|reason| reason.trim().to_string())
        .filter(|reason| !reason.is_empty());
    command.precondition = intent.precondition;
    command.client_intent_id = intent.client_intent_id;
    command.requested_at_unix_ms = intent.requested_at_unix_ms;
    command.initial_state = intent.initial_state;
    command.allow_canonical_scene_fallback = intent.allow_canonical_scene_fallback;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schemas::diagnostics::SolverProfileCommandConfig;
    use crate::session::default_current_live_state;
    use crate::types::CurrentLiveSnapshotRequest;

    #[test]
    fn live_command_submission_does_not_embed_mesh_preparation_future() {
        let headers = HeaderMap::new();
        let request = StructuredCommandRequest::FdmGridRefresh {
            intent: RuntimeCommandIntent::default(),
            mesh_options: None,
        };
        let submission = submit_structured_command_impl_with_context(
            crate::router_v2::tests::test_app_state(),
            &headers,
            request,
            None,
        );
        let size = std::mem::size_of_val(&submission);
        assert!(
            size <= 64 * 1024,
            "inline live command future is {size} bytes"
        );
    }

    #[test]
    fn woodpile_lowering_preserves_the_owner_and_rejects_singular_contact() {
        let mut geometry = SceneGeometry {
            geometry_name: None,
            source_asset: None,
            geometry_kind: "Woodpile".into(),
            geometry_params: serde_json::json!({"mode": "partition", "layers": 2}),
            bounds_min: None,
            bounds_max: None,
        };
        let lowered = scene_geometry_entry(&geometry, "object-17", "object-17", 0).unwrap();
        let value = serde_json::to_value(lowered).unwrap();
        assert_eq!(value["kind"], "woodpile");
        assert_eq!(value["name"], "object-17");
        assert_eq!(value["mode"], "partition");
        assert_eq!(value["axis_spacing"], 1.8e-8);
        geometry.geometry_params["axis_spacing"] = serde_json::json!(2e-8);
        assert!(scene_geometry_entry(&geometry, "object-17", "object-17", 0).is_err());
    }

    #[test]
    fn identity_geometry_transform_preserves_region_target_name() {
        let geometry = SceneGeometry {
            geometry_name: None,
            source_asset: None,
            geometry_kind: "Transform".to_string(),
            geometry_params: serde_json::json!({
                "transform": {},
                "child": {
                    "geometry_kind": "Sphere",
                    "geometry_params": { "radius": 1e-9 },
                },
            }),
            bounds_min: None,
            bounds_max: None,
        };

        let lowered = scene_geometry_entry(&geometry, "magnet-1", "magnet-1", 0).unwrap();

        assert!(matches!(lowered, GeometryEntryIR::Sphere { .. }));
        assert_eq!(lowered.name(), "magnet-1");
    }

    fn resolved_capability_fixture() -> fullmag_runner::BackendCapabilities {
        fullmag_runner::BackendCapabilities {
            engine_id: fullmag_runner::RuntimeEngineId::FdmCpuReference,
            capability_profile_version: "test".to_string(),
            supported_terms: Vec::new(),
            term_scopes: std::collections::BTreeMap::new(),
            feature_capabilities: std::collections::BTreeMap::new(),
            supported_demag_realizations: Vec::new(),
            preview_quantities: vec![
                "m".to_string(),
                "H_demag".to_string(),
                "spin_current_tensor".to_string(),
            ],
            snapshot_quantities: Vec::new(),
            scalar_outputs: vec!["E_total".to_string()],
            resolved_quantity_registry: Some(
                fullmag_runner::ResolvedQuantityProviderRegistry::from_resolved_plan(
                    "fdm_cpu_reference",
                    "double",
                    ["m", "H_demag", "spin_current_tensor"],
                    ["E_total"],
                ),
            ),
            approximate_operators: Vec::new(),
            supports_frequency_response: false,
            supports_coupled_magnetoelastic_quasistatic: false,
            supports_coupled_magnetoelastic_elastodynamic: false,
            supports_frequency_domain_elastodynamics: false,
            supports_coupled_eigenmodes: false,
            supports_lossy_fallback_override: false,
        }
    }

    fn compatibility_capability_fixture() -> fullmag_runner::BackendCapabilities {
        let mut capabilities = resolved_capability_fixture();
        let registry = capabilities
            .resolved_quantity_registry
            .as_mut()
            .expect("resolved registry fixture");
        registry.source = fullmag_runner::QuantityProviderRegistrySource::CompatibilityProfile;
        capabilities
    }

    fn journal_command(command_id: &str, kind: &str) -> SessionCommand {
        serde_json::from_value(serde_json::json!({
            "seq": 7,
            "command_id": command_id,
            "kind": kind,
            "created_at_unix_ms": 1_700_000_000_000u128
        }))
        .expect("minimal journal command fixture should deserialize")
    }

    #[test]
    fn exact_authored_run_uses_the_pinned_stage_horizon() {
        let request: StructuredCommandRequest = serde_json::from_value(serde_json::json!({
            "kind": "run", "target": {"kind": "stage_id", "stage_id": "run-b"}
        })).unwrap();
        validate_authored_run_target(&request).unwrap();
        let command = command_from_structured(request, "cmd-run-b".into(), 1);
        assert!(command.until_seconds.is_none());
        assert!(matches!(command.target,
            Some(RuntimeCommandTarget::StageId { stage_id }) if stage_id == "run-b"));

        let missing_target: StructuredCommandRequest = serde_json::from_value(
            serde_json::json!({"kind": "run"}),
        ).unwrap();
        assert!(validate_authored_run_target(&missing_target).is_err());
    }

    #[test]
    fn stage_control_uses_the_published_active_stage_identity() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(
            serde_json::json!({"session_id": "skip-stage-session"}),
        ).unwrap();
        let mut snapshot = default_current_live_state(&request);
        snapshot.stage_execution = Some(serde_json::from_value(serde_json::json!({
            "total_stages": 2,
            "active_stage_index": 1,
            "runtime_state": "running",
            "stages": [
                {"stage_id": "relax-a", "status": "completed"},
                {"stage_id": "relax-b", "status": "running"}
            ]
        })).unwrap());
        let mut command = journal_command("skip-active", "skip");
        command.target = Some(RuntimeCommandTarget::StageId { stage_id: "relax-b".into() });
        validate_stage_control_target(&snapshot, &command).unwrap();
        command.target = Some(RuntimeCommandTarget::StageId { stage_id: "relax-a".into() });
        assert!(validate_stage_control_target(&snapshot, &command).is_err());
    }

    #[test]
    fn initial_state_is_rejected_for_stop_before_legacy_command_routing() {
        let request = StructuredCommandRequest::Stop {
            intent: RuntimeCommandIntent {
                initial_state: Some(crate::schemas::commands::RuntimeInitialStateRequest::DefaultForTarget),
                ..RuntimeCommandIntent::default()
            },
        };

        let error = validate_initial_state_command(&request)
            .expect_err("Stop must reject an initial-state request before command routing");
        assert_eq!(error.code.as_deref(), Some("initial_state_command_unsupported"));
    }

    #[test]
    fn structured_run_transports_initial_state_into_session_command() {
        let request = serde_json::from_value(serde_json::json!({
            "kind": "run",
            "until_seconds": 1.0,
            "initial_state": {"kind": "latest_compatible_state"}
        }))
        .expect("structured request should decode");
        let command = command_from_structured(request, "command-initial-state".into(), 1);

        assert_eq!(
            serde_json::to_value(command.initial_state).unwrap(),
            serde_json::json!({"kind": "latest_compatible_state"})
        );
    }

    fn accepted_preparation_record(command_id: &str, kind: &str) -> TrackedCommandRecord {
        TrackedCommandRecord {
            command: journal_command(command_id, kind),
            request_id: Some(format!("request-{command_id}")),
            status: CommandLifecycleState::Accepted,
            dispatched_at_unix_ms: None,
            completed_at_unix_ms: None,
            completion_status: None,
            error: None,
        }
    }

    #[test]
    fn accepted_compute_preparation_publishes_typed_running_stage_without_solver_progress() {
        let preparation = accepted_compute_preparation_snapshot("fm-preparing-1", 4, 1_700_000_001_000);

        assert_eq!(preparation.preparation_id, "live-command-fm-preparing-1");
        assert_eq!(preparation.revision, 4);
        assert_eq!(preparation.status, "running");
        assert_eq!(preparation.active_stage_id.as_deref(), Some("script_materialization"));
        assert_eq!(preparation.stages.len(), 9);
        let active = preparation
            .stages
            .iter()
            .find(|stage| stage.id == "script_materialization")
            .expect("script materialization stage");
        assert_eq!(active.status, "active");
        assert_eq!(active.started_at_unix_ms, Some(1_700_000_001_000));
        assert!(active.progress_percent.is_none());
        assert!(preparation.failure.is_none());
        assert!(preparation.log_tail[0].message.contains("solver has not started"));
    }

    #[test]
    fn accepted_compute_preparation_blocks_a_second_run_admission() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(
            serde_json::json!({"session_id": "compute-preparation-admission"}),
        )
        .expect("minimal live snapshot request");
        let snapshot = default_current_live_state(&request);
        let ledger = std::collections::VecDeque::from([accepted_preparation_record(
            "preparing-solve",
            "solve",
        )]);
        let second = journal_command("second-solve", "solve");

        let error = validate_runtime_command_contract(0, &snapshot, &ledger, &second)
            .expect_err("only one accepted Compute may prepare at a time");
        assert_eq!(error.code.as_deref(), Some("accepted_compute_preparation_in_progress"));
    }

    #[test]
    fn accepted_compute_preparation_is_not_advertised_as_cancellable_before_run_binding() {
        let ledger = std::collections::VecDeque::from([accepted_preparation_record(
            "preparing-solve",
            "solve",
        )]);

        assert!(has_active_unbound_accepted_compute(&ledger, None));

        let mut bound = ledger;
        bound[0].command.execution_binding = Some(CommandExecutionBinding {
            requested_target: Some(RuntimeCommandTarget::Study),
            run_id: "run-ready".into(),
            step_id: None,
        });
        bound[0].command.target = Some(RuntimeCommandTarget::Run {
            run_id: Some("run-ready".into()),
        });
        assert!(!has_active_unbound_accepted_compute(&bound, None));
    }

    #[test]
    fn runtime_command_precondition_uses_published_durable_revision() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(
            serde_json::json!({"session_id": "durable-command-revision"}),
        ).expect("minimal request");
        let snapshot = default_current_live_state(&request);
        let ledger = std::collections::VecDeque::from([
            accepted_preparation_record("prior-solve", "solve"),
        ]);
        let mut command = journal_command("fields-after-solve", "compute_fields");
        let published = crate::session::command_ledger_revisions(&ledger, 7).commands_revision;
        assert_eq!(published, 7);
        command.precondition = Some(RuntimeCommandPrecondition {
            command_revision: Some(published),
            ..RuntimeCommandPrecondition::default()
        });
        validate_runtime_command_preconditions(7, &snapshot, &ledger, &command)
            .expect("published durable revision remains valid after lifecycle updates");
        for stale in [0, 1, 6, 8] {
            command.precondition.as_mut().unwrap().command_revision = Some(stale);
            assert!(validate_runtime_command_preconditions(7, &snapshot, &ledger, &command)
                .expect_err("stale revision, including ledger count, must fail")
                .message.contains("command_revision precondition failed"));
        }
        command.precondition.as_mut().unwrap().command_revision = Some(1);
        validate_runtime_command_preconditions(0, &snapshot, &ledger, &command)
            .expect("non-durable legacy ledger retains published count semantics");
    }

    #[test]
    fn accepted_preparation_completion_keeps_reserved_record_after_mesh_revision_moves() {
        let mut command = journal_command("accepted-remesh", "remesh");
        command.precondition = Some(RuntimeCommandPrecondition {
            mesh_revision: Some(41),
            ..RuntimeCommandPrecondition::default()
        });
        let mut ledger = std::collections::VecDeque::from([accepted_preparation_record(
            "accepted-remesh",
            "remesh",
        )]);
        ledger.front_mut().expect("reserved record").command = command.clone();

        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "preparation-mesh-revision"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut post_preparation = default_current_live_state(&request);
        post_preparation.mesh_revision = 42;
        assert!(validate_runtime_command_preconditions(0, &post_preparation, &ledger, &command)
            .expect_err("the old optimistic mesh revision is stale after preparation")
            .message
            .contains("mesh_revision precondition failed"));

        let (found, changed) = complete_reserved_preparation_command_in_ledger(
            &mut ledger,
            "accepted-remesh",
            1_700_000_001_000,
        );
        assert!((found, changed) == (true, true));
        let record = ledger.front().expect("reserved record remains present");
        assert_eq!(record.command.command_id, "accepted-remesh");
        assert_eq!(
            record
                .command
                .precondition
                .as_ref()
                .and_then(|precondition| precondition.mesh_revision),
            Some(41)
        );
        assert_eq!(record.status, CommandLifecycleState::Completed);
        assert_eq!(
            record.completion_status,
            Some(crate::types::CommandCompletionState::Completed)
        );
        assert_eq!(record.completed_at_unix_ms, Some(1_700_000_001_000));
        assert!(record.error.is_none());
    }

    #[test]
    fn preparation_failure_and_stop_terminalize_only_their_reserved_records() {
        let mut ledger = std::collections::VecDeque::from([
            accepted_preparation_record("preparation-failed", "remesh"),
            accepted_preparation_record("preparation-stop", "stop"),
        ]);

        assert!(terminalize_reserved_preparation_command_in_ledger(
            &mut ledger,
            "preparation-failed",
            crate::types::CommandCompletionState::Failed,
            1_700_000_001_100,
            "native preparation failed",
        ));
        let failed = ledger.front().expect("failed preparation record");
        assert_eq!(failed.status, CommandLifecycleState::Failed);
        assert_eq!(
            failed.completion_status,
            Some(crate::types::CommandCompletionState::Failed)
        );
        assert_eq!(failed.error.as_deref(), Some("native preparation failed"));
        assert_eq!(
            ledger
                .get(1)
                .expect("stop record must remain reserved")
                .status,
            CommandLifecycleState::Accepted
        );

        assert!(terminalize_reserved_preparation_command_in_ledger(
            &mut ledger,
            "preparation-stop",
            crate::types::CommandCompletionState::Cancelled,
            1_700_000_001_200,
            "accepted run stopped",
        ));
        let stopped = ledger.get(1).expect("stop record");
        assert_eq!(stopped.status, CommandLifecycleState::Completed);
        assert_eq!(
            stopped.completion_status,
            Some(crate::types::CommandCompletionState::Cancelled)
        );
        assert_eq!(stopped.error.as_deref(), Some("accepted run stopped"));
        assert_eq!(
            ledger.front().expect("failure record remains isolated").status,
            CommandLifecycleState::Failed
        );
    }

    #[test]
    fn old_preparation_terminalization_does_not_mutate_replacement_session_ledger() {
        let mut replacement_ledger = std::collections::VecDeque::from([accepted_preparation_record(
            "replacement-remesh",
            "remesh",
        )]);

        assert!(!terminalize_reserved_preparation_command_in_ledger(
            &mut replacement_ledger,
            "old-session-remesh",
            crate::types::CommandCompletionState::Failed,
            1_700_000_001_300,
            "late receipt from replaced session",
        ));
        let replacement = replacement_ledger
            .front()
            .expect("replacement command remains present");
        assert_eq!(replacement.command.command_id, "replacement-remesh");
        assert_eq!(replacement.status, CommandLifecycleState::Accepted);
        assert!(replacement.completion_status.is_none());
        assert!(replacement.error.is_none());
    }

    #[test]
    fn startup_activation_rejects_compute_commands_before_run_publication() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "startup-activating"
        }))
        .expect("minimal startup snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.session.status = "activating".to_string();
        snapshot.runtime_status = crate::session::build_runtime_status_view("activating");
        let ledger = std::collections::VecDeque::new();

        for kind in ["run", "relax", "solve", "compute_fields", "compute_energies"] {
            let command = journal_command(kind, kind);
            let error = validate_accepted_command_admission_against_snapshot(0,
                &snapshot,
                &ledger,
                &command,
            )
            .expect_err("compute command must be blocked during startup activation");
            assert_eq!(error.code.as_deref(), Some("startup_activation_in_progress"));
        }
    }

    #[test]
    fn accepted_live_study_snapshot_binds_run_metadata_and_step_ids() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "startup-binding"
        }))
        .expect("minimal startup snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.session.status = "activating".to_string();
        snapshot.runtime_status = crate::session::build_runtime_status_view("activating");
        let context = crate::types::CurrentLiveRequestContext {
            session_id: snapshot.session.session_id.clone(),
            run_id: Some(snapshot.session.run_id.clone()),
            session_epoch: 17,
            request_scope_epoch: "scope:17".to_string(),
        };
        let metadata = serde_json::json!({
            "docker_startup": {
                "status": "waiting_for_compute",
                "run_id": "accepted-run",
                "step_ids": ["step-000", "step-001"]
            }
        });
        let step_ids = vec!["step-000".to_string(), "step-001".to_string()];

        apply_accepted_live_study_snapshot(
            &mut snapshot,
            &context,
            17,
            "accepted-run",
            &step_ids,
            "waiting_for_compute",
            Some(metadata.clone()),
        )
        .expect("accepted publication should synchronously bind its read model");

        assert_eq!(snapshot.session.run_id, "accepted-run");
        assert_eq!(snapshot.session.status, "waiting_for_compute");
        assert_eq!(snapshot.runtime_status.code, "waiting_for_compute");
        let run = snapshot.run.as_ref().expect("accepted run manifest");
        assert_eq!(run.run_id, "accepted-run");
        assert_eq!(run.total_steps, 2);
        assert_eq!(snapshot.metadata.as_deref(), Some(&metadata));
    }

    #[test]
    fn compute_prepares_replacement_view_for_the_exact_admitted_run() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "compute-binding",
            "run": {
                "run_id": "relax-a",
                "session_id": "compute-binding",
                "status": "completed",
                "total_steps": 1,
                "artifact_dir": ""
            }
        })).unwrap();
        let mut snapshot = default_current_live_state(&request);
        // The default constructor derives session metadata but does not apply the run.
        snapshot.run = request.run;
        snapshot.session.run_id = "relax-a".into();
        snapshot.stage_execution = Some(crate::session::accepted_initial_stage_execution(
            &["stage-a".into()], "waiting_for_compute",
        ));
        let context = crate::types::CurrentLiveRequestContext {
            session_id: snapshot.session.session_id.clone(),
            run_id: Some("relax-a".into()),
            session_epoch: 17,
            request_scope_epoch: "scope:17".into(),
        };
        let prior_failure = crate::development_accepted_restore::restored_preparation_failure_snapshot(
            &serde_json::json!({"failures": [{
                "preparation_attempt_id": "prep-attempt-r0-prior",
                "exit_receipt_id": "exit-prior",
                "task_id": "task-a",
                "started_at_unix_ms": 1000,
                "completed_at_unix_ms": 1001,
                "error": "failed only in run A"
            }]}),
        ).unwrap();
        snapshot.simulation_preparation_revision = prior_failure.revision;
        snapshot.simulation_preparation = Some(prior_failure);
        let same = prepare_accepted_live_compute_snapshot(
            &snapshot, &context, 17, "relax-a", &["stage-a".into()],
        ).unwrap();
        assert_eq!(same.simulation_preparation.as_ref().unwrap().preparation_id,
            "prep-attempt-r0-prior");
        let next = prepare_accepted_live_compute_snapshot(
            &snapshot, &context, 17, "relax-b", &["stage-b".into()],
        ).unwrap();

        assert_eq!(snapshot.session.run_id, "relax-a");
        assert_eq!(snapshot.stage_execution.as_ref().unwrap().stages[0].stage_id.as_deref(), Some("stage-a"));
        assert_eq!(next.session.run_id, "relax-b");
        assert_eq!(next.run.as_ref().unwrap().run_id, "relax-b");
        assert!(next.simulation_preparation.is_none());
        assert!(next.simulation_preparation_revision > snapshot.simulation_preparation_revision);
        assert!(snapshot.simulation_preparation.is_some());
        assert_eq!(next.runtime_status.code, "waiting_for_compute");
        assert_eq!(next.stage_execution.as_ref().unwrap().stages[0].stage_id.as_deref(), Some("stage-b"));

        let error = prepare_accepted_live_compute_snapshot(
            &next, &context, 17, "relax-c", &["stage-c".into()],
        ).unwrap_err();
        assert_eq!(error.message, "request_context_stale");
        assert!(prepare_accepted_live_compute_snapshot(&snapshot, &context, 18, "relax-c", &["stage-c".into()]).is_err());
        assert!(apply_accepted_live_study_snapshot(
            &mut snapshot, &context, 17, "other-startup-run", &["step-0".into()], "waiting_for_compute", None,
        ).is_err());
    }

    #[test]
    fn start_rejects_a_different_current_run_before_durable_admission() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "current-run-precondition",
        })).unwrap();
        let mut snapshot = default_current_live_state(&request);
        let mut command = journal_command("run-relax-b", "relax");
        let ledger = std::collections::VecDeque::new();
        command.precondition = Some(serde_json::from_value(serde_json::json!({
            "current_run": { "kind": "none" },
        })).unwrap());
        validate_runtime_command_preconditions(0, &snapshot, &ledger, &command).unwrap();

        snapshot.run = Some(serde_json::from_value(serde_json::json!({
            "run_id": "relax-a",
            "session_id": "current-run-precondition",
            "status": "completed",
            "total_steps": 1,
            "artifact_dir": "",
        })).unwrap());
        let error = validate_runtime_command_preconditions(0, &snapshot, &ledger, &command)
            .expect_err("a previously absent current run cannot be replaced silently");
        assert_eq!(error.code.as_deref(), Some("command_current_run_changed"));

        command.precondition = Some(serde_json::from_value(serde_json::json!({
            "current_run": { "kind": "run", "run_id": "relax-a" },
        })).unwrap());
        validate_runtime_command_preconditions(0, &snapshot, &ledger, &command).unwrap();
        snapshot.run.as_mut().unwrap().run_id = "another-run".into();
        let error = validate_runtime_command_preconditions(0, &snapshot, &ledger, &command)
            .expect_err("a different continuation run cannot be adopted silently");
        assert_eq!(error.code.as_deref(), Some("command_current_run_changed"));
    }

    #[test]
    fn command_domain_pin_detects_replacement_at_the_same_mesh_revision() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "pinned-domain"
        })).unwrap();
        let mut snapshot = default_current_live_state(&request);
        let metadata = |fingerprint: &str| serde_json::json!({
            "execution_plan": {
                "backend_plan": {
                    "kind": "fdm",
                    "grid_certificate": { "grid_fingerprint": fingerprint }
                }
            }
        });
        snapshot.metadata = Some(metadata("grid-a").into());
        let mut command = journal_command("pinned-domain", "relax");
        command.precondition = Some(RuntimeCommandPrecondition {
            mesh_revision: Some(snapshot.mesh_revision),
            domain_generation_id: Some("grid-a".into()),
            ..RuntimeCommandPrecondition::default()
        });
        let ledger = std::collections::VecDeque::new();
        validate_runtime_command_preconditions(0, &snapshot, &ledger, &command).unwrap();

        snapshot.metadata = Some(metadata("grid-b").into());
        let error = validate_runtime_command_preconditions(0, &snapshot, &ledger, &command)
            .expect_err("a different grid cannot satisfy the original domain pin");
        assert_eq!(error.code.as_deref(), Some("command_domain_generation_changed"));

        command.precondition.as_mut().unwrap().domain_generation_id = None;
        validate_runtime_command_preconditions(0, &snapshot, &ledger, &command).unwrap();
    }

    #[test]
    fn rejected_accepted_admission_does_not_reserve_a_run_command() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "rejected-pre-admission"
        }))
        .expect("minimal live snapshot request should deserialize");
        let snapshot = default_current_live_state(&request);
        let mut command = journal_command("rejected-remesh", "remesh");
        command.precondition = Some(RuntimeCommandPrecondition {
            mesh_revision: Some(snapshot.mesh_revision.saturating_add(1)),
            ..RuntimeCommandPrecondition::default()
        });
        let mut ledger = std::collections::VecDeque::new();

        let error = validate_accepted_command_admission_against_snapshot(0,
            &snapshot,
            &ledger,
            &command,
        )
        .expect_err("stale pre-admission must fail before accepted Run publication");
        assert!(error.message.contains("mesh_revision precondition failed"));
        assert!(
            ledger.is_empty(),
            "a rejected pre-admission must not publish an accepted Run journal record"
        );
    }

    #[test]
    fn compute_fields_uses_resolved_field_materialization_capability() {
        let candidates = ["m", "H_demag", "E_total", "spin_current_tensor"];

        assert_eq!(
            supported_materialization_quantity_ids_for_capabilities(
                &resolved_capability_fixture(),
                "double",
                &candidates,
            ),
            vec!["m", "H_demag", "spin_current_tensor"],
            "all runner-resolved spatial fields may be materialized; scalar resources must stay out"
        );
    }

    #[test]
    fn compute_fields_classifies_all_terminal_run_statuses_consistently() {
        for status in ["completed", "succeeded", "failed", "cancelled", "stopped"] {
            assert!(
                is_terminal_run_status(status),
                "{status} must use accepted field materialization"
            );
        }
        for status in ["waiting_for_compute", "waiting_for_solve", "running", "paused"] {
            assert!(
                !is_terminal_run_status(status),
                "{status} must remain on the prepared-field path"
            );
        }
    }

    #[test]
    fn compute_fields_without_runtime_capabilities_is_fail_closed() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "compute-fields-no-capabilities"
        }))
        .expect("minimal live snapshot request should deserialize");
        let snapshot = default_current_live_state(&request);

        assert!(supported_materialization_quantity_ids(&snapshot, &["m", "H_demag"]).is_empty());
    }

    #[test]
    fn multilayer_compute_fields_without_runtime_capabilities_has_no_airbox_requirement() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "compute-fields-multilayer-no-capabilities"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.metadata = Some(serde_json::json!({
            "artifact_layout": { "backend": "fdm_multilayer" }
        }).into());

        assert!(compute_fields_materialization_requirements(&snapshot).is_empty());
    }

    #[test]
    fn compute_fields_with_compatibility_profile_has_no_unverified_requirements() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "compute-fields-compatibility-profile"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.capabilities = Some(compatibility_capability_fixture());
        snapshot.metadata = Some(serde_json::json!({
            "artifact_layout": { "backend": "fdm_multilayer" }
        }).into());

        assert!(compute_fields_materialization_requirements(&snapshot).is_empty());
    }

    #[test]
    fn multilayer_compute_fields_rejects_compatibility_and_empty_resolved_registries() {
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(serde_json::json!({
            "session_id": "compute-fields-multilayer-untrusted-registry"
        }))
        .expect("minimal live snapshot request should deserialize");
        let mut snapshot = default_current_live_state(&request);
        snapshot.metadata = Some(serde_json::json!({
            "artifact_layout": { "backend": "fdm_multilayer" }
        }).into());

        let mut compatibility = resolved_capability_fixture();
        compatibility
            .resolved_quantity_registry
            .as_mut()
            .expect("registry")
            .source = fullmag_runner::QuantityProviderRegistrySource::CompatibilityProfile;
        snapshot.capabilities = Some(compatibility);
        assert!(compute_fields_materialization_requirements(&snapshot).is_empty());

        let mut empty_resolved = resolved_capability_fixture();
        let registry = empty_resolved
            .resolved_quantity_registry
            .as_mut()
            .expect("registry");
        registry.field_quantities.clear();
        registry.scalar_quantities.clear();
        snapshot.capabilities = Some(empty_resolved);
        assert!(compute_fields_materialization_requirements(&snapshot).is_empty());
    }

    #[test]
    fn set_solver_profile_command_preserves_profile_payload() {
        let command = command_from_structured(
            StructuredCommandRequest::SetSolverProfile {
                intent: RuntimeCommandIntent::default(),
                profile: SolverProfileCommandConfig {
                    enabled: true,
                    sample_every: 2,
                    sample_interval_wall_ms: 5000,
                    max_samples: 7,
                    emit_engine_log: true,
                    persist_artifact: false,
                },
            },
            "cmd-profile".to_string(),
            123,
        );

        assert_eq!(command.kind, "set_solver_profile");
        assert_eq!(command.command_id, "cmd-profile");
        assert_eq!(
            command
                .profile
                .as_ref()
                .and_then(|value| value.get("enabled")),
            Some(&serde_json::Value::Bool(true))
        );
        assert_eq!(
            command
                .profile
                .as_ref()
                .and_then(|value| value.get("sample_every")),
            Some(&serde_json::json!(2))
        );
        assert_eq!(
            command
                .profile
                .as_ref()
                .and_then(|value| value.get("sample_interval_wall_ms")),
            Some(&serde_json::json!(5000))
        );
        assert_eq!(
            command
                .profile
                .as_ref()
                .and_then(|value| value.get("max_samples")),
            Some(&serde_json::json!(7))
        );
    }

    #[test]
    fn run_command_preserves_typed_fixed_solver_policy() {
        let request: StructuredCommandRequest = serde_json::from_value(serde_json::json!({
            "kind": "run",
            "until_seconds": 1e-9,
            "solver_policy": {
                "kind": "fixed",
                "fix_dt": 2e-15
            }
        }))
        .expect("canonical fixed policy should deserialize");
        let command = command_from_structured(request, "cmd-fixed".to_string(), 123);
        assert_eq!(
            serde_json::to_value(command.solver_policy).unwrap(),
            serde_json::json!({"kind": "fixed", "fix_dt": 2e-15})
        );
    }

    #[test]
    fn relax_command_requires_complete_typed_adaptive_policy_and_rejects_legacy_mixing() {
        let request: StructuredCommandRequest = serde_json::from_value(serde_json::json!({
            "kind": "relax",
            "solver_policy": {
                "kind": "adaptive_max_error",
                "integrator": "rk45",
                "dt_min": 1e-16,
                "dt_max": 1e-14,
                "max_err": 1e-6
            }
        }))
        .expect("canonical adaptive policy should deserialize");
        validate_solver_policy_controls(&request)
            .expect("omitted dt_initial must remain a valid adaptive request");
        assert!(
            validate_solver_policy_lane(&request, "fdm", "gpu", "double")
                .expect_err("adaptive FDM GPU must fail before enqueue")
                .message
                .contains("explicit CPU")
        );
        let command = command_from_structured(request, "cmd-adaptive".to_string(), 123);
        assert_eq!(
            serde_json::to_value(command.solver_policy).unwrap(),
            serde_json::json!({
                "kind": "adaptive_max_error",
                "integrator": "rk45",
                "dt_min": 1e-16,
                "dt_max": 1e-14,
                "max_err": 1e-6
            })
        );

        assert!(
            serde_json::from_value::<StructuredCommandRequest>(serde_json::json!({
                "kind": "relax",
                "solver_policy": {
                    "kind": "adaptive_max_error",
                    "integrator": "rk45",
                    "dt_min": 1e-16,
                    "max_err": 1e-6
                }
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<StructuredCommandRequest>(serde_json::json!({
                "kind": "run",
                "until_seconds": 1e-9,
                "solver_policy": {
                    "kind": "adaptive_advanced",
                    "integrator": "rk4",
                    "dt_min": 1e-16,
                    "dt_max": 1e-14,
                    "atol": 1e-8,
                    "rtol": 1e-5,
                    "safety": 0.9,
                    "growth_limit": 2.0,
                    "shrink_limit": 0.2
                }
            }))
            .is_err()
        );

        let mixed: StructuredCommandRequest = serde_json::from_value(serde_json::json!({
            "kind": "relax",
            "fixed_timestep": 1e-15,
            "solver_policy": {"kind": "fixed", "fix_dt": 1e-15}
        }))
        .expect("legacy fields remain readable for deterministic rejection");
        assert!(validate_solver_policy_controls(&mixed)
            .expect_err("legacy and canonical controls must not mix")
            .message
            .contains("cannot be mixed"));
    }

    #[test]
    fn mesh_build_command_without_reason_never_stamps_unspecified() {
        let request: StructuredCommandRequest = serde_json::from_value(serde_json::json!({
            "kind": "mesh_build"
        }))
        .expect("mesh_build request should deserialize");
        let command = command_from_structured(request, "cmd-mesh-no-reason".to_string(), 456);
        assert_eq!(
            command.reason, None,
            "missing intent.reason must remain None rather than literal 'unspecified'"
        );

        let blank_request: StructuredCommandRequest = serde_json::from_value(serde_json::json!({
            "kind": "mesh_build",
            "reason": "   "
        }))
        .expect("blank reason request should deserialize");
        let blank_command = command_from_structured(blank_request, "cmd-mesh-blank".to_string(), 457);
        assert_eq!(blank_command.reason, None);
    }

    #[tokio::test]
    async fn publish_geometry_mesh_build_rejects_undersized_manual_airbox_with_422() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("live snapshot");
            let mut scene: SceneDocument = serde_json::from_value(serde_json::json!({
                "version": "scene.v2",
                "study": {
                    "requested_backend": "fem",
                    "requested_device": "cpu",
                    "shared_domain_mesh": { "hmax": "10e-9", "order": 1 },
                    "universe_mesh": {
                        "mode": "manual",
                        "size": [40e-9, 40e-9, 40e-9],
                        "center": [0.0, 0.0, 0.0]
                    }
                },
                "universe": {
                    "mode": "manual",
                    "size": [40e-9, 40e-9, 40e-9],
                    "center": [0.0, 0.0, 0.0]
                },
                "objects": [{
                    "id": "oversized-box",
                    "name": "OversizedBox",
                    "role": "magnet",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": { "size": [100e-9, 100e-9, 100e-9] }
                    },
                    "material_ref": ""
                }]
            }))
            .expect("undersized manual airbox scene should deserialize");
            scene.study.automatic_mesh = None;
            snapshot.scene_document = Some(scene);
        }
        let context = crate::capture_current_live_request_context(&state)
            .await
            .expect("live request context");
        let command = new_session_command("cmd-undersized-box".to_string(), "mesh_build", 1000);
        let headers = HeaderMap::new();
        let transition = state.current_live_session_transition.lock().await;
        let err = publish_geometry_mesh_build_under_transition(
            Arc::clone(&state),
            &headers,
            command,
            &context,
            &transition,
            None,
        )
        .await
        .expect_err("undersized manual airbox must fail upfront before enqueuing mesh_build");
        assert_eq!(err.status, axum::http::StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(err.code.as_deref(), Some("GEOMETRY_OBJECT_OUTSIDE_UNIVERSE"));
        assert!(
            state.current_command_ledger.lock().await.is_empty(),
            "rejected undersized airbox build must not enqueue a ledger record"
        );
    }
}
