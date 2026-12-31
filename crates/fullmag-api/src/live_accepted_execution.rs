//! Adapter from the sessionless live workspace command surface to the durable
//! accepted-run pipeline.
//!
//! The live command journal remains a read model for this adapter.  Durable
//! execution is created through the same typed StudyPlan, profile catalogue,
//! RunIntent/CAS, preparation and accepted-task boundaries as the persistent
//! submit routes.  This module never starts a solver and never allocates a
//! host resource.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::StatusCode;
use serde_json::{json, Value};

use crate::error::ApiError;
use crate::schemas::commands::{
    RuntimeAuthoredInitialStateSource, RuntimeCommandTarget, RuntimeInitialStateRequest,
};
use crate::types::{AppState, CurrentLiveRequestContext, SessionCommand, SessionStateResponse};

#[derive(Debug, Clone)]
pub(crate) struct AcceptedLiveExecution {
    pub run_id: String,
    pub selected_step_id: Option<String>,
}

/// Durable identity returned when a startup script submits its complete
/// authored Study.  The caller owns the current-live read model publication;
/// this adapter only returns the immutable accepted run and its planned steps.
#[derive(Debug, Clone)]
pub(crate) struct AcceptedLiveStudyExecution {
    pub run_id: String,
    pub step_ids: Vec<String>,
    /// A durable RunIntent was accepted, but derived preparation needs
    /// operator recovery. The accepted identity remains visible; callers must
    /// not retry the solver or publish a second run.
    pub preparation_error: Option<AcceptedLiveStudyPreparationError>,
}

/// Validate and build the live read-model replacement before invoking the
/// synchronous durable commit. The caller holds the current-live write guard
/// and transition fence, so a failed commit leaves the old snapshot intact.
fn commit_prepared_live_study_with_snapshot<F>(
    snapshot: Option<&mut SessionStateResponse>,
    context: &CurrentLiveRequestContext,
    session_epoch: u64,
    run_id: &str,
    step_ids: &[String],
    commit: F,
) -> Result<AcceptedLiveStudyExecution, ApiError>
where
    F: FnOnce() -> Result<AcceptedLiveStudyExecution, ApiError>,
{
    let snapshot = snapshot
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    let mut next =
        crate::router_v2::handlers::simulation::commands::prepare_accepted_live_study_snapshot(
            snapshot,
            context,
            session_epoch,
            run_id,
            step_ids,
            "waiting_for_compute",
            None,
        )?;
    let accepted = commit()?;
    if let Some(preparation_error) = accepted.preparation_error.as_ref() {
        let metadata = accepted_preparation_failure_metadata(
            &next,
            &accepted.run_id,
            &accepted.step_ids,
            preparation_error,
        );
        next.metadata = Some(metadata.into());
    }
    *snapshot = next;
    Ok(accepted)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AcceptedLiveStudyPreparationError {
    pub code: String,
    pub message: String,
}

/// Return the immutable project identity captured by one accepted RunIntent.
///
/// Live API process identity is intentionally absent here: a restart gets a
/// new `request_scope_instance_id`, while the accepted definition and every
/// later catalog/preparation operation remain bound to this snapshot.
pub(crate) fn accepted_project_id_from_intent(
    intent: &fullmag_session::FmsRunIntent,
    run_id: &fullmag_application::RunId,
) -> anyhow::Result<fullmag_application::ProjectId> {
    intent.validate()?;
    let specification: fullmag_application::RunSpecification =
        serde_json::from_value(intent.specification.clone())?;
    if intent.run_id != run_id.as_str() || specification.run_id != *run_id {
        anyhow::bail!("accepted RunIntent identity differs from the requested run");
    }
    Ok(specification.snapshot.project_id)
}

/// Immutable result of the expensive accepted-study preparation phase.
///
/// This value contains no durable RunIntent publication. Python/Gmsh may have
/// created bounded workspace mesh/cache/staging artifacts, but those artifacts
/// are not an accepted execution and the value can be discarded when the HTTP
/// future is cancelled or the current live session changes. The caller must revalidate
/// its live context under `current_live_session_transition` before passing it
/// to `commit_prepared_live_accepted`.
pub(crate) struct PreparedLiveAcceptedStudy {
    store_root: PathBuf,
    backlog_limit: NonZeroUsize,
    scene: fullmag_authoring::SceneDocument,
    pub(crate) run_id: String,
    project_id: fullmag_application::ProjectId,
    validated_commit: crate::run_intent_persistence::PreparedRunIntentCommit<'static>,
    pub(crate) step_ids: Vec<String>,
    selected_step_id: Option<String>,
    migrated_profile_to_publish: Option<fullmag_ir::ExecutionProfileIR>,
}

#[derive(Debug, Clone)]
pub(crate) struct AcceptedLiveControlExecution {
    pub run_id: String,
}

#[derive(Debug, Clone)]
enum LiveAcceptedSubmission {
    Command {
        command: SessionCommand,
        request_idempotency_key: Option<String>,
        request_receipt: Option<fullmag_session::LiveComputeRequestReceipt>,
        /// The session's latest live run (a hint for state continuation, ADR 0068 F5).
        previous_run_id: Option<String>,
        geometry_reuse: Option<crate::live_geometry_mesh_build::GeometryReuseReference>,
        prepared_capture: Option<crate::live_stage_initial_state::PreparedStateCapture>,
    },
    Startup {
        request_id: String,
        source_sha256: String,
        auto_run: bool,
        source_path: Option<PathBuf>,
    },
}

fn fem_modal_startup_source<'a>(
    submission: &'a LiveAcceptedSubmission,
    requested_backend: &str,
    plan: &fullmag_authoring::StudyPlan,
) -> Option<(&'a Path, &'a str)> {
    use fullmag_authoring::{StudyPrimitiveStageKind, StudyStepKind};

    let LiveAcceptedSubmission::Startup { source_path: Some(path), source_sha256, .. } = submission else {
        return None;
    };
    let has_modal_task = plan.steps.iter().any(|step| {
        step.enabled && matches!(
            &step.kind,
            StudyStepKind::Primitive {
                stage_kind: StudyPrimitiveStageKind::Eigenmodes | StudyPrimitiveStageKind::FrequencyResponse,
            }
        )
    });
    (requested_backend.eq_ignore_ascii_case("fem") && has_modal_task)
        .then_some((path.as_path(), source_sha256.as_str()))
}

/// Compatibility entry point for internal callers that do not manage the
/// session transition guard. The HTTP command route uses the owned-guard form
/// below so accepted preparation can release the transition while it waits.
pub(crate) async fn submit_live_command_with_transition(
    state: &Arc<AppState>,
    command: &SessionCommand,
    context: &CurrentLiveRequestContext,
    request_idempotency_key: Option<String>,
    request_receipt: Option<fullmag_session::LiveComputeRequestReceipt>,
) -> Result<Option<(AcceptedLiveExecution, SessionStateResponse)>, ApiError> {
    submit_live_command_with_optional_transition(
        state,
        command,
        context,
        request_idempotency_key,
        request_receipt,
        None,
    )
    .await
    .map(|(accepted, _, _)| accepted)
}

pub(crate) async fn submit_live_command_with_owned_transition(
    state: &Arc<AppState>,
    command: &SessionCommand,
    context: &CurrentLiveRequestContext,
    request_idempotency_key: Option<String>,
    request_receipt: Option<fullmag_session::LiveComputeRequestReceipt>,
    headers: &axum::http::HeaderMap,
    transition: tokio::sync::OwnedMutexGuard<()>,
) -> Result<
    (
        Option<(AcceptedLiveExecution, SessionStateResponse)>,
        tokio::sync::OwnedMutexGuard<()>,
        bool,
    ),
    ApiError,
> {
    let (accepted, transition, has_preparation_reservation) =
        submit_live_command_with_optional_transition(
        state,
        command,
        context,
        request_idempotency_key,
        request_receipt,
        Some((headers, transition)),
    )
    .await?;
    let (_, transition) = transition.ok_or_else(|| {
        ApiError::internal("accepted Compute lost its session transition guard")
    })?;
    Ok((accepted, transition, has_preparation_reservation))
}

async fn submit_live_command_with_optional_transition<'a>(
    state: &Arc<AppState>,
    command: &SessionCommand,
    context: &CurrentLiveRequestContext,
    request_idempotency_key: Option<String>,
    request_receipt: Option<fullmag_session::LiveComputeRequestReceipt>,
    mut transition: Option<(
        &'a axum::http::HeaderMap,
        tokio::sync::OwnedMutexGuard<()>,
    )>,
) -> Result<
    (
        Option<(AcceptedLiveExecution, SessionStateResponse)>,
        Option<(
            &'a axum::http::HeaderMap,
            tokio::sync::OwnedMutexGuard<()>,
        )>,
        bool,
    ),
    ApiError,
> {
    let (scene, source_script_path, previous_run_id, geometry_reuse, prepared_capture, applied_script) = {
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
        if let Some(error) = accepted_preparation_recovery_error(snapshot) {
            return Err(error);
        }
        if matches!(command.kind.as_str(), "run" | "relax" | "solve")
            && snapshot.scene_document.as_ref().is_some_and(|scene| {
                scene.study.requested_backend.eq_ignore_ascii_case("fem")
                    && crate::live_geometry_mesh_build::bound_geometry_mesh_is_current(snapshot, scene)
                        == Some(false)
            })
        {
            return Err(ApiError::conflict_with_code(
                "accepted_fem_geometry_mesh_stale",
                "Build a current shared-domain mesh before running.",
            ));
        }
        let source_script_path = (!snapshot.session.script_path.is_empty())
            .then(|| PathBuf::from(snapshot.session.script_path.clone()));
        let previous_run_id = snapshot.run.as_ref().map(|run| run.run_id.clone());
        let geometry_reuse = crate::live_geometry_mesh_build::geometry_reuse_reference(snapshot, context);
        if let Some(scene) = snapshot.scene_document.as_ref() {
            validate_compute_target(command, scene.revision)?;
        }
        let prepared_capture = crate::live_stage_initial_state::prepared_request(command.initial_state.as_ref())
            .map(|request| crate::live_stage_initial_state::PreparedStateCapture::capture(snapshot, request))
            .transpose()?;
        (
            snapshot.scene_document.clone(),
            source_script_path,
            previous_run_id,
            geometry_reuse,
            prepared_capture,
            snapshot.applied_script.clone(),
        )
    };

    let scene = match scene {
        Some(scene) => scene,
        None => {
            return Err(ApiError::not_found(
                "no scene document available for current workspace",
            ));
        }
    };

    if matches!(command.kind.as_str(), "run" | "relax" | "solve") && applied_script.is_some() {
        // ADR 0091 Option 1A + Integration Risk #1: enforce `SCENE_AHEAD_UNPATCHED`
        // (`409 script_scene_unpatched_conflict`) and `dependency_fingerprints`
        // (`409 script_dependency_drift`) BEFORE releasing any held startup study
        // or falling back to native non-Docker live execution. Run off the Tokio
        // async worker thread so reading large STL dependency assets never blocks it.
        let check_applied = applied_script.clone();
        let check_scene = scene.clone();
        let check_script_path = source_script_path.clone();
        let check_workspace_root = state.current_workspace_root.clone();
        let allow_fallback = command.allow_canonical_scene_fallback;
        let _ = tokio::task::spawn_blocking(move || {
            resolve_applied_script_execution(
                check_applied.as_ref(),
                &check_scene,
                check_script_path.as_deref(),
                None,
                &check_workspace_root,
                allow_fallback,
            )
        })
        .await
        .map_err(|error| {
            ApiError::internal(format!(
                "applied-script pre-gate verification task failed: {error}"
            ))
        })??;
    }

    if matches!(command.kind.as_str(), "run" | "relax" | "solve")
        && matches!(command.target.as_ref(), Some(RuntimeCommandTarget::CommandId { .. }))
    {
        return Err(ApiError::unprocessable_with_code(
            "accepted_compute_target_unsupported",
            "Compute requires a Study, stage, or run target",
        ));
    }
    validate_compute_target(command, scene.revision)?;
    let mut superseded_start = None;
    if matches!(command.kind.as_str(), "run" | "relax" | "solve" | "resume") {
        if docker_api_only_runtime() {
            match current_live_waiting_for_compute_gate(state, context, &scene).await? {
                Some(ExistingAcceptedRunGate::Held {
                    run_id, preparation_ready, input_matches, cancellation_pending,
                }) => {
                    if matches!(command.target.as_ref(),
                        Some(RuntimeCommandTarget::Run { run_id: Some(requested) }) if requested != &run_id
                    ) {
                        return Err(ApiError::conflict_with_code(
                            "accepted_compute_target_mismatch",
                            "Compute target differs from the held live run",
                        ));
                    }
                    if input_matches && !cancellation_pending && command_releases_held_study(command, &run_id) {
                        if !preparation_ready {
                            return Err(ApiError::with_status_and_code(
                                StatusCode::SERVICE_UNAVAILABLE,
                                "accepted_preparation_pending",
                                format!("accepted run `{run_id}` preparation is not ready; Compute remains held"),
                            ));
                        }
                        let admission = crate::router_v2::handlers::simulation::commands::accepted_command_admission_snapshot(
                            state, context, command,
                        ).await?;
                        let accepted = release_accepted_live_study_with_request(
                            state,
                            context,
                            &command.command_id,
                            request_receipt,
                        )
                        .await
                        .map(|accepted| accepted.map(|execution| (execution, admission)))?;
                        return Ok((accepted, transition, false));
                    }
                    if command.kind == "resume" {
                        return Err(ApiError::conflict_with_code(
                            "accepted_resume_scope_mismatch",
                            "Resume cannot replace a held Study",
                        ));
                    }
                    let request_id = supersession_request_id(
                        &scene,
                        command,
                        request_idempotency_key.as_deref(),
                        applied_script.as_ref().map(|applied| applied.source_sha256.as_str()),
                    )?;
                    superseded_start = Some((run_id, request_id));
                }
                Some(ExistingAcceptedRunGate::Released(run_id)) => {
                    return Err(ApiError::conflict_with_code(
                        "accepted_run_already_active",
                        format!("accepted live run `{run_id}` has already released its compute gate"),
                    ));
                }
                None => {}
            }
        } else if current_live_run_waits_for_solve(state).await?
            && applied_script.is_none()
            && previous_run_id.as_ref().is_some_and(|run_id| command_releases_held_study(command, run_id))
        {
            let admission = crate::router_v2::handlers::simulation::commands::accepted_command_admission_snapshot(
                state, context, command,
            ).await?;
            let accepted = release_waiting_live_study_with_transition(
                state,
                context,
                &command.command_id,
            )
                .await
                .map(|accepted| accepted.map(|execution| (execution, admission)))?;
            return Ok((accepted, transition, false));
        }
    }

    // The caller holds the same transition fence used by scene/session
    // replacement across the durable publication. The initial context
    // capture protects the read, while this recheck prevents a replacement
    // or scene commit from landing between that read and RunIntent/CAS.
    let session_dir = {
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
        if snapshot
            .scene_document
            .as_ref()
            .is_some_and(|current_scene| current_scene.revision != scene.revision)
        {
            return Err(ApiError::conflict(
                "accepted_execution_scene_revision_changed",
            ));
        }
        crate::router_v2::handlers::fs::snapshot_session_dir(snapshot)
    };

    let has_published_profile = scene.study.execution_profile.is_some();
    if !has_published_profile && !docker_api_only_runtime() {
        // Native fullmag-api keeps the pre-existing live consumer for every
        // legacy intent, including an authored GPU request.  The accepted-v2
        // adapter is a Docker API-only bridge; it must not turn the absence of
        // a published profile into a new native routing policy.
        return Ok((None, transition, false));
    }

    if !matches!(command.kind.as_str(), "run" | "relax" | "solve") {
        return Err(ApiError::unprocessable_with_code(
            "accepted_execution_command_unsupported",
            format!(
                "durable accepted live execution currently supports Run, Solve, and LLG Relax; command `{}` is outside the bounded scope",
                command.kind
            ),
        ));
    }

    // Capture command admission before any RunIntent/CAS write. The HTTP path
    // reserves this command under the transition fence before releasing that
    // fence for expensive preparation, then checks the journal revision again.
    let admission = crate::router_v2::handlers::simulation::commands::accepted_command_admission_snapshot(
        state, context, command,
    )
    .await?;

    let Some(store_root) = state.submit_store_root.clone() else {
        return Err(ApiError::with_status_and_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "accepted_execution_store_unavailable",
            "durable accepted live execution storage is not configured",
        ));
    };

    let repo_root = state.repo_root.clone();
    let workspace_root = state.current_workspace_root.clone();
    let api_instance_id = state.request_scope_instance_id.clone();
    let backlog_limit = state.submit_backlog_limit;
    let captured_context = context.clone();
    let data_root_policy = Arc::clone(&state.data_root_policy);
    let preparation_command = command.clone();
    let command_for_admission = preparation_command.clone();
    let scene_for_fence = scene.clone();
    let prepared_fence = prepared_capture.clone();
    let domain_fence = command.precondition.as_ref()
        .and_then(|precondition| precondition.domain_generation_id.clone());

    let solver_profile = next_solver_profile_admission_config(state, context).await?;
    let allow_canonical_scene_fallback = command.allow_canonical_scene_fallback;
    let receipt_for_terminal = request_receipt.clone();
    let journal_revision_before = if let Some((headers, _)) = transition.as_ref() {
        Some(
            crate::router_v2::handlers::simulation::commands::reserve_accepted_compute_preparation_under_transition(
                state,
                headers,
                command,
                context,
                request_receipt.as_ref(),
            )
            .await?,
        )
    } else {
        None
    };

    let preparation = async move {
        tokio::task::spawn_blocking(move || {
            let explicit_asset_root = if source_script_path.is_none() {
                session_dir.as_deref()
            } else {
                None
            };
            let output_defaults = crate::live_output_storage::defaults(&data_root_policy)?;
            prepare_live_accepted_with_session_dir(
                &repo_root,
                &workspace_root,
                explicit_asset_root,
                session_dir.as_deref(),
                &store_root,
                backlog_limit,
                &api_instance_id,
                &captured_context,
                &scene,
                source_script_path,
                Some(&output_defaults),
                LiveAcceptedSubmission::Command {
                    command: preparation_command,
                    request_idempotency_key,
                    request_receipt,
                    previous_run_id,
                    geometry_reuse,
                    prepared_capture,
                },
                None,
                solver_profile,
                None,
                applied_script,
                allow_canonical_scene_fallback,
            )
        })
        .await
        .map_err(|error| {
            ApiError::internal(format!("accepted live execution preparation task failed: {error}"))
        })?
    };
    let prepared_result = if let Some((headers, guard)) = transition.take() {
        let (result, guard) = await_preparation_without_session_transition(
            state,
            context,
            &scene_for_fence,
            guard,
            preparation,
        )
        .await;
        transition = Some((headers, guard));
        result
    } else {
        preparation.await
    };
    let prepared = match prepared_result {
        Ok(prepared) => prepared,
        Err(error) => {
            if journal_revision_before.is_some() {
                crate::router_v2::handlers::simulation::commands::fail_accepted_compute_preparation_under_transition(
                    state,
                    &command_for_admission,
                    context,
                    receipt_for_terminal.as_ref(),
                    &error,
                )
                .await;
            }
            return Err(error);
        }
    };

    let commit_result = async {
        if let Some(journal_revision_before) = journal_revision_before {
            crate::router_v2::handlers::simulation::commands::validate_accepted_compute_preparation_commit(
                state,
                &command_for_admission,
                context,
                &admission,
                journal_revision_before,
            )
            .await?;
        }

        // The durable identity carries the captured API/session/epoch/scene
        // and command fence. Recheck the mutable current pointer before the
        // caller commits RunIntent/CAS so a replaced workspace cannot publish
        // a detached accepted run after an HTTP cancellation.
        validate_live_scene_for_context(state, context, &prepared.scene).await?;
        if prepared_fence.is_some() || domain_fence.is_some() {
            let current = state.current_live_state.read().await;
            let snapshot = current.as_ref()
                .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
            crate::router_v2::handlers::simulation::commands::validate_command_domain_precondition(
                snapshot, domain_fence.as_deref(),
            )?;
            if let Some(fence) = prepared_fence {
                fence.validate(snapshot)?;
            }
        }
        if let Some((run_id, request_id)) = superseded_start {
            retire_superseded_live_start(
                state, &context.session_id, context.session_epoch, &run_id, &request_id,
            ).await?;
            validate_live_scene_for_context(state, context, &prepared.scene).await?;
        }
        if prepared.step_ids.is_empty() {
            return Err(ApiError::internal("accepted live command has no materialized step"));
        }
        let mut current = state.current_live_state.write().await;
        let snapshot = current.as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::router_v2::handlers::simulation::commands::validate_command_domain_precondition(
            snapshot, domain_fence.as_deref(),
        )?;
        let mut next = crate::router_v2::handlers::simulation::commands::prepare_accepted_live_compute_snapshot(
            snapshot,
            context,
            state.current_live_session_epoch.load(std::sync::atomic::Ordering::Acquire),
            &prepared.run_id,
            &prepared.step_ids,
        )?;
        let accepted = commit_prepared_live_accepted(&prepared)?;
        // The projector must follow the committed run even if the HTTP future
        // is dropped or journal publication fails. Install the prevalidated
        // view under the same guards as the durable commit, before the next await.
        if let Some(preparation_error) = accepted.preparation_error.as_ref() {
            next.metadata = Some(accepted_preparation_failure_metadata(
                &next, &accepted.run_id, &accepted.step_ids, preparation_error,
            ).into());
            let realtime_snapshot = next.clone();
            *snapshot = next;
            drop(current);
            let recovery_error = ApiError::unprocessable_with_code(
                "accepted_run_recovery_required",
                format!(
                    "accepted run `{}` is durable but preparation is incomplete; no solve or retry was started: {}: {}",
                    accepted.run_id, preparation_error.code, preparation_error.message
                ),
            );
            let accepted_context = CurrentLiveRequestContext {
                run_id: Some(accepted.run_id.clone()),
                ..context.clone()
            };
            crate::router_v2::handlers::simulation::commands::fail_accepted_compute_preparation_under_transition(
                state,
                &command_for_admission,
                &accepted_context,
                receipt_for_terminal.as_ref(),
                &recovery_error,
            )
            .await;
            if let Err(error) = publish_preparation_failure_realtime(state, &realtime_snapshot).await {
                tracing::warn!(run_id = %accepted.run_id, error = %error, "failed to publish Compute recovery status");
            }
            return Err(recovery_error);
        }
        crate::router_v2::handlers::simulation::commands::complete_accepted_compute_preparation_in_snapshot(
            &mut next,
            &command_for_admission.command_id,
            u64::try_from(crate::session::unix_time_millis_now()).unwrap_or(u64::MAX),
        );
        *snapshot = next;
        Ok(Some((AcceptedLiveExecution {
            run_id: accepted.run_id,
            selected_step_id: prepared.selected_step_id,
        }, admission.clone())))
    }
    .await;

    match commit_result {
        Ok(accepted) => {
            if let Some(receipt) = receipt_for_terminal.as_ref() {
                let mut pending = state.current_live_compute_preparations.lock().await;
                if pending.get(&receipt.key_sha256).is_some_and(|entry| {
                    entry.command_id == command_for_admission.command_id
                        && entry.session_id == context.session_id
                        && entry.session_epoch == context.session_epoch
                }) {
                    pending.remove(&receipt.key_sha256);
                }
            }
            Ok((accepted, transition, journal_revision_before.is_some()))
        }
        Err(error) => {
            if journal_revision_before.is_some() {
                crate::router_v2::handlers::simulation::commands::fail_accepted_compute_preparation_under_transition(
                    state,
                    &command_for_admission,
                    context,
                    receipt_for_terminal.as_ref(),
                    &error,
                )
                .await;
            }
            Err(error)
        }
    }
}

fn accepted_preparation_recovery_error(
    snapshot: &crate::types::SessionStateResponse,
) -> Option<ApiError> {
    let startup = snapshot.metadata.as_ref().and_then(|metadata| {
        metadata
            .pointer("/docker_startup")
            .filter(|record| {
                record
                    .get("preparation_status")
                    .and_then(serde_json::Value::as_str)
                    == Some("failed")
            })
            .or_else(|| metadata.pointer("/accepted_preparation"))
    })?;
    if startup
        .get("preparation_status")
        .and_then(serde_json::Value::as_str)
        != Some("failed")
    {
        return None;
    }
    if let (Some(failed_rev), Some(current_rev)) = (
        startup
            .get("scene_revision")
            .and_then(serde_json::Value::as_u64),
        snapshot.scene_document.as_ref().map(|scene| scene.revision),
    ) {
        if current_rev > failed_rev {
            return None;
        }
    }
    let run_id = snapshot
        .run
        .as_ref()
        .map(|run| run.run_id.as_str())
        .unwrap_or(snapshot.session.run_id.as_str());
    let code = startup
        .get("preparation_error_code")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("accepted_run_recovery_required");
    let message = startup
        .get("preparation_error")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("accepted run preparation requires operator recovery");
    Some(ApiError::unprocessable_with_code(
        "accepted_run_recovery_required",
        format!(
            "accepted run `{run_id}` remains bound but requires recovery before another compute: {code}: {message}"
        ),
    ))
}

async fn current_live_run_waits_for_solve(state: &Arc<AppState>) -> Result<bool, ApiError> {
    let current = state.current_live_state.read().await;
    let snapshot = current
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    Ok(snapshot
        .run
        .as_ref()
        .is_some_and(|run| run.status == "waiting_for_solve"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ExistingAcceptedRunGate {
    Held {
        run_id: String,
        preparation_ready: bool,
        input_matches: bool,
        cancellation_pending: bool,
    },
    Released(String),
}

fn targets_stage(target: Option<&RuntimeCommandTarget>) -> bool {
    matches!(target, Some(
        RuntimeCommandTarget::StageId { .. } | RuntimeCommandTarget::StageIndex { .. }
        | RuntimeCommandTarget::CurrentStage { .. }
    ))
}

fn validate_compute_target(command: &SessionCommand, scene_revision: u64) -> Result<(), ApiError> {
    if command.kind == "solve" && targets_stage(command.target.as_ref()) {
        return Err(ApiError::unprocessable_with_code(
            "accepted_compute_target_unsupported",
            "use Run or Relax to execute a selected stage",
        ));
    }
    if crate::live_stage_initial_state::prepared_request(command.initial_state.as_ref()).is_some()
        && (!matches!(command.kind.as_str(), "run" | "relax") || !targets_stage(command.target.as_ref()))
    {
        return Err(ApiError::unprocessable_with_code(
            "accepted_compute_target_unsupported",
            "prepared magnetization requires a selected Run or Relax stage",
        ));
    }
    crate::live_stage_initial_state::validate_live_initial_state_request(
        command.initial_state.as_ref(),
        scene_revision,
        command.kind == "solve" || matches!(command.target.as_ref(), Some(RuntimeCommandTarget::Study)),
    )
}

fn command_releases_held_study(command: &SessionCommand, run_id: &str) -> bool {
    let targets_existing_study = match command.target.as_ref() {
        None | Some(RuntimeCommandTarget::Study) => true,
        Some(RuntimeCommandTarget::Run { run_id: target }) => {
            target.as_deref().is_none_or(|target| target == run_id)
        }
        _ => false,
    };
    targets_existing_study
        && matches!(
            command.initial_state.as_ref(),
            None | Some(RuntimeInitialStateRequest::DefaultForTarget)
                | Some(RuntimeInitialStateRequest::AuthoredInitialState {
                    source: RuntimeAuthoredInitialStateSource::Study { .. },
                })
        )
        && command.until_seconds.is_none()
        && command.max_steps.is_none()
        && command.torque_tolerance.is_none()
        && command.energy_tolerance.is_none()
        && command.integrator.is_none()
        && command.fixed_timestep.is_none()
        && command.max_error.is_none()
        && command.solver_policy.is_none()
        && command.gpu_override.is_none()
        && command.relax_algorithm.is_none()
        && command.relax_alpha.is_none()
        && command.state_path.is_none()
        && !command.allow_canonical_scene_fallback
}

fn supersession_request_id(
    scene: &fullmag_authoring::SceneDocument,
    command: &SessionCommand,
    idempotency_key: Option<&str>,
    applied_source_sha256: Option<&str>,
) -> Result<String, ApiError> {
    let mut command = serde_json::to_value(command)
        .map_err(|error| ApiError::internal(format!("encode held replacement request: {error}")))?;
    let fields = command.as_object_mut().expect("SessionCommand serializes as an object");
    for field in ["seq", "command_id", "created_at_unix_ms", "requested_at_unix_ms", "precondition"] {
        fields.remove(field);
    }
    let mut payload = json!({
        "schema": "live-held-replacement.v1",
        "execution_input": crate::live_execution_binding::input_identity(scene)?,
        "idempotency_key": idempotency_key,
        "command": command,
    });
    if let Some(sha) = applied_source_sha256 {
        payload["applied_script_source_sha256"] = json!(sha);
    }
    let digest = fullmag_session::canonical_json_sha256(&payload);
    Ok(format!("replace-live-{digest}"))
}

pub(crate) fn accepted_frontier_preparation_is_ready(
    preparation: Option<&crate::types::SimulationPreparationSnapshot>,
    mesh_workspace: Option<&serde_json::Value>,
    run_id: &str,
) -> bool {
    let Some(preparation) = preparation else {
        return false;
    };
    if preparation.status != "ready" || preparation.failure.is_some() {
        return false;
    }
    let Some(mesh_workspace) = mesh_workspace.and_then(serde_json::Value::as_object) else {
        return false;
    };
    if mesh_workspace.get("status").and_then(serde_json::Value::as_str) != Some("completed")
        || mesh_workspace
            .get("accepted_run_id")
            .and_then(serde_json::Value::as_str)
            != Some(run_id)
        || mesh_workspace
            .get("accepted_step_id")
            .and_then(serde_json::Value::as_str)
            .is_none_or(str::is_empty)
    {
        return false;
    }
    let Some(mesh_preparation_id) = mesh_workspace
        .get("preparation_id")
        .and_then(serde_json::Value::as_str)
    else {
        return false;
    };
    if mesh_preparation_id != preparation.preparation_id {
        return false;
    }
    let Some(plan_fingerprint) = mesh_workspace
        .get("plan_fingerprint")
        .and_then(serde_json::Value::as_str)
    else {
        return false;
    };
    let Some(plan_fingerprint_hex) = plan_fingerprint.strip_prefix("sha256:") else {
        return false;
    };
    plan_fingerprint_hex.len() == 64
        && plan_fingerprint_hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Resolve the durable start gate for the existing accepted run before a new
/// command can prepare another Study. The live read model uses
/// `waiting_for_compute` both for a held manual gate and for an already
/// released run, and the accepted projector republishes a held gate as
/// `waiting_for_solve`, so status alone is not an admission decision. Both
/// statuses resolve here, and a held gate is released only after the accepted
/// frontier preparation is ready (`Pending` otherwise).
async fn current_live_waiting_for_compute_gate(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    scene: &fullmag_authoring::SceneDocument,
) -> Result<Option<ExistingAcceptedRunGate>, ApiError> {
    let (run_id, preparation_ready, applied_source_sha256) = {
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
        let Some(run) = snapshot.run.as_ref() else {
            return Ok(None);
        };
        // The accepted projector reports a held durable gate as
        // `waiting_for_solve`, while startup publishes `waiting_for_compute`.
        // Both are the same held gate and get one decision, always including
        // the accepted-frontier preparation readiness check.
        if !matches!(run.status.as_str(), "waiting_for_compute" | "waiting_for_solve") {
            return Ok(None);
        }
        let run_id = run.run_id.clone();
        let preparation_ready = accepted_frontier_preparation_is_ready(
            snapshot.simulation_preparation.as_ref(),
            snapshot.mesh_workspace.as_deref(),
            &run_id,
        );
        let applied_source_sha256 = snapshot
            .applied_script
            .as_ref()
            .map(|applied| applied.source_sha256.clone());
        (run_id, preparation_ready, applied_source_sha256)
    };
    let Some(store_root) = state.submit_store_root.clone() else {
        return Err(ApiError::with_status_and_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "accepted_execution_store_unavailable",
            "cannot resolve the existing accepted run start gate without durable execution storage",
        ));
    };
    let execution_input = crate::live_execution_binding::input_identity(scene)?;
    let scene_revision = scene.revision;
    let session_id = context.session_id.clone();
    let session_epoch = context.session_epoch;
    let gate = tokio::task::spawn_blocking(move || {
        let store = open_submit_store(&store_root)?;
        ensure_live_run_belongs_to_session(&store, &run_id, &session_id, session_epoch)?;
        let gate_error = |error: anyhow::Error| ApiError::conflict_with_code(
            "accepted_run_start_gate_unavailable", format!("existing accepted run gate: {error:#}"),
        );
        if store.accepted_run_start_permitted(&run_id).map_err(gate_error)? {
            return Ok(ExistingAcceptedRunGate::Released(run_id));
        }
        let intent = store.read_run_intent(&run_id).map_err(gate_error)?
            .ok_or_else(|| ApiError::conflict("held run intent is unavailable"))?;
        let input_matches = match crate::live_execution_binding::validate_input_binding(
            &intent.specification, &execution_input, scene_revision,
        ) {
            Ok(()) => true,
            Err(error) if matches!(error.code.as_deref(),
                Some("accepted_execution_input_mismatch" | "accepted_execution_input_legacy_revision")
            ) => false,
            Err(error) => return Err(error),
        };
        let script_matches = match applied_source_sha256.as_deref() {
            Some(expected_sha) => {
                let live_ws = intent
                    .specification
                    .get("parameters")
                    .and_then(|params| params.get("live_workspace"));
                let intent_sha = live_ws
                    .and_then(|v| {
                        v.get("applied_script_source_sha256")
                            .and_then(serde_json::Value::as_str)
                    })
                    .or_else(|| {
                        live_ws.and_then(|v| {
                            v.get("startup_source_sha256")
                                .and_then(serde_json::Value::as_str)
                        })
                    });
                intent_sha == Some(expected_sha)
            }
            None => true,
        };
        let input_matches = input_matches && script_matches;
        let cancellation_pending = !store.list_task_cancellation_intents(&run_id)
            .map_err(gate_error)?.is_empty();
        Ok(ExistingAcceptedRunGate::Held { run_id, preparation_ready, input_matches, cancellation_pending })
    })
    .await
    .map_err(|error| {
        ApiError::internal(format!("accepted run start gate lookup task failed: {error}"))
    })??;
    Ok(Some(gate))
}

/// Release the existing accepted Study after an interactive Solve command.
/// The runtime-control scheduler owns the dependency-ready frontier after the
/// immutable start gate is released.  This adapter does not eagerly queue FDM
/// stages or bypass the native FEM preparation/admission lane.
pub(crate) async fn release_waiting_live_study_with_transition(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    request_id: &str,
) -> Result<Option<AcceptedLiveExecution>, ApiError> {
    if !current_live_run_waits_for_solve(state).await? {
        return Ok(None);
    }
    release_accepted_live_study_with_transition(state, context, request_id).await
}

/// Release an accepted whole-study run after its preparation receipts are
/// visible. Startup activation uses this for non-interactive scripts: the run
/// is first committed with the immutable manual gate, model/mesh publication
/// waits for the admitted preparation lane, and only then is Compute released.
pub(crate) async fn release_accepted_live_study_with_transition(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    request_id: &str,
) -> Result<Option<AcceptedLiveExecution>, ApiError> {
    release_accepted_live_study_with_request(state, context, request_id, None).await
}

async fn release_accepted_live_study_with_request(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    request_id: &str,
    request_receipt: Option<fullmag_session::LiveComputeRequestReceipt>,
) -> Result<Option<AcceptedLiveExecution>, ApiError> {
    let (run_id, scene_revision, execution_input) = {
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
        let Some(run) = snapshot.run.as_ref() else {
            return Ok(None);
        };
        let scene = snapshot.scene_document.as_ref()
            .ok_or_else(|| ApiError::conflict("accepted run has no authored scene"))?;
        (run.run_id.clone(), scene.revision, crate::live_execution_binding::input_identity(scene)?)
    };
    let Some(store_root) = state.submit_store_root.clone() else {
        return Err(ApiError::with_status_and_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "accepted_execution_store_unavailable",
            "durable accepted live execution storage is not configured",
        ));
    };
    let typed_run_id = fullmag_application::RunId::parse(run_id.clone())
        .map_err(|error| ApiError::internal(format!("live run identity is invalid: {error}")))?;
    // The public startup/command request id is retained in the live request,
    // provenance and idempotency records, but it is not necessarily a portable
    // repository component (`:` and reserved Windows names are valid at that
    // public boundary). The accepted-start gate stores its request id as a
    // repository component, so pass a deterministic private binding scoped to
    // this exact run and public request instead of changing the public contract.
    let release_request_id = accepted_start_release_request_id(&run_id, request_id);
    let _ = tokio::task::spawn_blocking(move || {
        let store = open_submit_store(&store_root)?;
        let intent = store
            .read_run_intent(typed_run_id.as_str())
            .map_err(|error| {
                ApiError::conflict_with_code(
                    "accepted_run_start_release_unavailable",
                    format!("accepted startup run intent cannot be released: {error:#}"),
                )
            })?
            .ok_or_else(|| {
                ApiError::conflict_with_code(
                    "accepted_run_start_release_unavailable",
                    "accepted startup run has no durable RunIntent",
                )
            })?;
        let project_id = crate::live_accepted_execution::accepted_project_id_from_intent(
            &intent,
            &typed_run_id,
        )
        .map_err(|error| {
            ApiError::conflict_with_code(
                "accepted_run_snapshot_unavailable",
                format!("accepted startup RunIntent is not typed: {error:#}"),
            )
        })?;
        intent.validate().map_err(|error| {
            ApiError::conflict(format!("accepted release intent is invalid: {error}"))
        })?;
        crate::live_execution_binding::validate_input_binding(
            &intent.specification,
            &execution_input,
            scene_revision,
        )?;
        let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &typed_run_id,
            &project_id,
        )
        .map_err(|error| {
            ApiError::conflict_with_code(
                "accepted_run_snapshot_unavailable",
                format!("accepted startup run cannot be released: {error:#}"),
            )
        })?;
        // Validate the immutable RunIntent/catalog/Study snapshot before
        // opening the start gate. A malformed accepted run must remain held
        // for recovery instead of becoming runnable and only then surfacing
        // an API error.
        retry_accepted_start_writer_operation(|| {
            if let Some(receipt) = &request_receipt {
                store.release_accepted_run_start_for_live_request(
                    typed_run_id.as_str(), &intent.payload_sha256, &release_request_id, receipt,
                )
            } else {
                store.release_accepted_run_start(
                    typed_run_id.as_str(), &intent.payload_sha256, &release_request_id,
                )
            }
        })
            .map_err(|error| {
                ApiError::conflict_with_code(
                    "accepted_run_start_release_conflict",
                    format!("accepted startup run release conflicted: {error:#}"),
                )
            })?;
        // Releasing the immutable start gate is the only control-plane
        // mutation here. The runtime-control scheduler owns the ready frontier
        // and will queue only the first dependency-resolvable step, then
        // advance later Study steps from durable outputs. Eagerly queueing
        // every FDM step makes a multi-stage Study fail on unresolved
        // StepOutput inputs and can expose later work after only a partial
        // release.
        let released = accepted
            .lowered
            .steps
            .iter()
            .filter(|step| matches!(step.status, fullmag_plan::StudyStepLoweringStatus::Planned))
            .map(|step| step.step_id.clone())
            .collect::<Vec<_>>();
        if released.is_empty() {
            return Err(ApiError::conflict_with_code(
                "accepted_execution_plan_invalid",
                "accepted startup run has no planned executable steps",
            ));
        }
        Ok::<_, ApiError>(released)
    })
    .await
    .map_err(|error| ApiError::internal(format!("accepted startup release task failed: {error}")))??;
    crate::validate_current_live_request_context(state, context).await?;
    Ok(Some(AcceptedLiveExecution {
        run_id,
        selected_step_id: None,
    }))
}

/// Submit the complete authored startup Study through the same durable
/// accepted pipeline as interactive commands. The caller must hold
/// `current_live_session_transition` and must already publish the immutable
/// SceneDocument into the current workspace. This keeps source activation and
/// accepted identity under one session/epoch/revision fence without creating a
/// second solver or queue path.
pub(crate) async fn submit_live_study_with_transition(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    scene: fullmag_authoring::SceneDocument,
    request_id: String,
    source_sha256: String,
    auto_run: bool,
) -> Result<AcceptedLiveStudyExecution, ApiError> {
    submit_live_study_with_transition_with_asset_root(
        state,
        context,
        scene,
        request_id,
        source_sha256,
        auto_run,
        None,
    )
    .await
}

/// Startup variant that keeps the writable workspace root separate from the
/// trusted immutable source parent used for relative imported assets.
pub(crate) async fn submit_live_study_with_transition_with_asset_root(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    scene: fullmag_authoring::SceneDocument,
    request_id: String,
    source_sha256: String,
    auto_run: bool,
    asset_root: Option<PathBuf>,
) -> Result<AcceptedLiveStudyExecution, ApiError> {
    let source_script_path = {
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
        (!snapshot.session.script_path.is_empty())
            .then(|| PathBuf::from(snapshot.session.script_path.clone()))
    };
    let prepared = prepare_live_study_with_source_paths(
        state,
        context,
        scene,
        request_id,
        source_sha256,
        auto_run,
        asset_root,
        source_script_path,
        None,
        None,
        None,
        None,
    )
    .await?;
    // The existing command path already owns the transition fence. The
    // preparation above writes no accepted durable state; its bounded mesh/cache
    // artifacts are not a RunIntent. Revalidate and prepare the replacement view
    // before the synchronous commit so publication cannot orphan a RunIntent.
    validate_live_scene_for_context(state, context, &prepared.scene).await?;
    let mut current = state.current_live_state.write().await;
    let session_epoch = state
        .current_live_session_epoch
        .load(std::sync::atomic::Ordering::Acquire);
    let accepted = commit_prepared_live_study_with_snapshot(
        current.as_mut(),
        context,
        session_epoch,
        &prepared.run_id,
        &prepared.step_ids,
        || commit_prepared_live_accepted(&prepared),
    )?;
    let realtime_snapshot = current
        .as_ref()
        .expect("successful accepted Study commit keeps the current snapshot bound")
        .clone();
    drop(current);

    let display_revision = state.current_display_selection.read().await.revision;
    let realtime_state = crate::current_live_realtime_state_from_snapshot(
        state,
        &realtime_snapshot,
        display_revision,
    )
    .await;
    crate::publish_current_live_realtime_batch_changed(state, &realtime_state, false, 0).await?;
    Ok(accepted)
}

pub(crate) async fn prepare_live_study_with_asset_root_and_progress(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    scene: fullmag_authoring::SceneDocument,
    request_id: String,
    source_sha256: String,
    auto_run: bool,
    asset_root: Option<PathBuf>,
    source_script_path: Option<PathBuf>,
    progress_sender: tokio::sync::mpsc::Sender<crate::script::PythonHelperProgress>,
    solver_profile: Option<serde_json::Value>,
    cuda_trace: Option<serde_json::Value>,
) -> Result<PreparedLiveAcceptedStudy, ApiError> {
    prepare_live_study_with_source_paths(
        state,
        context,
        scene,
        request_id,
        source_sha256,
        auto_run,
        asset_root,
        source_script_path.clone(),
        source_script_path,
        Some(progress_sender),
        Some(solver_profile),
        cuda_trace,
    )
    .await
}

async fn prepare_live_study_with_source_paths(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    scene: fullmag_authoring::SceneDocument,
    request_id: String,
    source_sha256: String,
    auto_run: bool,
    asset_root: Option<PathBuf>,
    source_script_path: Option<PathBuf>,
    source_path: Option<PathBuf>,
    progress_sender: Option<tokio::sync::mpsc::Sender<crate::script::PythonHelperProgress>>,
    explicit_profile: Option<Option<serde_json::Value>>,
    cuda_trace: Option<serde_json::Value>,
) -> Result<PreparedLiveAcceptedStudy, ApiError> {
    validate_live_scene_for_context(state, context, &scene).await?;
    let Some(store_root) = state.submit_store_root.clone() else {
        return Err(ApiError::with_status_and_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "accepted_execution_store_unavailable",
            "durable accepted live execution storage is not configured",
        ));
    };
    let repo_root = state.repo_root.clone();
    let workspace_root = state.current_workspace_root.clone();
    let api_instance_id = state.request_scope_instance_id.clone();
    let backlog_limit = state.submit_backlog_limit;
    let captured_context = context.clone();
    let solver_profile = match explicit_profile {
        Some(value) => value,
        None => next_solver_profile_admission_config(state, context).await?,
    };
    let session_dir = crate::router_v2::handlers::fs::active_session_dir_for_state(
        state,
        Some(&context.session_id),
    )
    .await;
    let data_root_policy = Arc::clone(&state.data_root_policy);
    let prepared = tokio::task::spawn_blocking(move || {
        let output_defaults = crate::live_output_storage::defaults(&data_root_policy)?;
        prepare_live_accepted_with_session_dir(
            &repo_root,
            &workspace_root,
            asset_root.as_deref(),
            session_dir.as_deref(),
            &store_root,
            backlog_limit,
            &api_instance_id,
            &captured_context,
            &scene,
            source_script_path,
            Some(&output_defaults),
            LiveAcceptedSubmission::Startup {
                request_id,
                source_sha256,
                auto_run,
                source_path,
            },
            progress_sender,
            solver_profile,
            cuda_trace,
            None,
            false,
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("accepted startup execution task failed: {error}")))??;
    Ok(prepared)
}

/// Await expensive accepted-run preparation without holding the global session
/// transition fence, then reacquire it and reject work prepared for stale scene
/// or session state.
async fn await_preparation_without_session_transition<T, F>(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    scene: &fullmag_authoring::SceneDocument,
    transition: tokio::sync::OwnedMutexGuard<()>,
    preparation: F,
) -> (Result<T, ApiError>, tokio::sync::OwnedMutexGuard<()>)
where
    F: std::future::Future<Output = Result<T, ApiError>>,
{
    drop(transition);
    let result = preparation.await;
    let transition = state
        .current_live_session_transition
        .clone()
        .lock_owned()
        .await;
    let scene_fence = validate_live_scene_for_context(state, context, scene).await;
    let result = match scene_fence {
        Err(error) => Err(error),
        Ok(()) => result,
    };
    (result, transition)
}

/// Check the immutable scene captured before preparation against the current
/// live session.  This is intentionally a separate guard so startup can run
/// it again after reacquiring the transition fence immediately before commit.
pub(crate) async fn validate_live_scene_for_context(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    scene: &fullmag_authoring::SceneDocument,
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
    let current_scene = snapshot
        .scene_document
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no scene document available for startup"))?;
    let current_value = serde_json::to_value(current_scene).map_err(|error| {
        ApiError::internal(format!("failed to encode current live scene guard: {error}"))
    })?;
    let expected_value = serde_json::to_value(scene).map_err(|error| {
        ApiError::internal(format!("failed to encode prepared live scene guard: {error}"))
    })?;
    validate_scene_revision_and_content(
        current_scene.revision,
        scene.revision,
        &current_value,
        &expected_value,
    )
}

fn validate_scene_revision_and_content(
    current_revision: u64,
    expected_revision: u64,
    current: &serde_json::Value,
    expected: &serde_json::Value,
) -> Result<(), ApiError> {
    if current_revision != expected_revision || current != expected {
        return Err(ApiError::conflict(
            "startup_scene_revision_or_content_changed",
        ));
    }
    Ok(())
}


/// Ensure that a Docker-only preparation command has one durable accepted
/// Study to read from. Legacy live sessions can reach MeshBuild before an
/// interactive Compute command; that first preparation command therefore
/// creates the same manual-gated whole-Study RunIntent used by startup.
///
/// The returned context is rebound to the accepted run when this function had
/// to create it. The caller must already hold the current-live transition
/// fence and must use the returned context for every subsequent read or
/// publication.
pub(crate) async fn ensure_live_accepted_study_with_transition(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    command_id: &str,
) -> Result<CurrentLiveRequestContext, ApiError> {
    let (scene, current_run_id, current_run_terminal) = {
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
        if let Some(error) = accepted_preparation_recovery_error(snapshot) {
            return Err(error);
        }
        let scene = snapshot
            .scene_document
            .clone()
            .ok_or_else(|| ApiError::not_found("no scene document available for preparation"))?;
        let current_run_id = snapshot
            .run
            .as_ref()
            .map(|run| run.run_id.clone())
            .unwrap_or_else(|| snapshot.session.run_id.clone());
        let terminal = snapshot.run.as_ref().is_some_and(|run| matches!(
            run.status.as_str(), "completed" | "succeeded" | "failed" | "cancelled" | "stopped" | "closed"
        ));
        (scene, current_run_id, terminal)
    };
    let Some(store_root) = state.submit_store_root.clone() else {
        return Err(ApiError::with_status_and_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "accepted_execution_store_unavailable",
            "durable accepted live execution storage is not configured",
        ));
    };
    let run_id_for_lookup = current_run_id.clone();
    let execution_input = crate::live_execution_binding::input_identity(&scene)?;
    let scene_revision = scene.revision;
    let existing_accepted = tokio::task::spawn_blocking(move || {
        if current_run_terminal {
            return Ok(false);
        }
        let store = open_submit_store(&store_root)?;
        let Some(intent) = store.read_run_intent(&run_id_for_lookup).map_err(|error| {
            ApiError::conflict_with_code(
                "accepted_execution_run_lookup_failed",
                format!("accepted live run lookup failed: {error:#}"),
            )
        })? else {
            return Ok::<_, ApiError>(false);
        };
        if intent.run_id != run_id_for_lookup {
            return Err(ApiError::conflict_with_code(
                "accepted_execution_run_identity_conflict",
                "durable live RunIntent identity differs from the current run",
            ));
        }
        crate::live_execution_binding::validate_input_binding(
            &intent.specification, &execution_input, scene_revision,
        )?;
        if !store.list_task_cancellation_intents(&run_id_for_lookup).map_err(|error| {
            ApiError::conflict(format!("accepted live run cancellation lookup failed: {error:#}"))
        })?.is_empty() {
            return Err(ApiError::conflict_with_code(
                "accepted_held_supersession_pending",
                "the existing Study is being cancelled; retry preparation after cancellation",
            ));
        }
        let typed_run_id = fullmag_application::RunId::parse(run_id_for_lookup.clone())
            .map_err(|error| ApiError::conflict(format!("durable live run id is invalid: {error}")))?;
        let project_id = crate::live_accepted_execution::accepted_project_id_from_intent(
            &intent,
            &typed_run_id,
        )
        .map_err(|error| {
            ApiError::conflict_with_code(
                "accepted_execution_run_invalid",
                format!("accepted live RunIntent is not typed: {error:#}"),
            )
        })?;
        fullmag_runtime_control::load_accepted_study_snapshot(&store, &typed_run_id, &project_id)
            .map_err(|error| {
                ApiError::conflict_with_code(
                    "accepted_execution_run_invalid",
                    format!("durable live accepted Study is invalid: {error:#}"),
                )
            })?;
        Ok(true)
    })
    .await
    .map_err(|error| ApiError::internal(format!("accepted live run lookup failed: {error}")))??;
    if existing_accepted {
        return Ok(context.clone());
    }

    let scene_value = serde_json::to_value(&scene)
        .map_err(|error| ApiError::internal(format!("failed to encode live scene: {error}")))?;
    let source_sha256 = fullmag_session::canonical_json_sha256(&scene_value);
    let accepted = submit_live_study_with_transition(
        state,
        context,
        scene,
        format!("live-preparation-{command_id}"),
        source_sha256,
        false,
    )
    .await?;
    if let Some(preparation_error) = accepted.preparation_error.as_ref() {
        return Err(ApiError::unprocessable_with_code(
            "accepted_run_recovery_required",
            format!(
                "accepted run `{}` is durable but preparation is incomplete; no solve or retry was started: {}: {}",
                accepted.run_id, preparation_error.code, preparation_error.message
            ),
        ));
    }
    let accepted_context = CurrentLiveRequestContext {
        session_id: context.session_id.clone(),
        run_id: Some(accepted.run_id),
        session_epoch: context.session_epoch,
        request_scope_epoch: context.request_scope_epoch.clone(),
    };
    crate::validate_current_live_request_context(state, &accepted_context).await?;
    Ok(accepted_context)
}

fn accepted_preparation_failure_metadata(
    snapshot: &SessionStateResponse,
    run_id: &str,
    step_ids: &[String],
    preparation_error: &AcceptedLiveStudyPreparationError,
) -> serde_json::Value {
    let mut metadata = snapshot.metadata.as_deref().cloned().unwrap_or_else(|| json!({}));
    if !metadata.is_object() {
        metadata = json!({"previous_metadata": metadata});
    }
    let metadata_object = metadata
        .as_object_mut()
        .expect("accepted preparation metadata must be an object");
    metadata_object.insert(
        "accepted_preparation".to_string(),
        json!({
            "status": "failed",
            "run_id": run_id,
            "step_ids": step_ids,
            "scene_revision": snapshot.scene_document.as_ref().map(|scene| scene.revision),
            "preparation_status": "failed",
            "preparation_error_code": preparation_error.code.clone(),
            "preparation_error": preparation_error.message.clone(),
        }),
    );
    metadata
}

/// Clears any latched preparation-failure state so a newer scene edit, mesh
/// rebuild, or explicit runtime restore unblocks `Prepare` and `Compute`.
pub(crate) fn clear_accepted_preparation_failure(snapshot: &mut SessionStateResponse) {
    if let Some(metadata) = snapshot.metadata.as_mut() {
        if let Some(object) = metadata.as_object_mut() {
            if object
                .get("accepted_preparation")
                .and_then(|record| record.get("preparation_status"))
                .and_then(serde_json::Value::as_str)
                == Some("failed")
            {
                object.remove("accepted_preparation");
            }
            if let Some(startup) = object
                .get_mut("docker_startup")
                .and_then(serde_json::Value::as_object_mut)
            {
                if startup
                    .get("preparation_status")
                    .and_then(serde_json::Value::as_str)
                    == Some("failed")
                {
                    startup.remove("preparation_status");
                    startup.remove("preparation_error_code");
                    startup.remove("preparation_error");
                }
            }
        }
    }
    if snapshot
        .simulation_preparation
        .as_ref()
        .is_some_and(|prep| prep.status == "failed")
    {
        snapshot.simulation_preparation = None;
    }
}

async fn publish_preparation_failure_realtime(
    state: &AppState,
    snapshot: &SessionStateResponse,
) -> Result<(), ApiError> {
    let display_revision = state.current_display_selection.read().await.revision;
    let realtime_state =
        crate::current_live_realtime_state_from_snapshot(state, snapshot, display_revision).await;
    crate::publish_current_live_realtime_batch_changed(state, &realtime_state, false, 0).await
}

/// Persist a Docker live Stop against the exact accepted run. Running or
/// preparing tasks use the durable worker Stop command; accepted/queued tasks
/// use the session cancellation-intent record. No command is put on the
/// legacy in-memory queue.
///
/// `requested_run_id` (from `target: {"kind": "run", "run_id"}`) stops that
/// run instead of the session's latest one; it must be a live run of the same
/// session and epoch.
pub(crate) async fn submit_live_stop_with_transition(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    command_id: &str,
    reason: &str,
    requested_run_id: Option<&str>,
) -> Result<AcceptedLiveControlExecution, ApiError> {
    let current_run_id = {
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
        snapshot
            .run
            .as_ref()
            .map(|run| run.run_id.clone())
            .ok_or_else(|| ApiError::conflict_with_code(
                "accepted_control_run_missing",
                "Docker Stop requires a durable accepted live run",
            ))
    };
    let Some(store_root) = state.submit_store_root.clone() else {
        return Err(ApiError::with_status_and_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "accepted_execution_store_unavailable",
            "durable accepted live execution storage is not configured",
        ));
    };
    let run_id = match requested_run_id {
        Some(requested) => requested.to_string(),
        None => current_run_id?,
    };
    let targeted = requested_run_id.is_some();
    let session_id = context.session_id.clone();
    let session_epoch = context.session_epoch;
    let run_id_for_worker = run_id.clone();
    let command_id = command_id.to_string();
    let reason = reason.trim().to_string();
    if reason.is_empty() {
        return Err(ApiError::bad_request("accepted Stop reason must not be empty"));
    }
    let _affected_task_ids = tokio::task::spawn_blocking(move || {
        let store = open_submit_store(&store_root)?;
        if targeted {
            ensure_live_run_belongs_to_session(&store, &run_id_for_worker, &session_id, session_epoch)?;
        }
        let catalog = store
            .read_run_catalog(&run_id_for_worker)
            .map_err(|error| {
                ApiError::conflict_with_code(
                    "accepted_control_catalog_unavailable",
                    format!("accepted live Stop catalog read failed: {error:#}"),
                )
            })?
            .ok_or_else(|| {
                ApiError::conflict_with_code(
                    "accepted_control_catalog_unavailable",
                    "accepted live Stop has no durable run catalog",
                )
            })?;
        request_accepted_stop_for_catalog(
            &store,
            &run_id_for_worker,
            &command_id,
            &reason,
            catalog,
        )
    })
    .await
    .map_err(|error| ApiError::internal(format!("accepted live Stop task failed: {error}")))??;
    crate::validate_current_live_request_context(state, context).await?;
    Ok(AcceptedLiveControlExecution { run_id })
}

fn ensure_live_run_belongs_to_session(
    store: &fullmag_session::SessionStore,
    run_id: &str,
    session_id: &str,
    session_epoch: u64,
) -> Result<(), ApiError> {
    let intent = store
        .read_run_intent(run_id)
        .map_err(|error| {
            ApiError::conflict_with_code(
                "accepted_control_catalog_unavailable",
                format!("accepted live Stop intent read failed: {error:#}"),
            )
        })?
        .ok_or_else(|| ApiError::not_found(format!("accepted live run `{run_id}` does not exist")))?;
    let live = intent.specification.pointer("/parameters/live_workspace");
    let same_session = live
        .and_then(|live| live.get("session_id"))
        .and_then(serde_json::Value::as_str)
        == Some(session_id)
        && live
            .and_then(|live| live.get("session_epoch"))
            .and_then(serde_json::Value::as_u64)
            == Some(session_epoch);
    if !same_session {
        return Err(ApiError::conflict_with_code(
            "accepted_control_run_foreign",
            format!("accepted live run `{run_id}` does not belong to the current session"),
        ));
    }
    Ok(())
}

const HELD_REPLACEMENT_CANCELLATION_REASON: &str = "held Study replaced by an explicit live command";

fn live_task_cancellation_id(command_id: &str, run_id: &str, task_id: &str) -> String {
    let scope = format!("{command_id}\0{run_id}\0{task_id}");
    format!("cancel-live-{}", fullmag_session::hex_sha256(scope.as_bytes()))
}

/// Retire an unreleased run under the same writer that can release it. Once
/// the supersession is durable, a retry with the same request can finish a
/// partial cancellation without making the old run eligible again.
pub(crate) async fn retire_superseded_live_start(
    state: &AppState,
    session_id: &str,
    session_epoch: u64,
    run_id: &str,
    request_id: &str,
) -> Result<(), ApiError> {
    let store_root = state.submit_store_root.clone()
        .ok_or_else(|| ApiError::conflict("held replacement requires durable execution storage"))?;
    let session_id = session_id.to_owned();
    let run_id = run_id.to_owned();
    let request_id = request_id.to_owned();
    tokio::task::spawn_blocking(move || {
        let store = open_submit_store(&store_root)?;
        let conflict = |error: anyhow::Error| ApiError::conflict_with_code(
            "accepted_held_supersession_conflict", format!("held run `{run_id}`: {error:#}"),
        );
        let read_catalog = || {
            store.read_run_catalog(&run_id).map_err(&conflict)?
                .ok_or_else(|| ApiError::conflict("held replacement requires a durable run catalog"))
        };
        {
            let _writer = retry_accepted_start_writer_operation(|| store.write_transaction())
                .map_err(&conflict)?;
            ensure_live_run_belongs_to_session(&store, &run_id, &session_id, session_epoch)?;
            if store.accepted_run_start_permitted(&run_id).map_err(&conflict)? {
                return Err(ApiError::conflict_with_code(
                    "accepted_run_already_active",
                    "the held Study was released before replacement",
                ));
            }
            let catalog = read_catalog()?;
            if catalog.tasks.is_empty() || catalog.tasks.iter().any(|task| {
                !matches!(task.lifecycle,
                    fullmag_session::FmsTaskLifecycle::Accepted
                    | fullmag_session::FmsTaskLifecycle::Queued
                    | fullmag_session::FmsTaskLifecycle::Cancelled
                )
                || task.attempt_id.is_some() || task.resource_id.is_some()
                || task.ownership_epoch.is_some()
            }) {
                return Err(ApiError::conflict_with_code(
                    "accepted_held_supersession_conflict",
                    "held replacement requires unclaimed Study tasks",
                ));
            }
            let cancellations = store.list_task_cancellation_intents(&run_id).map_err(&conflict)?;
            if cancellations.iter().any(|cancellation| {
                cancellation.cancellation_id != live_task_cancellation_id(
                    &request_id, &run_id, &cancellation.task.task_id,
                )
                    || cancellation.reason != HELD_REPLACEMENT_CANCELLATION_REASON
            }) {
                return Err(ApiError::conflict_with_code(
                    "accepted_held_supersession_conflict",
                    "the held Study already has a different cancellation request",
                ));
            }
            request_accepted_stop_for_catalog(
                &store, &run_id, &request_id, HELD_REPLACEMENT_CANCELLATION_REASON, catalog,
            )?;
        }

        // The host cancellation projector owns fencing and releasing any
        // preparation owner. Do not wait while holding the session writer.
        let wait_timeout = held_supersession_wait_timeout();
        let deadline = std::time::Instant::now() + wait_timeout;
        let mut poll_ms: u64 = 25;
        loop {
            let catalog = read_catalog()?;
            if catalog.tasks.iter().all(|task| task.lifecycle == fullmag_session::FmsTaskLifecycle::Cancelled)
                && !store.list_active_preparation_resource_leases().map_err(&conflict)?
                    .iter().any(|lease| lease.run_id == run_id)
            {
                return Ok(());
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return Err(ApiError::with_status_and_code(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "accepted_held_supersession_pending",
                    "held Study cancellation is still being confirmed; retry the same command",
                ));
            }
            let remaining = deadline.saturating_duration_since(now);
            let sleep_dur = std::time::Duration::from_millis(poll_ms).min(remaining);
            std::thread::sleep(sleep_dur);
            poll_ms = (poll_ms * 2).min(100);
        }
    })
    .await
    .map_err(|error| ApiError::internal(format!("held replacement task failed: {error}")))?
}

const DEFAULT_HELD_SUPERSESSION_TIMEOUT_MS: u64 = 15_000;
const MIN_HELD_SUPERSESSION_TIMEOUT_MS: u64 = 1_000;
const MAX_HELD_SUPERSESSION_TIMEOUT_MS: u64 = 120_000;

fn held_supersession_wait_timeout() -> std::time::Duration {
    let raw = std::env::var("FULLMAG_HELD_SUPERSESSION_TIMEOUT_MS").ok();
    held_supersession_wait_timeout_from_raw(raw.as_deref())
}

fn held_supersession_wait_timeout_from_raw(raw: Option<&str>) -> std::time::Duration {
    let ms = raw
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(|value| value.clamp(MIN_HELD_SUPERSESSION_TIMEOUT_MS, MAX_HELD_SUPERSESSION_TIMEOUT_MS))
        .unwrap_or(DEFAULT_HELD_SUPERSESSION_TIMEOUT_MS);
    std::time::Duration::from_millis(ms)
}

fn request_accepted_stop_for_catalog(
    store: &fullmag_session::SessionStore,
    run_id: &str,
    command_id: &str,
    reason: &str,
    catalog: fullmag_session::FmsRunCatalog,
) -> Result<Vec<String>, ApiError> {
    let mut catalog_revision = catalog.revision;
    let mut affected = Vec::new();
    for task in catalog.tasks {
        let cancellation_id = live_task_cancellation_id(command_id, run_id, &task.task_id);
        let cancellation_expected_revision = match task.lifecycle {
            fullmag_session::FmsTaskLifecycle::Preparing
            | fullmag_session::FmsTaskLifecycle::Running => None,
            _ => store
                .read_task_cancellation_intent(run_id, &task.task_id)
                .map_err(|error| {
                    ApiError::conflict_with_code(
                        "accepted_control_stop_conflict",
                        format!(
                            "accepted live Stop could not read cancellation intent for `{}`: {error:#}",
                            task.task_id
                        ),
                    )
                })?
                .map(|intent| intent.expected_catalog_revision),
        };
        let record_cancellation = |expected_catalog_revision| {
            fullmag_runtime_control::retry_store_writer_busy(|| {
                store.request_task_cancellation_intent(
                    run_id,
                    &task.task_id,
                    &cancellation_id,
                    expected_catalog_revision,
                    reason,
                )
            })
        };
        match task.lifecycle {
            fullmag_session::FmsTaskLifecycle::Preparing
            | fullmag_session::FmsTaskLifecycle::Running => {
                let typed_run_id = fullmag_application::RunId::parse(run_id.to_owned())
                    .map_err(|error| ApiError::internal(format!("invalid live run id: {error}")))?;
                let stopped = fullmag_runtime_control::request_accepted_task_stop(
                    store,
                    &typed_run_id,
                    &task.task_id,
                    reason,
                )
                .map_err(|error| {
                    ApiError::conflict_with_code(
                        "accepted_control_stop_conflict",
                        format!("accepted live Stop could not stop task `{}`: {error:#}", task.task_id),
                    )
                })?;
                catalog_revision = stopped.catalog_revision;
                affected.push(task.task_id);
            }
            fullmag_session::FmsTaskLifecycle::Accepted
            | fullmag_session::FmsTaskLifecycle::Queued => {
                // Replays must use the immutable intent's original
                // pre-bump revision. New tasks use the current storage
                // revision carried forward from the preceding task commit.
                // Passing the catalog head to an existing intent would turn a
                // valid Stop retry into an IntentConflict.
                let expected_catalog_revision =
                    cancellation_expected_revision.unwrap_or(catalog_revision);
                let (_, _, next_catalog_revision) = record_cancellation(expected_catalog_revision)
                    .map_err(|error| {
                        ApiError::conflict_with_code(
                            "accepted_control_stop_conflict",
                            format!("accepted live Stop could not cancel task `{}`: {error:#}", task.task_id),
                        )
                    })?;
                catalog_revision = next_catalog_revision;
                affected.push(task.task_id);
            }
            fullmag_session::FmsTaskLifecycle::Stopping
            | fullmag_session::FmsTaskLifecycle::Succeeded
            | fullmag_session::FmsTaskLifecycle::Failed
            | fullmag_session::FmsTaskLifecycle::Cancelled
            | fullmag_session::FmsTaskLifecycle::Interrupted => {
                // A retry can observe the worker's terminal projection after
                // the immutable pre-claim intent was already committed.  In
                // that case replay the intent by its original revision so a
                // successful two-stage Stop remains idempotent after worker
                // lifecycle projection.
                if let Some(expected_catalog_revision) = cancellation_expected_revision {
                    let (_, _, next_catalog_revision) = record_cancellation(expected_catalog_revision)
                        .map_err(|error| {
                            ApiError::conflict_with_code(
                                "accepted_control_stop_conflict",
                                format!(
                                    "accepted live Stop could not replay cancellation for `{}`: {error:#}",
                                    task.task_id
                                ),
                            )
                        })?;
                    catalog_revision = next_catalog_revision;
                    affected.push(task.task_id);
                }
            }
        }
    }
    if affected.is_empty() {
        return Err(ApiError::conflict_with_code(
            "accepted_control_stop_conflict",
            "accepted live Stop found no cancellable task",
        ));
    }
    Ok(affected)
}

/// Compatibility wrapper for existing live-command callers.  Those callers
/// already own the transition fence, so the preparation and the synchronous
/// commit retain their previous ordering without exposing a second pipeline.
#[allow(dead_code)]
fn materialize_live_accepted(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    store_root: &Path,
    backlog_limit: NonZeroUsize,
    api_instance_id: &str,
    context: &CurrentLiveRequestContext,
    scene: &fullmag_authoring::SceneDocument,
    source_script_path: Option<PathBuf>,
    submission: LiveAcceptedSubmission,
) -> Result<AcceptedLiveStudyExecution, ApiError> {
    let prepared = prepare_live_accepted(
        repo_root,
        workspace_root,
        asset_root,
        store_root,
        backlog_limit,
        api_instance_id,
        context,
        scene,
        source_script_path,
        submission,
        None,
        None,
        None,
        None,
        false,
    )?;
    commit_prepared_live_accepted(&prepared)
}

/// Bind deployment storage to lowered inputs, preserving the authored scene
/// and Python export. MicroLab also accepts UI scenes without a source path.
fn apply_live_output_storage_binding<'a>(
    problems: impl IntoIterator<Item = &'a mut fullmag_ir::ProblemIR>,
    scene: &fullmag_authoring::SceneDocument,
    source_script_path: Option<&Path>,
) -> Result<(), ApiError> {
    if let Some(root) = crate::accepted_project_storage::microlab::configured()
        .map_err(|error| ApiError::internal(error.to_string()))?
    {
        for problem in problems {
            root.bind(problem).map_err(|error| ApiError::bad_request(error.to_string()))?;
        }
        return Ok(());
    }
    let Some(source_script_path) = source_script_path else {
        return Ok(());
    };
    if source_script_path
        .strip_prefix(Path::new(crate::docker_startup::CONTAINER_SOURCE_ROOT))
        .is_err()
    {
        return Ok(());
    }

    let binding = crate::docker_startup::bind_docker_output_storage_for_source(
        scene,
        source_script_path,
    )?;
    apply_resolved_docker_output_storage_binding(problems, &binding, source_script_path)
}

fn apply_resolved_docker_output_storage_binding<'a>(
    problems: impl IntoIterator<Item = &'a mut fullmag_ir::ProblemIR>,
    binding: &Value,
    source_script_path: &Path,
) -> Result<(), ApiError> {
    let output_storage = binding
        .get("output_storage")
        .cloned()
        .ok_or_else(|| ApiError::internal("Docker output binding has no resolved OutputStorage"))?;
    let source_dir = binding
        .get("source_dir")
        .and_then(Value::as_str)
        .ok_or_else(|| ApiError::internal("Docker output binding has no resolved source directory"))?
        .to_string();
    let source_stem = source_script_path
        .file_stem()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ApiError::bad_request("Docker startup source path has no valid script stem"))?
        .to_string();

    for problem in problems {
        let runtime_metadata = &mut problem.problem_meta.runtime_metadata;
        runtime_metadata.insert("output_storage".to_string(), output_storage.clone());
        runtime_metadata.insert(
            "output_storage_source_dir".to_string(),
            Value::String(source_dir.clone()),
        );
        runtime_metadata.insert(
            "output_storage_source_stem".to_string(),
            Value::String(source_stem.clone()),
        );

        if let Some(model_builder) = runtime_metadata
            .get_mut("model_builder")
            .and_then(Value::as_object_mut)
        {
            if let Some(builder_runtime) = model_builder
                .get_mut("problem")
                .and_then(Value::as_object_mut)
                .and_then(|problem| problem.get_mut("runtime"))
                .and_then(Value::as_object_mut)
            {
                builder_runtime.insert(
                    "output_storage".to_string(),
                    output_storage.clone(),
                );
                builder_runtime.insert(
                    "output_storage_source_dir".to_string(),
                    Value::String(source_dir.clone()),
                );
                builder_runtime.insert(
                    "output_storage_source_stem".to_string(),
                    Value::String(source_stem.clone()),
                );
            }
        }
    }
    Ok(())
}

fn select_live_preparation_scene(
    scene: &fullmag_authoring::SceneDocument,
    allow_legacy_profile: bool,
) -> Result<
    (fullmag_authoring::SceneDocument, fullmag_ir::ExecutionProfileIR),
    ApiError,
> {
    let profile = match scene.study.execution_profile.as_ref() {
        Some(profile) => profile.clone(),
        None if allow_legacy_profile => fullmag_application::legacy_live_execution_profile(),
        None => {
            return Err(ApiError::unprocessable_with_code(
                "accepted_execution_profile_missing",
                "accepted live execution requires a published execution profile",
            ));
        }
    };
    // The profile belongs to the StudyPlan defaults. Injecting it into a legacy
    // Scene before Python capture suppresses its authored execution selectors.
    Ok((scene.clone(), profile))
}

/// Prepare one selected stage without validating the unreduced Study graph.
/// Authored v2 full resets have no StepOutput port, so bind their authored
/// reference before the explicit Stage request is resolved; partial overlays
/// keep their StepOutput port and still require a qualified predecessor.
fn prepare_selected_live_stage_initial_state(
    store: &fullmag_session::SessionStore,
    context: &CurrentLiveRequestContext,
    scene: &fullmag_authoring::SceneDocument,
    study: &mut fullmag_authoring::StudyPlan,
    mut entries: Vec<fullmag_plan::StudyProblemCatalogEntry>,
    selected: usize,
    command: &SessionCommand,
    previous_run_id: Option<&str>,
    prepared_capture: Option<&crate::live_stage_initial_state::PreparedStateCapture>,
) -> Result<(
    fullmag_plan::StudyProblemCatalog,
    Value,
    crate::live_accepted_continuation::InitialStateDecision,
), ApiError> {
    let selected_id = study.steps.get(selected)
        .ok_or_else(|| ApiError::internal("selected live stage index is out of bounds"))?
        .step_id.clone();
    fullmag_application::bind_scene_study_authored_initial_state_ports(
        study, &entries, Some(&selected_id),
    ).map_err(|error| ApiError::unprocessable_with_code(
        "accepted_study_state_flow_invalid",
        format!("authored Study initial state could not be bound: {error:#}"),
    ))?;
    let decision = crate::live_stage_initial_state::resolve_requested_live_initial_state(
        store,
        context,
        scene,
        study,
        &mut entries,
        selected,
        command,
        targets_stage(command.target.as_ref()),
        previous_run_id,
        prepared_capture,
    )?;
    let selected_id = &study.steps[selected].step_id;
    entries.retain(|entry| entry.step_id() == selected_id);
    let problem = entries
        .first()
        .ok_or_else(|| ApiError::unprocessable("selected stage has no bound ProblemIR"))?
        .problem();
    crate::live_stage_initial_state::restrict_live_study_to_selected_step(
        study, selected, problem, &decision,
    )?;
    let catalog = fullmag_plan::StudyProblemCatalog::from_entries(study, entries)
        .map_err(|error| {
            ApiError::unprocessable_with_code(
                "accepted_study_plan_invalid",
                format!("selected StudyPlan input could not be bound: {error}"),
            )
        })?;
    let binding = crate::live_stage_initial_state::selected_initial_state_binding(
        &study.steps[selected], &decision, command.initial_state.as_ref(),
    )?;
    Ok((catalog, binding, decision))
}

#[derive(Debug, Clone)]
enum AppliedScriptResolution {
    None,
    ExecuteDirectly {
        applied: crate::types::AppliedScriptSnapshot,
        logical_script_path: PathBuf,
        asset_root: Option<PathBuf>,
        /// Verified `(canonical_source_path, expected_sha256)` per relative dependency key
        /// (stream-hashed with NO 64 MiB cap and without loading large assets into RAM).
        verified_dependencies: BTreeMap<String, (PathBuf, String)>,
    },
    CanonicalSceneFallback {
        applied: crate::types::AppliedScriptSnapshot,
        drift_reason: String,
    },
}

fn resolve_applied_script_execution(
    applied_script: Option<&crate::types::AppliedScriptSnapshot>,
    scene: &fullmag_authoring::SceneDocument,
    source_script_path: Option<&Path>,
    explicit_asset_root: Option<&Path>,
    workspace_root: &Path,
    allow_canonical_scene_fallback: bool,
) -> Result<AppliedScriptResolution, ApiError> {
    let Some(applied) = applied_script else {
        return Ok(AppliedScriptResolution::None);
    };
    if applied.generated_canonical {
        // Untouched Fullmag-generated starter/canonical script is strictly a
        // projection of SceneDocument (never user-edited Python). Compute uses
        // the canonical SceneDocument directly so it never raises a spurious
        // 409 script_scene_unpatched_conflict when behind and never bypasses
        // live CAS mesh reuse via ExecuteDirectly when synchronized.
        return Ok(AppliedScriptResolution::None);
    }

    let revision_mismatch = applied.scene_revision != scene.revision;
    if applied.unpatched_scene_drift || revision_mismatch {
        let drift_reason = match (applied.unpatched_scene_drift, revision_mismatch) {
            (true, true) => format!(
                "unpatched_scene_drift=true and applied scene_revision {} != current scene revision {}",
                applied.scene_revision, scene.revision
            ),
            (true, false) => format!(
                "unpatched_scene_drift=true at scene_revision {}",
                scene.revision
            ),
            (false, true) => format!(
                "applied scene_revision {} != current scene revision {}",
                applied.scene_revision, scene.revision
            ),
            (false, false) => unreachable!(),
        };
        if !allow_canonical_scene_fallback {
            return Err(ApiError::conflict_with_code(
                "script_scene_unpatched_conflict",
                format!(
                    "Applied script is behind the current scene ({drift_reason}). Patch and apply the script first, or pass allow_canonical_scene_fallback=true to compute from the canonical SceneDocument instead."
                ),
            ));
        }
        return Ok(AppliedScriptResolution::CanonicalSceneFallback {
            applied: applied.clone(),
            drift_reason,
        });
    }

    let actual_source_sha256 = crate::script::sha256_hex(applied.source.as_bytes());
    if actual_source_sha256 != applied.source_sha256 {
        return Err(ApiError::conflict_with_code(
            "accepted_script_source_changed",
            format!(
                "Applied script bytes hash ({actual_source_sha256}) differs from recorded source_sha256 ({}). Re-apply the script before computing.",
                applied.source_sha256
            ),
        ));
    }

    let resolved_asset_root = explicit_asset_root
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| {
            source_script_path
                .and_then(Path::parent)
                .filter(|path| !path.as_os_str().is_empty())
                .map(Path::to_path_buf)
        });

    let verified_dependencies = verify_applied_script_dependency_fingerprints(
        applied,
        resolved_asset_root.as_deref(),
    )?;

    let logical_script_path = source_script_path
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| {
            resolved_asset_root
                .as_deref()
                .unwrap_or(workspace_root)
                .join("applied_script.py")
        });

    Ok(AppliedScriptResolution::ExecuteDirectly {
        applied: applied.clone(),
        logical_script_path,
        asset_root: resolved_asset_root,
        verified_dependencies,
    })
}

/// Integration Risk #1 (ADR 0091): fail closed with `409 script_dependency_drift`
/// if any external asset or local imported helper module recorded in
/// `applied.dependency_fingerprints` changed, became non-regular, escaped
/// `asset_root`, or disappeared between `/apply` and `Compute`.
/// Uses streaming chunked SHA-256 (`BufReader`, NO 64 MiB cap) and returns verified
/// `(canonical_path, expected_sha256)` pairs without loading large assets into RAM.
fn verify_applied_script_dependency_fingerprints(
    applied: &crate::types::AppliedScriptSnapshot,
    asset_root: Option<&Path>,
) -> Result<BTreeMap<String, (PathBuf, String)>, ApiError> {
    if applied.dependency_fingerprints.is_empty() {
        return Ok(BTreeMap::new());
    }
    let Some(root) = asset_root.filter(|path| path.is_dir()) else {
        return Err(ApiError::conflict_with_code(
            "script_dependency_drift",
            "Applied script declares external dependencies, but its asset root directory is unavailable. Re-apply the script before computing.",
        ));
    };
    let canonical_root = crate::script::comparable_path(root);
    let mut verified = BTreeMap::new();
    for (rel_key, expected_sha) in &applied.dependency_fingerprints {
        let rel_path = Path::new(rel_key);
        if rel_key.trim().is_empty()
            || rel_path.is_absolute()
            || rel_path.components().any(|component| {
                matches!(
                    component,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            return Err(ApiError::conflict_with_code(
                "script_dependency_drift",
                format!(
                    "Applied script dependency path `{rel_key}` is not a safe relative path under the script root. Re-apply the script before computing."
                ),
            ));
        }
        let candidate = canonical_root.join(rel_path);
        let meta = std::fs::symlink_metadata(&candidate).map_err(|error| {
            ApiError::conflict_with_code(
                "script_dependency_drift",
                format!(
                    "External dependency `{rel_key}` is missing or unreadable since last Apply ({error}). Re-apply the script before computing."
                ),
            )
        })?;
        if !meta.file_type().is_file() {
            return Err(ApiError::conflict_with_code(
                "script_dependency_drift",
                format!(
                    "External dependency `{rel_key}` is no longer a regular file since last Apply. Re-apply the script before computing."
                ),
            ));
        }
        let resolved = crate::script::comparable_path(&candidate);
        if !resolved.starts_with(&canonical_root) {
            return Err(ApiError::conflict_with_code(
                "script_dependency_drift",
                format!(
                    "External dependency `{rel_key}` resolves outside the script asset root. Re-apply the script before computing."
                ),
            ));
        }
        let actual_sha = crate::script::stream_sha256_regular_file(&candidate).map_err(|error| {
            ApiError::conflict_with_code(
                "script_dependency_drift",
                format!(
                    "External dependency `{rel_key}` could not be hashed before Compute ({error}). Re-apply the script before computing."
                ),
            )
        })?;
        if actual_sha != *expected_sha {
            return Err(ApiError::conflict_with_code(
                "script_dependency_drift",
                format!(
                    "External dependency `{rel_key}` changed on disk since last Apply (expected {expected_sha}, found {actual_sha}). Re-apply the script before computing."
                ),
            ));
        }
        verified.insert(rel_key.clone(), (resolved, expected_sha.clone()));
    }
    Ok(verified)
}

struct StagedAppliedScriptCaptureDir {
    directory: PathBuf,
    entry_path: PathBuf,
}

impl Drop for StagedAppliedScriptCaptureDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl StagedAppliedScriptCaptureDir {
    fn create(
        workspace_root: &Path,
        logical_script_path: &Path,
        source_bytes: &[u8],
        verified_dependencies: &BTreeMap<String, (PathBuf, String)>,
    ) -> Result<Self, ApiError> {
        use sha2::{Digest, Sha256};
        use std::io::{Read, Write};

        std::fs::create_dir_all(workspace_root).map_err(|error| {
            ApiError::internal(format!(
                "failed to create applied-script capture workspace: {error}"
            ))
        })?;
        let canonical_ws = std::fs::canonicalize(workspace_root).map_err(|error| {
            ApiError::internal(format!(
                "failed to canonicalize applied-script capture workspace: {error}"
            ))
        })?;
        let directory = canonical_ws.join(format!(
            ".fullmag-applied-capture-{}",
            crate::types::uuid_v4_hex()
        ));
        std::fs::create_dir(&directory).map_err(|error| {
            ApiError::internal(format!(
                "failed to create private applied-script capture directory: {error}"
            ))
        })?;
        let entry_name = logical_script_path
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .filter(|name| !name.is_empty() && *name != "." && *name != "..")
            .unwrap_or("applied_script.py");
        let entry_path = directory.join(entry_name);
        let staged = Self {
            directory: directory.clone(),
            entry_path: entry_path.clone(),
        };
        let mut buf = [0u8; 64 * 1024];
        for (rel_key, (src_path, expected_sha)) in verified_dependencies {
            let target = directory.join(rel_key);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|error| {
                    ApiError::internal(format!(
                        "failed to stage applied-script dependency parent `{rel_key}`: {error}"
                    ))
                })?;
            }
            let mut src_file = std::fs::File::open(src_path).map_err(|error| {
                ApiError::conflict_with_code(
                    "script_dependency_drift",
                    format!(
                        "External dependency `{rel_key}` could not be opened for staging ({error}). Re-apply the script before computing."
                    ),
                )
            })?;
            let mut dst_file = std::fs::File::create(&target).map_err(|error| {
                ApiError::internal(format!(
                    "failed to create staged applied-script dependency `{rel_key}`: {error}"
                ))
            })?;
            let mut hasher = Sha256::new();
            loop {
                let n = src_file.read(&mut buf).map_err(|error| {
                    ApiError::conflict_with_code(
                        "script_dependency_drift",
                        format!(
                            "External dependency `{rel_key}` could not be read while staging ({error}). Re-apply the script before computing."
                        ),
                    )
                })?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                dst_file.write_all(&buf[..n]).map_err(|error| {
                    ApiError::internal(format!(
                        "failed to write staged applied-script dependency `{rel_key}`: {error}"
                    ))
                })?;
            }
            let staged_sha: String = hasher
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            if staged_sha != *expected_sha {
                return Err(ApiError::conflict_with_code(
                    "script_dependency_drift",
                    format!(
                        "External dependency `{rel_key}` changed while staging immutable compute snapshot (expected {expected_sha}, found {staged_sha}). Re-apply the script before computing."
                    ),
                ));
            }
        }
        std::fs::write(&entry_path, source_bytes).map_err(|error| {
            ApiError::internal(format!(
                "failed to stage applied-script entry `{entry_name}`: {error}"
            ))
        })?;
        Ok(staged)
    }
}

// The Python helper sees an immutable copy. Its directory disappears before
// the worker runs, so only that exact source anchor must be translated back.
fn restore_applied_storage_root(
    problem: &mut fullmag_ir::ProblemIR,
    staged: &Path,
    source_root: &Path,
) {
    let restore = |value: &mut Value| {
        if value.as_str().map(Path::new) == Some(staged) {
            *value = Value::String(source_root.to_string_lossy().into_owned());
        }
    };
    let metadata = &mut problem.problem_meta.runtime_metadata;
    if let Some(value) = metadata.get_mut("output_storage_source_dir") {
        restore(value);
    }
    if let Some(value) = metadata.get_mut("model_builder").and_then(|builder| {
        builder.pointer_mut("/problem/runtime/output_storage_source_dir")
    }) {
        restore(value);
    }
}

fn build_applied_script_provenance_value(resolution: &AppliedScriptResolution) -> Option<Value> {
    match resolution {
        AppliedScriptResolution::None => None,
        AppliedScriptResolution::ExecuteDirectly {
            applied,
            logical_script_path,
            ..
        } => Some(json!({
            "schema_version": "accepted_script_provenance.v1",
            "execution_source": "s2_applied",
            "source_hash": applied.source_sha256,
            "applied_scene_revision": applied.scene_revision,
            "logical_script_path": logical_script_path.display().to_string(),
            "canonical_scene_fallback": false,
            "dependency_fingerprints": applied.dependency_fingerprints,
        })),
        AppliedScriptResolution::CanonicalSceneFallback {
            applied,
            drift_reason,
        } => Some(json!({
            "schema_version": "accepted_script_provenance.v1",
            "execution_source": "canonical_scene_fallback",
            "canonical_scene_fallback": true,
            "fallback_reason": drift_reason,
            "superseded_applied_source_sha256": applied.source_sha256,
            "superseded_applied_scene_revision": applied.scene_revision,
            "unpatched_scene_drift": applied.unpatched_scene_drift,
        })),
    }
}

fn stamp_applied_script_provenance<'a>(
    problems: impl IntoIterator<Item = &'a mut fullmag_ir::ProblemIR>,
    resolution: &AppliedScriptResolution,
) {
    let Some(provenance) = build_applied_script_provenance_value(resolution) else {
        return;
    };
    let direct_source_hash = match resolution {
        AppliedScriptResolution::ExecuteDirectly { applied, .. } => {
            Some(applied.source_sha256.as_str())
        }
        _ => None,
    };
    for problem in problems {
        if let Some(hash) = direct_source_hash {
            problem.problem_meta.source_hash = Some(hash.to_string());
        }
        problem
            .problem_meta
            .runtime_metadata
            .insert("accepted_provenance".to_string(), provenance.clone());
    }
}

/// Only an unambiguous PG-BB -> driven-response pair may resolve "relax"
/// as a provided state. Lagrange P2 retains its typed relaxation request. The accepted worker checks the source completion
/// against this exact input before allowing linearization.
fn bind_relaxed_rf_execution_input(
    study: &fullmag_authoring::StudyPlan,
    inputs: &mut [fullmag_application::StudyStepExecutionInput],
) -> anyhow::Result<()> {
    use fullmag_authoring::{StudyPrimitiveStageKind as Kind, StudyStepKind};
    use fullmag_ir::{BackendTarget, EquilibriumSourceIR, RelaxationAlgorithmIR, StudyIR};

    let mut enabled = study.steps.iter().filter(|s| s.enabled && !matches!(&s.kind, StudyStepKind::Group { .. }));
    let (Some(first), Some(last), None) = (enabled.next(), enabled.next(), enabled.next()) else {
        return Ok(());
    };
    if !matches!(&first.kind, StudyStepKind::Primitive { stage_kind: Kind::Relax })
        || !matches!(&last.kind, StudyStepKind::Primitive { stage_kind: Kind::FrequencyResponse })
    {
        return Ok(());
    }
    let find = |id: &str| inputs.iter().position(|input| input.step_id == id);
    let (Some(i), Some(j)) = (find(&first.step_id), find(&last.step_id)) else {
        anyhow::bail!("Relax and RF require both materialized inputs");
    };
    let source = &inputs[i].problem;
    let target = &inputs[j].problem;
    if target.backend_policy.requested_backend != BackendTarget::Fem
        || !matches!(&target.study, StudyIR::FrequencyResponse {
            equilibrium: EquilibriumSourceIR::RelaxedInitialState, include_mechanics: false, ..
        })
        || !matches!(&source.study, StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb, mechanics: None, ..
        })
    {
        return Ok(());
    }
    let predecessor = crate::accepted_fem_frequency_response_worker::relaxed_source_step(
        &last.inputs, last.initial_state_overlay.is_some(),
    )?;
    if source.backend_policy.requested_backend != BackendTarget::Fem
        || source.requests_p2_magnetization() != target.requests_p2_magnetization()
        || !last.completion_dependencies.contains(&first.step_id)
        || predecessor != first.step_id
    {
        anyhow::bail!("Driven RF with equilibrium_source='relax' requires one matching PG-BB final_state");
    }
    let target = &mut inputs[j].problem;
    if let StudyIR::FrequencyResponse { equilibrium, .. } = &mut target.study {
        target.problem_meta.runtime_metadata.insert(
            "frequency_response_equilibrium_request".into(),
            serde_json::json!("relaxed_initial_state"),
        );
        *equilibrium = EquilibriumSourceIR::Provided;
    }
    Ok(())
}

/// The script's base ProblemIR owns the map declaration. Stage snapshots
/// omit arbitrary runtime metadata during Scene projection, so propagate the
/// declaration only from the source-bound base into its single execution.
fn bind_fmr_map_from_applied_base(
    base: &fullmag_ir::ProblemIR,
    inputs: &mut [fullmag_application::StudyStepExecutionInput],
) -> Result<(), ApiError> {
    let declaration = base.problem_meta.runtime_metadata.get("fmr_map");
    if declaration.is_none() {
        if inputs.iter().any(|input| input.problem.problem_meta.runtime_metadata.contains_key("fmr_map")) {
            return Err(ApiError::unprocessable_with_code(
                "accepted_fmr_map_handoff_invalid",
                "FMR map stage declaration has no matching applied base declaration",
            ));
        }
        return Ok(());
    }
    let [input] = inputs else {
        return Err(ApiError::unprocessable_with_code(
            "accepted_fmr_map_handoff_invalid",
            "An FMR map command must contain exactly one materialized stage",
        ));
    };
    let declaration = declaration.expect("checked above");
    let metadata = &mut input.problem.problem_meta.runtime_metadata;
    if metadata.get("fmr_map").is_some_and(|existing| existing != declaration) {
        return Err(ApiError::unprocessable_with_code(
            "accepted_fmr_map_handoff_invalid",
            "FMR map stage declaration differs from the applied base declaration",
        ));
    }
    metadata.insert("fmr_map".into(), declaration.clone());
    Ok(())
}

/// Expensive preparation with no accepted durable-state publication. It may
/// materialize bounded geometry/cache/staging assets in the workspace and reads
/// immutable profile data; RunIntent/CAS and run catalog publication happen in
/// `commit_prepared_live_accepted`.
#[allow(clippy::too_many_arguments)]
fn prepare_live_accepted(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    store_root: &Path,
    backlog_limit: NonZeroUsize,
    api_instance_id: &str,
    context: &CurrentLiveRequestContext,
    scene: &fullmag_authoring::SceneDocument,
    source_script_path: Option<PathBuf>,
    submission: LiveAcceptedSubmission,
    progress_sender: Option<tokio::sync::mpsc::Sender<crate::script::PythonHelperProgress>>,
    solver_profile: Option<serde_json::Value>,
    cuda_trace: Option<serde_json::Value>,
    applied_script: Option<crate::types::AppliedScriptSnapshot>,
    allow_canonical_scene_fallback: bool,
) -> Result<PreparedLiveAcceptedStudy, ApiError> {
    prepare_live_accepted_with_session_dir(
        repo_root,
        workspace_root,
        asset_root,
        None,
        store_root,
        backlog_limit,
        api_instance_id,
        context,
        scene,
        source_script_path,
        None,
        submission,
        progress_sender,
        solver_profile,
        cuda_trace,
        applied_script,
        allow_canonical_scene_fallback,
    )
}

#[allow(clippy::too_many_arguments)]
fn prepare_live_accepted_with_session_dir(
    repo_root: &Path,
    workspace_root: &Path,
    asset_root: Option<&Path>,
    session_dir: Option<&Path>,
    store_root: &Path,
    backlog_limit: NonZeroUsize,
    api_instance_id: &str,
    context: &CurrentLiveRequestContext,
    scene: &fullmag_authoring::SceneDocument,
    source_script_path: Option<PathBuf>,
    output_defaults: Option<&crate::schemas::output_storage::OutputStorageDefaultsRequest>,
    submission: LiveAcceptedSubmission,
    progress_sender: Option<tokio::sync::mpsc::Sender<crate::script::PythonHelperProgress>>,
    solver_profile: Option<serde_json::Value>,
    cuda_trace: Option<serde_json::Value>,
    applied_script: Option<crate::types::AppliedScriptSnapshot>,
    allow_canonical_scene_fallback: bool,
) -> Result<PreparedLiveAcceptedStudy, ApiError> {
    let applied_resolution = resolve_applied_script_execution(
        applied_script.as_ref(),
        scene,
        source_script_path.as_deref(),
        asset_root,
        workspace_root,
        allow_canonical_scene_fallback,
    )?;
    let is_direct_s2_applied = matches!(
        applied_resolution,
        AppliedScriptResolution::ExecuteDirectly { .. }
    );
    // Script-backed scenes retain relative native mesh references after the
    // startup request. Resolve them with the same original asset parent.
    let has_pinned_stl_sources = scene.objects.iter().any(|object| object.geometry.source_asset.is_some());
    let asset_root = if scene.study.fem_domain_mesh.is_some() || has_pinned_stl_sources {
        asset_root.or_else(|| source_script_path.as_deref().and_then(Path::parent))
    } else {
        asset_root
    };
    let queue_tasks = match &submission {
        LiveAcceptedSubmission::Command { .. } => true,
        LiveAcceptedSubmission::Startup { auto_run, .. } => *auto_run,
    };
    let requested_execution = fullmag_application::RequestedExecution {
        backend: scene.study.requested_backend.clone(),
        device: scene.study.requested_device.clone(),
        precision: scene.study.requested_precision.clone(),
        mode: scene.study.requested_mode.clone(),
        minimum_resources: None,
    };
    requested_execution
        .validate()
        .map_err(|error| ApiError::bad_request(error.to_string()))?;

    let command_gpu_override_ir = match &submission {
        LiveAcceptedSubmission::Command { command, .. } => command
            .gpu_override
            .as_ref()
            .map(|spec| spec.to_gpu_resources_ir().map_err(ApiError::bad_request))
            .transpose()?,
        LiveAcceptedSubmission::Startup { .. } => None,
    };

    // Migrate each legacy step only after Python has captured its authored
    // selectors. Keep the selected default profile outside that Scene capture.
    let needs_legacy_profile_migration = scene.study.execution_profile.is_none();
    let (mut effective_scene, profile) =
        select_live_preparation_scene(scene, docker_api_only_runtime())?;
    if let Some(ref gpu_ir) = command_gpu_override_ir {
        let mut resources = effective_scene
            .study
            .compute_resources
            .clone()
            .unwrap_or_default();
        resources.gpu = Some(gpu_ir.clone());
        effective_scene.study.compute_resources = Some(resources);
        if effective_scene.study.requested_device.eq_ignore_ascii_case("cpu") {
            effective_scene.study.requested_device = "gpu".to_string();
        }
    }

    let (command_id, request_idempotency_key, command_value, startup_source_sha256) =
        match &submission {
            LiveAcceptedSubmission::Command {
                command,
                request_idempotency_key,
                ..
            } => (
                command.command_id.clone(),
                request_idempotency_key.clone(),
                serde_json::to_value(command).map_err(|error| {
                    ApiError::internal(format!("failed to encode live command: {error}"))
                })?,
                None,
            ),
            LiveAcceptedSubmission::Startup {
                request_id,
                source_sha256,
                auto_run: _,
                source_path: _,
            } => (
                request_id.clone(),
                Some(request_id.clone()),
                json!({
                    "kind": "startup_script",
                    "request_id": request_id,
                    "source_sha256": source_sha256,
                }),
                Some(source_sha256.clone()),
            ),
        };
    let applied_script_identity = match &applied_resolution {
        AppliedScriptResolution::None => String::new(),
        AppliedScriptResolution::ExecuteDirectly { applied, .. } => {
            format!("s2_applied:{}", applied.source_sha256)
        }
        AppliedScriptResolution::CanonicalSceneFallback { applied, .. } => {
            format!("canonical_scene_fallback:{}", applied.source_sha256)
        }
    };
    let identity = if applied_script_identity.is_empty() {
        format!(
            "{}\0{}\0{}\0{}\0{}\0{}",
            api_instance_id,
            context.session_id,
            context.session_epoch,
            effective_scene.revision,
            command_id,
            request_idempotency_key.as_deref().unwrap_or_default()
        )
    } else {
        format!(
            "{}\0{}\0{}\0{}\0{}\0{}\0{}",
            api_instance_id,
            context.session_id,
            context.session_epoch,
            effective_scene.revision,
            command_id,
            request_idempotency_key.as_deref().unwrap_or_default(),
            applied_script_identity
        )
    };
    let identity_digest = fullmag_session::hex_sha256(identity.as_bytes());
    let project_digest = fullmag_session::hex_sha256(
        format!("{}\0{}", api_instance_id, context.session_id).as_bytes(),
    );
    let study_id = format!("live-study-{identity_digest}");
    let run_id = format!("run-live-{identity_digest}");
    let project_id = fullmag_application::ProjectId::parse(format!(
        "project-live-{project_digest}"
    ))
    .map_err(|error| ApiError::internal(format!("live project identity is invalid: {error}")))?;

    let store = open_submit_store(store_root)?;

    let defaults = fullmag_authoring::StudyPlanMigrationDefaults {
        model: fullmag_authoring::StudyModelReference {
            model_id: format!("model:live-{project_digest}"),
            version: "1".into(),
        },
        solver_config: fullmag_authoring::StudySolverConfigReference {
            preset_id: "solver:live-workspace".into(),
            version: "1".into(),
        },
        discretization: fullmag_authoring::StudyDiscretizationReference {
            recipe_id: "mesh:live-workspace".into(),
            version: "1".into(),
        },
        execution_profile: fullmag_authoring::StudyExecutionProfileReference {
            profile_id: profile.profile_id.clone(),
            version: profile.version.clone(),
        },
    };
    let mut study = fullmag_authoring::scene_document_to_study_plan(
        &effective_scene,
        study_id,
        effective_scene.revision,
        &defaults,
    )
    .map_err(|error| {
        ApiError::unprocessable_with_code(
            "accepted_study_plan_invalid",
            format!("canonical SceneDocument study projection failed: {error}"),
        )
    })?;

    crate::script::select_scene_pipeline_tasks(&mut study)?;
    let selected_step_index = match &submission {
        LiveAcceptedSubmission::Command { command, .. } => {
            validate_compute_target(command, scene.revision)?;
            if command.kind == "solve" || matches!(command.target.as_ref(), Some(RuntimeCommandTarget::Study)) {
                None
            } else {
                let index = select_live_step(&study, &command.kind, command.target.as_ref())?;
                if let Some(until_seconds) = command.until_seconds {
                    study.steps[index].until_seconds = Some(until_seconds);
                }
                crate::live_accepted_continuation::declare_final_state_output(&mut study.steps[index]);
                Some(index)
            }
        }
        LiveAcceptedSubmission::Startup { .. } => None,
    };
    let selected_step_id = selected_step_index.map(|index| study.steps[index].step_id.clone());
    let mut defaulted_observations = apply_live_accepted_observation_output_defaults(&mut study);

    let closed_loop = has_closed_loop_inspection_pipeline(scene);
    if selected_step_index.is_some() && closed_loop {
        return Err(ApiError::unprocessable_with_code(
            "accepted_study_step_unsupported",
            "single-stage execution requires a physical Run/Relax pipeline",
        ));
    }
    let source_bound_pipeline = closed_loop
        || (selected_step_id.is_none()
            && (has_sequential_physical_pipeline(scene)
                || has_authored_fem_relax_eigen_handoff_pipeline(&effective_scene)));

    // ADR 0091 Option 1A (single-capture guarantee):
    // - When `source_bound_pipeline == false`, execute `S2_applied` ONCE via
    //   `applied_script_source_to_study_execution_inputs` (never entering `closed_capture`).
    // - When `source_bound_pipeline == true`, do NOT run `export-run-config` separately;
    //   instead stage ONE immutable byte set below and run `capture_startup_script_scene_with_options`
    //   with `include_run_config = true` ONCE to derive BOTH provenance capture AND `config`!
    let mut direct_s2_execution = match (&applied_resolution, source_bound_pipeline) {
        (
            AppliedScriptResolution::ExecuteDirectly {
                applied,
                logical_script_path,
                asset_root: applied_asset_root,
                ..
            },
            false,
        ) => {
            let effective_asset_root = applied_asset_root.as_deref().or(asset_root);
            let (mut direct_inputs, mut direct_config) =
                crate::script::applied_script_source_to_study_execution_inputs_with_session_dir(
                    repo_root,
                    workspace_root,
                    logical_script_path,
                    effective_asset_root,
                    session_dir,
                    applied.source.as_bytes(),
                    &applied.source_sha256,
                    &effective_scene,
                    &requested_execution,
                    &study,
                    progress_sender.as_ref(),
                )?;
            // Post-execution dependency fingerprint recheck closes TOCTOU drift
            // during subprocess execution (Integration Risk #1).
            let _ = verify_applied_script_dependency_fingerprints(applied, effective_asset_root)?;
            stamp_applied_script_provenance(
                direct_inputs.iter_mut().map(|input| &mut input.problem),
                &applied_resolution,
            );
            stamp_applied_script_provenance(
                std::iter::once(&mut direct_config.ir)
                    .chain(direct_config.stages.iter_mut().map(|stage| &mut stage.ir)),
                &applied_resolution,
            );
            bind_fmr_map_from_applied_base(&direct_config.ir, &mut direct_inputs)?;
            Some((direct_inputs, direct_config))
        }
        _ => None,
    };

    // Keep these guards in the preparation scope until the final
    // capture.verify_unchanged() and immutable source-asset copy below.
    // The authored scene remains the original full-content transition fence.
    let staged_applied_capture = match (&applied_resolution, source_bound_pipeline) {
        (
            AppliedScriptResolution::ExecuteDirectly {
                applied,
                logical_script_path,
                verified_dependencies,
                ..
            },
            true,
        ) => Some(StagedAppliedScriptCaptureDir::create(
            workspace_root,
            logical_script_path,
            applied.source.as_bytes(),
            verified_dependencies,
        )?),
        _ => None,
    };
    let generated_scene_source = if source_bound_pipeline
        && !is_direct_s2_applied
        && !matches!(
            &submission,
            LiveAcceptedSubmission::Startup {
                source_path: Some(_),
                ..
            }
        ) {
        Some(crate::script::render_accepted_scene_source_bounded(
            repo_root, workspace_root, scene,
        )?)
    } else {
        None
    };
    // SceneDocument carries the STT actions but does not encode material
    // assignments made between scripted Run or Relax captures.
    let capture_fdm_stt_stages = matches!(
        &submission,
        LiveAcceptedSubmission::Startup { source_path: Some(path), .. }
            if path.starts_with(crate::docker_startup::CONTAINER_SOURCE_ROOT)
    ) && scene.study.requested_backend.eq_ignore_ascii_case("fdm")
        && scene.study.stages.iter().any(|stage| stage.kind == "set_spin_torque_enabled");
    // Scripted texture monitors carry stage-specific sampling outputs. Capture
    // the original stage snapshots when the startup pipeline already requires
    // source binding, just as for scripted STT. Scene-only submissions continue
    // through the normal SceneDocument projection.
    let capture_texture_stages = matches!(
        &submission,
        LiveAcceptedSubmission::Startup { source_path: Some(_), .. }
    ) && !scene.monitors.textures.is_empty();
    let capture_authored_stages = capture_fdm_stt_stages || capture_texture_stages;
    let mut closed_capture = if source_bound_pipeline {
        let source_path = match (&submission, &generated_scene_source, &staged_applied_capture) {
            (_, None, Some(staged)) => &staged.entry_path,
            (LiveAcceptedSubmission::Startup { source_path: Some(path), .. }, None, None) => path,
            (_, Some(generated), None) => &generated.path,
            _ => return Err(ApiError::internal("closed-loop source preparation lost its owner")),
        };
        let mut capture = if is_direct_s2_applied {
            // Single Python execution on the immutable staged byte set produces
            // BOTH `capture.scene` / file inventory AND `capture.config`!
            crate::script::capture_startup_script_scene_with_session_dir(
                repo_root,
                workspace_root,
                source_path,
                Some(&requested_execution),
                true,
                session_dir,
            )?
        } else {
            crate::script::capture_startup_script_scene_with_session_dir(
                repo_root,
                workspace_root,
                source_path,
                None,
                capture_authored_stages,
                session_dir,
            )?
        };
        let entry = capture.manifest["entry_relative_path"].as_str().ok_or_else(|| ApiError::unprocessable("captured source entry missing"))?;
        let source = capture.files.get(entry).ok_or_else(|| ApiError::unprocessable("captured source entry bytes missing"))?;
        let captured_source_sha256 = fullmag_session::hex_sha256(source);
        let mut captured_scene: fullmag_authoring::SceneDocument = serde_json::from_value(capture.scene.clone()
            .ok_or_else(|| ApiError::unprocessable("captured source scene missing"))?)
            .map_err(|error| ApiError::unprocessable(format!("captured scene invalid: {error}")))?;
        fullmag_authoring::normalize_scene_document_magnetization_assets(&mut captured_scene);
        let config = if let AppliedScriptResolution::ExecuteDirectly {
            logical_script_path,
            applied,
            asset_root: applied_asset_root,
            ..
        } = &applied_resolution
        {
            if captured_source_sha256 != applied.source_sha256 {
                return Err(ApiError::conflict_with_code(
                    "accepted_script_source_changed",
                    "applied script source differs from its immutable capture",
                ));
            }
            // Verify every captured dependency matches `applied.dependency_fingerprints`
            // AND re-verify source asset_root dependencies post-execution (Integration Risk #1).
            for (rel_key, expected_sha) in &applied.dependency_fingerprints {
                let capture_key = format!("source/{rel_key}");
                if let Some(captured_bytes) = capture.files.get(&capture_key) {
                    let captured_dep_sha = fullmag_session::hex_sha256(captured_bytes);
                    if captured_dep_sha != *expected_sha {
                        return Err(ApiError::conflict_with_code(
                            "script_dependency_drift",
                            format!(
                                "Captured dependency `{rel_key}` hash ({captured_dep_sha}) differs from applied fingerprint ({expected_sha}). Re-apply the script before computing."
                            ),
                        ));
                    }
                }
            }
            let effective_asset_root = applied_asset_root.as_deref().or(asset_root);
            let _ = verify_applied_script_dependency_fingerprints(applied, effective_asset_root)?;
            let mut config = capture
                .config
                .take()
                .ok_or_else(|| ApiError::internal("single-capture S2_applied execution config missing"))?;
            config.ir.problem_meta.source_hash = Some(applied.source_sha256.clone());
            for stage in &mut config.stages {
                stage.ir.problem_meta.source_hash = Some(applied.source_sha256.clone());
            }
            let problems = std::iter::once(&mut config.ir)
                .chain(config.stages.iter_mut().map(|stage| &mut stage.ir));
            let staged = staged_applied_capture.as_ref().ok_or_else(|| {
                ApiError::internal("applied script capture lost its source directory")
            })?;
            let source_root = logical_script_path.parent()
                .filter(|root| root.is_absolute())
                .or(effective_asset_root)
                .unwrap_or(workspace_root);
            // The optional Docker binding can return without consuming its inputs.
            for problem in problems {
                restore_applied_storage_root(problem, &staged.directory, source_root);
            }
            apply_live_output_storage_binding(
                std::iter::once(&mut config.ir)
                    .chain(config.stages.iter_mut().map(|stage| &mut stage.ir)),
                &effective_scene,
                source_script_path.as_deref(),
            )?;
            stamp_applied_script_provenance(
                std::iter::once(&mut config.ir)
                    .chain(config.stages.iter_mut().map(|stage| &mut stage.ir)),
                &applied_resolution,
            );
            config
        } else {
            if let Some(generated) = generated_scene_source.as_ref() {
                if captured_source_sha256 != generated.source_sha256 || source.len() != generated.byte_count {
                    return Err(ApiError::conflict_with_code(
                        "accepted_ui_source_changed", "generated Python source differs from its immutable capture",
                    ));
                }
                // The legacy live preparation wrapper passes a SceneDocument
                // fingerprint here. It is not the SHA of generated Python bytes.
                if let LiveAcceptedSubmission::Startup { source_path: None, source_sha256, .. } = &submission {
                    if source_sha256 != &generated.scene_sha256 {
                        return Err(ApiError::conflict_with_code(
                            "accepted_ui_scene_changed", "UI source fingerprint differs from the captured scene",
                        ));
                    }
                }
                validate_generated_scene_round_trip(scene, &captured_scene)?;
            } else {
                let LiveAcceptedSubmission::Startup { source_path: Some(_), source_sha256, .. } = &submission else {
                    return Err(ApiError::internal("authored startup capture lost its source identity"));
                };
                if captured_source_sha256 != *source_sha256 {
                    return Err(ApiError::conflict_with_code("accepted_script_source_changed", "startup source differs from immutable capture"));
                }
                if &captured_scene != scene {
                    return Err(ApiError::conflict_with_code("accepted_script_scene_changed",
                        "captured script does not reproduce the immutable startup scene"));
                }
            }
            if let Some(mut config) = capture.config.take() {
                if config.stages.is_empty() {
                    return Err(ApiError::unprocessable("scripted startup capture has no stage snapshots"));
                }
                let problems = std::iter::once(&mut config.ir)
                    .chain(config.stages.iter_mut().map(|stage| &mut stage.ir));
                apply_live_output_storage_binding(problems, &effective_scene, Some(source_path))?;
                config
            } else {
                // Bind the profile before preparing geometry for Scene-only input.
                crate::script::scene_document_to_authored_script_config_with_asset_root(
                    repo_root, workspace_root, asset_root, &effective_scene, &requested_execution,
                )?
            }
        };
        capture.verify_unchanged().map_err(|error| ApiError::conflict_with_code(
            "accepted_script_source_changed", format!("source changed during scene preparation: {error:#}")))?;
        Some((capture, config))
    } else { None };
    let reused_inputs = if let LiveAcceptedSubmission::Command {
        geometry_reuse: Some(reference), ..
    } = &submission {
        if !is_direct_s2_applied && closed_capture.is_none() && effective_scene.study.requested_backend.eq_ignore_ascii_case("fem")
            && effective_scene.study.fem_domain_mesh.is_none()
        {
            let reused = crate::live_geometry_mesh_build::load_geometry_reuse_asset(
                &store, &effective_scene, reference,
            ).and_then(|asset| match asset {
                Some(asset) => crate::script::try_reuse_live_geometry_for_study(
                    repo_root, workspace_root, asset_root, &effective_scene, &requested_execution,
                    &study, &asset, &reference.provenance(),
                ),
                None => Ok(None),
            });
            match reused {
                Ok(inputs) => inputs,
                Err(error) => {
                    tracing::warn!(error = %error.message, "using native preparation after mesh reuse evidence failed");
                    None
                }
            }
        } else { None }
    } else { None };
    let used_published_mesh = reused_inputs.is_some();
    let mut inputs = if let Some(inputs) = reused_inputs {
        inputs
    } else if let Some((_, config)) = &closed_capture {
        vec![fullmag_application::StudyStepExecutionInput {
            step_id: study.steps.iter().find(|step| step.enabled).ok_or_else(|| ApiError::unprocessable("closed-loop study has no enabled step"))?.step_id.clone(),
            problem: config.ir.clone(), layers: effective_scene.study.execution_layers.clone(),
        }]
    } else if let Some((direct_inputs, _)) = direct_s2_execution.take() {
        direct_inputs
    } else {
        crate::script::scene_document_to_study_execution_inputs_with_asset_root_and_progress(
        repo_root,
        workspace_root,
        asset_root,
        &effective_scene,
        &requested_execution,
        &study,
        progress_sender.as_ref(),
        )?
    };
    stamp_applied_script_provenance(
        inputs.iter_mut().map(|input| &mut input.problem),
        &applied_resolution,
    );
    if let Some((_, config)) = closed_capture.as_mut() {
        for problem in std::iter::once(&mut config.ir)
            .chain(config.stages.iter_mut().map(|stage| &mut stage.ir))
        {
            problem.problem_meta.runtime_metadata.insert(
                "gpu_reservation_owner_id".to_string(),
                serde_json::Value::String(context.session_id.clone()),
            );
            if let Some(ref gpu_ir) = command_gpu_override_ir {
                let mut resources = fullmag_ir::ComputeResourcesIR::from_problem(problem)
                    .map_err(ApiError::bad_request)?
                    .unwrap_or_default();
                resources.gpu = Some(gpu_ir.clone());
                problem.problem_meta.runtime_metadata.insert(
                    fullmag_ir::COMPUTE_RESOURCES_METADATA_KEY.to_string(),
                    serde_json::to_value(&resources)
                        .map_err(|err| ApiError::internal(format!("encode gpu_override: {err}")))?,
                );
            }
        }
        stamp_applied_script_provenance(
            std::iter::once(&mut config.ir)
                .chain(config.stages.iter_mut().map(|stage| &mut stage.ir)),
            &applied_resolution,
        );
    }
    let report_progress = |label: &str, message: &str| {
        if let Some(sender) = progress_sender.as_ref() {
            let _ = sender.try_send(crate::script::PythonHelperProgress {
                label: label.to_owned(),
                message: message.to_owned(),
            });
        }
    };
    report_progress(
        "Validating materialized Study inputs",
        if used_published_mesh {
            "Reusing the qualified Build Mesh asset. Validating the Study inputs and resolving execution plans."
        } else {
            "Python/Gmsh preparation finished. Validating the materialized Study inputs and resolving execution plans; no solver has started."
        },
    );
    apply_live_output_storage_binding(
        inputs.iter_mut().map(|input| &mut input.problem),
        &effective_scene,
        source_script_path.as_deref(),
    )?;
    if let Some(defaults) = output_defaults {
        crate::live_output_storage::bind_default(
            inputs.iter_mut().map(|input| &mut input.problem),
            defaults,
            source_script_path.as_deref(),
            &effective_scene.scene.name,
        )?;
    }
    for input in &mut inputs {
        input.problem.problem_meta.runtime_metadata.insert(
            "gpu_reservation_owner_id".to_string(),
            serde_json::Value::String(context.session_id.clone()),
        );
        if let Some(ref gpu_ir) = command_gpu_override_ir {
            let mut resources = fullmag_ir::ComputeResourcesIR::from_problem(&input.problem)
                .map_err(ApiError::bad_request)?
                .unwrap_or_default();
            resources.gpu = Some(gpu_ir.clone());
            input.problem.problem_meta.runtime_metadata.insert(
                fullmag_ir::COMPUTE_RESOURCES_METADATA_KEY.to_string(),
                serde_json::to_value(&resources)
                    .map_err(|err| ApiError::internal(format!("encode gpu_override: {err}")))?,
            );
        }
    }
    let migrated_profile = if needs_legacy_profile_migration {
        // Migrate every authored Study step independently.  A whole startup
        // script may carry stage-specific typed ComputeResourcesIR; borrowing
        // the first step's layer for all later steps would silently change
        // that authored intent.  The canonical default profile is shared,
        // while each step keeps its own explicit migration layer.
        let mut profile = None;
        for input in &mut inputs {
            let migration = fullmag_application::migrate_legacy_live_execution(
                &input.problem,
                &requested_execution,
                fullmag_ir::ExecutionOriginKindIR::Study,
                format!("live.scene.study.legacy_execution.{}", input.step_id),
            )
            .map_err(|error| {
                ApiError::unprocessable_with_code("legacy_live_execution_migration_failed", error)
            })?;
            if profile.is_none() {
                profile = Some(migration.profile);
            }
            input.layers = vec![migration.layer];
        }
        Some(profile.ok_or_else(|| {
            ApiError::unprocessable_with_code(
                "accepted_execution_stage_missing",
                "legacy live execution migration has no authored source for the StudyPlan",
            )
        })?)
    } else {
        None
    };

    let profile_catalog = store
        .read_execution_profile_catalog()
        .map_err(|error| profile_catalog_error(error.to_string()))?;
    let (published_profile, migrated_profile_to_publish) =
        if let Some(migrated_profile) = migrated_profile.as_ref() {
            if profile_catalog.entries.iter().any(|entry| {
                entry.profile.profile_id == migrated_profile.profile_id
                    && entry.profile.version == migrated_profile.version
            }) {
                let entry = exact_catalog_profile(&profile_catalog, migrated_profile)?;
                (entry.profile, None)
            } else {
                // Legacy profile publication is deferred until the bounded
                // commit phase.  Preparation must not mutate the accepted
                // store while the transition fence is absent.
                (migrated_profile.clone(), Some(migrated_profile.clone()))
            }
        } else {
            (exact_catalog_profile(&profile_catalog, &profile)?.profile, None)
        };
    let published_profile_sha256 = published_profile
        .canonical_sha256()
        .map_err(|error| profile_catalog_error(error.to_string()))?;
    let published_profile_entry_sha256 = profile_catalog
        .entries
        .iter()
        .find(|entry| {
            entry.profile.profile_id == published_profile.profile_id
                && entry.profile.version == published_profile.version
        })
        .map(|entry| entry.profile_sha256.as_str());
    if let Some(entry_sha256) = published_profile_entry_sha256 {
        if entry_sha256 != published_profile_sha256.as_str() {
            return Err(ApiError::conflict_with_code(
                "execution_profile_hash_conflict",
                format!(
                    "published execution profile `{}/{}` has a catalogue hash that does not match its canonical content",
                    published_profile.profile_id, published_profile.version
                ),
            ));
        }
    }

    let profile_lookup = |profile_id: &str, version: &str| {
        if profile_id == published_profile.profile_id && version == published_profile.version {
            Ok(published_profile.clone())
        } else {
            Err(format!(
                "execution profile `{profile_id}/{version}` is not the pinned live profile"
            ))
        }
    };
    if closed_capture.is_none() {
        fullmag_application::bind_scene_study_physical_state_flow(
            &mut study,
            effective_scene.study.study_pipeline.as_ref(),
            &inputs,
        ).map_err(|error| ApiError::unprocessable_with_code(
            "accepted_study_state_flow_invalid",
            format!("canonical Study state flow could not be bound: {error:#}"),
        ))?;
        bind_relaxed_rf_execution_input(&study, &mut inputs)
            .map_err(|error| ApiError::unprocessable_with_code(
                "accepted_frequency_response_unsupported", error.to_string(),
            ))?;
        fullmag_application::bind_fmr_map_handoff_contract(&mut study, &inputs)
            .map_err(|error| ApiError::unprocessable_with_code(
                "accepted_fmr_map_handoff_invalid", error.to_string(),
            ))?;
    }
    for step in study.steps.iter_mut().filter(|step| step.enabled) {
        use fullmag_authoring::{StudyPortDataKind, StudyPrimitiveStageKind, StudyStepKind};
        if matches!(&step.kind, StudyStepKind::Primitive {
            stage_kind: StudyPrimitiveStageKind::Run
                | StudyPrimitiveStageKind::Relax
                | StudyPrimitiveStageKind::Hysteresis,
        }) && !step.outputs.iter().any(|output| output.data_kind == StudyPortDataKind::State)
        {
            crate::live_accepted_continuation::declare_final_state_output(step);
        }
    }
    let mut script_assets = None;
    let mut prepared_state_asset = None;
    let (mut catalog, mut initial_state) = if let Some((capture, config)) = closed_capture.take() {
        let layers = inputs.first().ok_or_else(|| ApiError::unprocessable("closed-loop migration input missing"))?.layers.clone();
        let bound = fullmag_application::materialize_captured_study_input(
            "script-base", config.ir.clone(), &defaults.execution_profile, layers.clone(),
            |id, version| if id == published_profile.profile_id && version == published_profile.version {
                Ok(published_profile.clone())
            } else { Err("closed-loop execution profile differs from pinned live profile".into()) },
        ).map_err(ApiError::unprocessable)?;
        // Projection validates typed resource intent even before host admission.
        let mut preparation_constraints = requested_execution.clone();
        preparation_constraints.minimum_resources = Some(minimum_resource_budget(
            &bound.problem, &requested_execution.device,
            bound.execution.requested.device == fullmag_ir::ExecutionDevice::Gpu,
        )?);
        let prepared_request = preparation_constraints.for_problem(&bound.problem)
            .map_err(|error| ApiError::unprocessable(error.to_string()))?;
        let mut config = if capture_authored_stages {
            config
        } else if is_direct_s2_applied {
            if effective_scene.study.requested_backend.eq_ignore_ascii_case("fem")
                && config.ir.geometry_assets.is_none()
                && config.shared_geometry_assets.is_none()
            {
                let AppliedScriptResolution::ExecuteDirectly {
                    applied,
                    logical_script_path,
                    asset_root: applied_asset_root,
                    ..
                } = &applied_resolution
                else {
                    return Err(ApiError::internal(
                        "direct S2_applied FEM preparation lost applied script identity",
                    ));
                };
                let effective_asset_root = applied_asset_root.as_deref().or(asset_root);
                let mut materialized_config = crate::script::applied_script_source_to_run_config_with_session_dir(
                    repo_root,
                    workspace_root,
                    logical_script_path,
                    effective_asset_root,
                    session_dir,
                    applied.source.as_bytes(),
                    &applied.source_sha256,
                    &prepared_request,
                    progress_sender.as_ref(),
                )?;
                let _ = verify_applied_script_dependency_fingerprints(
                    applied,
                    effective_asset_root,
                )?;
                let problems = std::iter::once(&mut materialized_config.ir)
                    .chain(materialized_config.stages.iter_mut().map(|stage| &mut stage.ir));
                apply_live_output_storage_binding(
                    problems,
                    &effective_scene,
                    source_script_path.as_deref(),
                )?;
                materialized_config
            } else {
                config
            }
        } else if let Some((startup_path, startup_sha256)) =
            fem_modal_startup_source(&submission, &effective_scene.study.requested_backend, &study)
        {
            let entry = capture.manifest["entry_relative_path"]
                .as_str()
                .ok_or_else(|| ApiError::unprocessable("captured startup source entry missing"))?;
            let source_bytes = capture
                .files
                .get(entry)
                .ok_or_else(|| ApiError::unprocessable("captured startup source bytes missing"))?;
            let effective_asset_root = startup_path.parent().or(asset_root);
            let mut materialized_config = crate::script::applied_script_source_to_run_config_with_session_dir(
                repo_root,
                workspace_root,
                startup_path,
                effective_asset_root,
                session_dir,
                source_bytes,
                startup_sha256,
                &prepared_request,
                progress_sender.as_ref(),
            )?;
            let problems = std::iter::once(&mut materialized_config.ir)
                .chain(materialized_config.stages.iter_mut().map(|stage| &mut stage.ir));
            apply_live_output_storage_binding(
                problems,
                &effective_scene,
                Some(startup_path),
            )?;
            materialized_config
        } else {
            crate::script::scene_document_to_bound_prepared_script_config_with_asset_root(
                repo_root, workspace_root, asset_root, &effective_scene, &prepared_request, &bound.problem,
            )?
        };
        if let Some(defaults) = output_defaults {
            crate::live_output_storage::bind_default(
                std::iter::once(&mut config.ir)
                    .chain(config.stages.iter_mut().map(|stage| &mut stage.ir)),
                defaults,
                source_script_path.as_deref(),
                &effective_scene.scene.name,
            )?;
        }
        for problem in std::iter::once(&mut config.ir)
            .chain(config.stages.iter_mut().map(|stage| &mut stage.ir))
        {
            problem.problem_meta.runtime_metadata.insert(
                "gpu_reservation_owner_id".to_string(),
                serde_json::Value::String(context.session_id.clone()),
            );
            if let Some(ref gpu_ir) = command_gpu_override_ir {
                let mut resources = fullmag_ir::ComputeResourcesIR::from_problem(problem)
                    .map_err(ApiError::bad_request)?
                    .unwrap_or_default();
                resources.gpu = Some(gpu_ir.clone());
                problem.problem_meta.runtime_metadata.insert(
                    fullmag_ir::COMPUTE_RESOURCES_METADATA_KEY.to_string(),
                    serde_json::to_value(&resources)
                        .map_err(|err| ApiError::internal(format!("encode gpu_override: {err}")))?,
                );
            }
        }
        stamp_applied_script_provenance(
            std::iter::once(&mut config.ir)
                .chain(config.stages.iter_mut().map(|stage| &mut stage.ir)),
            &applied_resolution,
        );
        let mut capture = capture;
        fullmag_application::script_source_capture::retain_authored_sources(
            &mut capture.manifest,
            &mut capture.files,
        )
        .map_err(|error| ApiError::unprocessable_with_code(
            "accepted_script_source_retention_failed",
            format!("cannot retain the captured script sources: {error:#}"),
        ))?;
        let compiled = fullmag_application::compile_accepted_closed_loop_pipeline(
            config, study.study_id.clone(), effective_scene.revision, defaults.execution_profile.clone(), layers,
            capture.manifest.clone(),
            |id, version| if id == published_profile.profile_id && version == published_profile.version {
                Ok(published_profile.clone())
            } else { Err("closed-loop execution profile differs from pinned live profile".into()) },
            fullmag_ir::configure_project_autosave_policy,
        ).map_err(|error| ApiError::unprocessable_with_code("accepted_script_compilation_failed",
            format!("canonical closed-loop compilation failed: {error:#}")))?;
        study = compiled.study;
        // An independently compiled Study owns its ports, even if step IDs coincide.
        defaulted_observations.clear();
        script_assets = Some((capture, compiled.source_bytes, compiled.source_reference));
        (compiled.catalog, None)
    } else if let (
        LiveAcceptedSubmission::Command { command, previous_run_id, prepared_capture, .. },
        Some(index),
    ) = (&submission, selected_step_index) {
        let entries = fullmag_application::bind_study_execution_entries(
            &study, inputs, profile_lookup,
        ).map_err(|error| ApiError::unprocessable_with_code(
            "accepted_execution_materialization_failed", error,
        ))?;
        let (catalog, binding, decision) = prepare_selected_live_stage_initial_state(
            &store, context, scene, &mut study, entries, index, command,
            previous_run_id.as_deref(), prepared_capture.as_ref(),
        )?;
        if let crate::live_accepted_continuation::InitialStateDecision::Prepared(state) = decision {
            prepared_state_asset = Some(state);
        }
        (catalog, Some(binding))
    } else {
        let catalog = fullmag_application::materialize_study_execution(&study, inputs, profile_lookup)
            .map_err(|error| ApiError::unprocessable_with_code(
                "accepted_execution_materialization_failed",
                format!("StudyPlan execution materialization failed: {error}"),
            ))?;
        (catalog, None)
    };
    if script_assets.is_none() && selected_step_index.is_none() {
        catalog = fullmag_application::bind_scene_study_authored_initial_states(&mut study, catalog)
            .map_err(|error| ApiError::unprocessable_with_code(
                "accepted_study_state_flow_invalid",
                format!("authored Study initial state could not be bound: {error:#}"),
            ))?;
    }
    if selected_step_index.is_none() {
        if let LiveAcceptedSubmission::Command { command, .. } = &submission {
            if let Some(request) = command.initial_state.as_ref() {
                initial_state = Some(crate::live_stage_initial_state::study_initial_state_binding(
                    &study, request,
                )?);
            }
        }
    }
    let entries = catalog.entries();
    let requested_gpu = requested_execution.device.eq_ignore_ascii_case("gpu");
    let mut run_budget = None;
    let mut deferred_fdm_gpu_bb = BTreeSet::new();
    let mut deferred_response = BTreeSet::new();
    for entry in entries {
        let profile_requests_gpu = entry
            .execution_materialization()
            .is_some_and(|materialization| {
                materialization.requested.device == fullmag_ir::ExecutionDevice::Gpu
            });
        if requested_gpu != profile_requests_gpu
            && !requested_execution.device.eq_ignore_ascii_case("auto")
        {
            return Err(ApiError::conflict_with_code(
                "execution_profile_device_conflict",
                format!(
                    "requested device `{}` does not match the published execution profile materialization for study step `{}`",
                    requested_execution.device,
                    entry.step_id()
                ),
            ));
        }
        let gpu_requested = requested_gpu || profile_requests_gpu;
        if matches!(entry.problem().study, fullmag_ir::StudyIR::FrequencyResponse { .. }) {
            crate::accepted_fem_frequency_response_worker::validate_requested_execution(
                &requested_execution,
            )
            .map_err(|error| ApiError::unprocessable_with_code(
                "accepted_frequency_response_unsupported", error.to_string(),
            ))?;
            deferred_response.insert(entry.step_id().to_owned());
        } else if gpu_requested && !bounded_gpu_scope(entry.problem()) {
            if explicit_fdm_projected_bb(entry.problem()) {
                // Geometry and operator eligibility belong to the lowered plan.
                deferred_fdm_gpu_bb.insert(entry.step_id().to_owned());
            } else {
                return Err(accepted_gpu_scope_error(entry.step_id()));
            }
        }
        let budget = minimum_resource_budget(
            entry.problem(),
            &requested_execution.device,
            profile_requests_gpu,
        )?;
        run_budget = Some(match run_budget {
            Some(existing) => max_resource_budget(existing, budget),
            None => budget,
        });
    }

    if deferred_response.len() > 1 {
        return Err(ApiError::unprocessable_with_code(
            "accepted_frequency_response_unsupported",
            "a live study currently supports one published frequency-response sweep",
        ));
    }
    let mut requested_execution = requested_execution;

    // Validate every lowered step before publishing RunIntent/CAS. A whole
    // startup Study must never leave an accepted durable run behind a later
    // unsupported backend or missing execution plan.
    let lowered = fullmag_plan::lower_study_plan_with_catalog(&study, &catalog).map_err(|error| {
        ApiError::unprocessable_with_code(
            "accepted_execution_plan_invalid",
            format!("canonical accepted study lowering failed: {error}"),
        )
    })?;
    let mut step_ids = Vec::new();
    let mut outputs_derived = false;
    for execution_step in &lowered.steps {
        if !matches!(execution_step.status, fullmag_plan::StudyStepLoweringStatus::Planned) {
            continue;
        }
        let execution_plan = execution_step.execution_plan.as_ref().ok_or_else(|| {
            ApiError::unprocessable_with_code(
                "accepted_execution_plan_invalid",
                format!("accepted study step `{}` has no execution plan", execution_step.step_id),
            )
        })?;
        match execution_plan.common.resolved_backend {
            fullmag_ir::BackendTarget::Fdm | fullmag_ir::BackendTarget::Fem => {}
            backend => {
                return Err(ApiError::unprocessable_with_code(
                    "accepted_backend_unsupported",
                    format!("accepted live execution resolved unsupported backend {backend:?}"),
                ));
            }
        }
        if study.steps.iter().find(|step| step.step_id == execution_step.step_id).is_some_and(|step| {
            step.outputs.iter().any(|port| port.port_id == fullmag_application::FEM_RELAX_STAGE_HANDOFF_PORT_ID
                && port.data_kind == fullmag_authoring::StudyPortDataKind::Artifact)
        }) {
            let (memory, storage) = crate::accepted_relax_equilibrium::handoff_minimum_resources(execution_plan)
                .map_err(|error| ApiError::unprocessable_with_code(
                    "accepted_fem_relax_handoff_budget_invalid", error.to_string(),
                ))?;
            let budget = run_budget.as_mut().ok_or_else(|| ApiError::internal("missing Relax resource budget"))?;
            budget.memory_bytes = budget.memory_bytes.max(memory);
            budget.storage_bytes = budget.storage_bytes.max(storage);
        }
        if deferred_fdm_gpu_bb.remove(&execution_step.step_id) {
            let problem = entries.iter().find(|entry| entry.step_id() == execution_step.step_id)
                .map(|entry| entry.problem());
            if !problem.is_some_and(|problem| bounded_fdm_gpu_bb_plan(problem, execution_plan)) {
                return Err(accepted_gpu_scope_error(&execution_step.step_id));
            }
        }
        if crate::accepted_study_worker::fdm_gpu_charge::module_id(&execution_plan.backend_plan).is_some() {
            let problem = entries.iter().find(|entry| entry.step_id() == execution_step.step_id)
                .map(|entry| entry.problem())
                .ok_or_else(|| ApiError::internal("missing FDM charge problem"))?;
            crate::accepted_study_worker::fdm_gpu_charge::validate_charge_graph(problem)
                .map_err(|error| ApiError::unprocessable_with_code(
                    "accepted_fdm_gpu_charge_graph_required", error.to_string(),
                ))?;
            let step = study.steps.iter_mut().find(|step| step.step_id == execution_step.step_id)
                .ok_or_else(|| ApiError::internal("missing FDM charge step for output binding"))?;
            outputs_derived |= bind_live_fdm_gpu_charge_outputs(step, &defaulted_observations)?;
        }
        if let Some(eigen) = execution_plan.backend_plan.bdmm_eigen() {
            let step = study.steps.iter_mut().find(|step| step.step_id == execution_step.step_id)
                .ok_or_else(|| ApiError::internal("missing BDMM step for output binding"))?;
            let unsupported = |error: String| ApiError::unprocessable_with_code("accepted_bdmm_unsupported", error);
            if requested_execution.device != "cpu" || requested_execution.precision != "double"
                || requested_execution.backend != "fdm" || requested_execution.mode != "strict"
                || initial_state.is_some() || solver_profile.is_some() || cuda_trace.is_some()
                || !step.inputs.is_empty() || !matches!(step.acceptance, fullmag_authoring::StudyAcceptancePolicy::Any)
            {
                return Err(unsupported("BDMM requires a standalone strict FDM CPU double stage with its own equilibrium".into()));
            }
            outputs_derived |= step.outputs.is_empty();
            if step.outputs.is_empty() {
                step.outputs.push(fullmag_authoring::StudyOutputPort {
                    port_id: fullmag_application::MODAL_EIGEN_OUTPUT_PORT.into(),
                    data_kind: fullmag_authoring::StudyPortDataKind::Artifact,
                });
            }
            crate::accepted_fem_modal_worker::validate_declared_outputs(&step.outputs)
                .map_err(|error| unsupported(error.to_string()))?;
            let bytes = crate::accepted_fem_modal_worker::bdmm_generation_budget(eigen)
                .map_err(|error| unsupported(error.to_string()))?;
            let budget = run_budget.as_mut().ok_or_else(|| ApiError::internal("missing BDMM resource budget"))?;
            budget.storage_bytes = budget.storage_bytes.max(bytes.saturating_mul(3));
            budget.memory_bytes = budget.memory_bytes.max(bytes.saturating_mul(4).saturating_add(128 << 20));
        }
        if let fullmag_ir::BackendPlanIR::FemFrequencyResponse(plan) = &execution_plan.backend_plan {
            if !cfg!(feature = "fem-native") {
                return Err(ApiError::unprocessable("native FEM frequency response is unavailable in this runtime"));
            }
            let problem = entries.iter().find(|entry| entry.step_id() == execution_step.step_id)
                .map(|entry| entry.problem()).ok_or_else(|| ApiError::internal("missing immutable response input"))?;
            let device = &requested_execution.device;
            let unsupported = |error: String| ApiError::unprocessable_with_code(
                "accepted_frequency_response_unsupported", error);
            let step = study.steps.iter_mut().find(|step| step.step_id == execution_step.step_id)
                .ok_or_else(|| ApiError::internal("missing response step for output binding"))?;
            if crate::accepted_fem_frequency_response_worker::requires_relaxation_proof(
                problem, &plan.equilibrium,
            ) {
                let source = crate::accepted_fem_frequency_response_worker::relaxed_source_step(
                    &step.inputs, step.initial_state_overlay.is_some(),
                ).map_err(|error| unsupported(error.to_string()))?;
                if !step.completion_dependencies.iter().any(|id| id == source) {
                    return Err(unsupported(
                        "accepted driven response with equilibrium='relax' requires a preceding Relax step input in the Study".into(),
                    ));
                }
            }
            if !matches!(step.acceptance, fullmag_authoring::StudyAcceptancePolicy::Any)
                || initial_state.is_some()
                || solver_profile.is_some()
                || cuda_trace.is_some()
                || !problem.problem_meta.seeds.is_empty()
            {
                return Err(unsupported(
                    "accepted driven response requires Any acceptance and its captured equilibrium M0 (provided or from a preceding Relax stage), without a time-domain initial-state selector, solver profile, CUDA trace or seed".into(),
                ));
            }
            // Scope and runtime resolution both inspect the P2 coefficient count.
            // Use the same private layout as resource admission, after checking the dependency.
            let preview = crate::accepted_fem_frequency_response_worker::live_preflight_plan(
                execution_plan, &step.inputs,
            ).map_err(|error| unsupported(error.to_string()))?;
            crate::accepted_fem_frequency_response_worker::validate_plan_scope(problem, &preview, device)
                .map_err(|error| unsupported(error.to_string()))?;
            let expected_native_device = match device.as_str() {
                "cpu" => Some("cpu"),
                "gpu" => Some("gpu"),
                _ => None,
            };
            let resolved_fr_device =
                crate::accepted_fem_frequency_response_worker::validate_native_runtime(
                    problem,
                    &preview,
                    expected_native_device,
                )
                .map_err(|error| unsupported(error.to_string()))?;
            let fullmag_ir::BackendPlanIR::FemFrequencyResponse(response) = &preview.backend_plan else {
                return Err(ApiError::internal("missing response preview"));
            };
            let mut preflight_plan = std::borrow::Cow::Borrowed(response);
            if response.equilibrium == fullmag_ir::EquilibriumSourceIR::RelaxedInitialState
                && !response.is_lagrange_consistent()
            {
                preflight_plan.to_mut().equilibrium = fullmag_ir::EquilibriumSourceIR::Provided;
            }
            let estimate = crate::accepted_fem_frequency_response_worker::preflight_live_resources(
                &preflight_plan, &step.inputs,
            ).map_err(|error| unsupported(error.to_string()))?;
            let count = plan.frequencies_hz.values_hz.len();
            outputs_derived |= step.outputs.is_empty();
            bind_live_frequency_response_outputs(step, count)
                .map_err(|error| unsupported(error.to_string()))?;
            let budget = run_budget.as_mut().ok_or_else(|| ApiError::internal("missing response resource budget"))?;
            if resolved_fr_device == "gpu" {
                budget.gpu_memory_bytes = budget.gpu_memory_bytes.max(1);
            }
            let multiply = |value: u64, factor| value.checked_mul(factor)
                .ok_or_else(|| unsupported("frequency response reserve overflow".into()));
            budget.memory_bytes = budget.memory_bytes.max(multiply(estimate.peak_working_bytes_upper_bound, 2)?)
                .max(multiply(estimate.publisher_output_bytes_upper_bound, 8)?)
                .max(estimate.bernstein_solver_reserved_bytes);
            let staged_and_retained_bytes =
                crate::accepted_fem_frequency_response_worker::storage_reservation_bytes(estimate)
                    .ok_or_else(|| unsupported("frequency response storage reserve overflow".into()))?;
            crate::accepted_project_storage::AcceptedProjectStorage::preflight_capacity(
                problem, &store, &step.step_id, staged_and_retained_bytes,
            )
            .map_err(|error| unsupported(format!("{error:#}")))?;
            budget.storage_bytes = budget.storage_bytes.max(staged_and_retained_bytes);
            deferred_response.remove(&execution_step.step_id);
        }
        step_ids.push(execution_step.step_id.clone());
    }
    if let Some(step_id) = deferred_fdm_gpu_bb.first() {
        // A skipped or unresolved deferred step must not publish RunIntent/CAS.
        return Err(accepted_gpu_scope_error(step_id));
    }
    if let Some(step_id) = deferred_response.first() {
        return Err(ApiError::unprocessable_with_code(
            "accepted_frequency_response_unsupported",
            format!("frequency-response step `{step_id}` has no supported native FEM plan"),
        ));
    }
    if step_ids.is_empty() {
        return Err(ApiError::unprocessable_with_code(
            "accepted_execution_plan_invalid",
            "accepted study has no planned executable steps",
        ));
    }
    // Lowering determines the active transport route and exact sweep sizes.
    // Output declarations enter the Study digest, so bind captured inputs to
    // the final Study before RunIntent materialization lowers it again.
    if outputs_derived {
        catalog = rebind_live_output_catalog(&study, catalog)
            .map_err(|error| ApiError::unprocessable_with_code(
                "accepted_execution_materialization_failed", error.to_string(),
            ))?;
    }
    requested_execution.minimum_resources = run_budget;

    // Keep the authored document identical to the execution_input pin. The
    // derived legacy profile belongs to the accepted Study, not the editable
    // scene restored after a restart.
    let scene_value = serde_json::to_value(scene).map_err(|error| {
        ApiError::internal(format!("failed to serialize accepted SceneDocument: {error}"))
    })?;
    let mut definition = fullmag_application::ProjectEnvelope::blank(
        project_id.clone(),
        "Live Workspace",
    )
    .map_err(|error| ApiError::internal(format!("failed to create live project envelope: {error}")))?;
    definition.definition.revision = effective_scene.revision;
    definition
        .replace_scene(
            fullmag_application::RawJsonEnvelope::from_value(scene_value)
                .map_err(|error| ApiError::internal(error.to_string()))?,
        )
        .map_err(|error| ApiError::internal(error.to_string()))?;
    definition.definition.revision = effective_scene.revision;
    definition
        .rewrite_known_fields()
        .map_err(|error| ApiError::internal(error.to_string()))?;
    definition
        .validate_for_save()
        .map_err(|error| ApiError::unprocessable_with_code("accepted_project_invalid", error.to_string()))?;

    let mut asset_paths = BTreeMap::new();
    if let Some(prepared) = prepared_state_asset {
        let path = "project/assets/initial-state/prepared-m.json";
        definition.assets.push(fullmag_application::OpaqueAsset::new(path, prepared.bytes, None)
            .map_err(|error| ApiError::unprocessable(error.to_string()))?);
        asset_paths.insert(prepared.artifact_id, path.into());
    }
    if let Some((capture, source_bytes, source_reference)) = script_assets {
        capture.verify_unchanged().map_err(|error| ApiError::conflict_with_code(
            "accepted_script_source_changed", format!("source changed before accepted capture: {error:#}")))?;
        for (relative, bytes) in capture.files {
            let asset_id = format!("script-file-{}", fullmag_application::study_artifact_content_sha256(relative.as_bytes()));
            let path = format!("project/assets/accepted-script/files/{relative}");
            if definition.assets.iter().any(|asset| asset.path() == path) {
                return Err(ApiError::conflict("captured script asset path collision"));
            }
            definition.assets.push(fullmag_application::OpaqueAsset::new(&path, bytes, None)
                .map_err(|error| ApiError::unprocessable(error.to_string()))?);
            asset_paths.insert(asset_id, path);
        }
        if fullmag_application::study_artifact_content_sha256(&source_bytes) != source_reference.content_sha256 {
            return Err(ApiError::conflict("compiled script source reference differs from payload"));
        }
        let path = "project/assets/accepted-script/pipeline-source.json";
        definition.assets.push(fullmag_application::OpaqueAsset::new(path, source_bytes, None)
            .map_err(|error| ApiError::unprocessable(error.to_string()))?);
        asset_paths.insert(source_reference.asset_id, path.to_owned());
        definition.validate_for_save().map_err(|error| ApiError::unprocessable(error.to_string()))?;
    }

    let execution_input = crate::live_execution_binding::input_identity(scene)?;
    let mut parameters = json!({
        "live_workspace": {
            "api_instance_id": api_instance_id,
            "session_id": &context.session_id,
            "session_epoch": context.session_epoch,
            "scene_revision": effective_scene.revision,
            "execution_input": execution_input,
            "command_id": &command_id,
            "request_idempotency_key": &request_idempotency_key,
            "step_id": &selected_step_id,
            "command": &command_value,
            "startup_source_sha256": &startup_source_sha256,
        }
    });
    if let Some(provenance) = build_applied_script_provenance_value(&applied_resolution) {
        parameters["live_workspace"]["accepted_provenance"] = provenance;
    }
    if let AppliedScriptResolution::ExecuteDirectly { applied, .. } = &applied_resolution {
        parameters["live_workspace"]["applied_script_source_sha256"] =
            json!(applied.source_sha256);
    }
    if let Some(parent) = crate::live_execution_binding::next_study_history_parent(
        &store, context, project_id.as_str(),
    )? {
        parameters["live_workspace"]["study_history_parent"] = serde_json::to_value(parent)
            .map_err(|error| ApiError::internal(format!("encode Study history parent: {error}")))?;
    }
    let request_receipt = match &submission {
        LiveAcceptedSubmission::Command { request_receipt, .. } => request_receipt.as_ref(),
        _ => None,
    };
    if let Some(receipt) = request_receipt {
        parameters["live_workspace"]["request_receipt"] = serde_json::to_value(receipt)
            .map_err(|error| ApiError::internal(format!("encode live Compute receipt: {error}")))?;
    }
    if let Some(value) = solver_profile {
        crate::accepted_solver_profile::request_digest(&value)
            .map_err(|error| ApiError::unprocessable_with_code("invalid_solver_profile", error.to_string()))?;
        parameters.as_object_mut().expect("RunSpec parameters object")
            .insert(crate::accepted_solver_profile::PARAMETER.into(), value);
    }
    if let Some(value) = cuda_trace {
        crate::accepted_solver_profile::cuda_trace::request_digest(&value)
            .map_err(|error| ApiError::unprocessable_with_code("invalid_cuda_trace", error.to_string()))?;
        parameters.as_object_mut().expect("RunSpec parameters object")
            .insert(crate::accepted_solver_profile::cuda_trace::PARAMETER.into(), value);
    }
    if let Some(initial_state) = initial_state {
        parameters["live_workspace"]
            .as_object_mut()
            .expect("live_workspace parameters object")
            .insert("initial_state_source".to_string(), initial_state);
    }
    if !queue_tasks {
        parameters
            .as_object_mut()
            .expect("live RunSpec parameters object")
            .insert(
                fullmag_session::ACCEPTED_RUN_START_POLICY_KEY.to_string(),
                json!({
                    "schema_version": "accepted_run_start_policy.v1",
                    "mode": "manual",
                }),
            );
    }
    crate::accepted_solver_profile::validate_study_profile(&parameters, &study, &catalog)
        .map_err(|error| ApiError::unprocessable_with_code(
            if parameters.get(crate::accepted_solver_profile::cuda_trace::PARAMETER).is_some() {
                "accepted_cuda_trace_unsupported"
            } else { "accepted_solver_profile_unsupported" }, error.to_string()))?;
    let intent_id = if let Some(receipt) = request_receipt {
        format!("live-http-v2-{}", receipt.key_sha256)
    } else {
        request_idempotency_key
            .as_deref()
            .map(|key| format!("live-http-{}", fullmag_session::hex_sha256(key.as_bytes())))
            .unwrap_or_else(|| format!("live-command-{identity_digest}"))
    };
    let authored = fullmag_application::RunIntentAuthoring {
        run_id: fullmag_application::RunId::parse(run_id.clone())
            .map_err(|error| ApiError::internal(format!("live run identity is invalid: {error}")))?,
        idempotency_key: intent_id,
        parameters,
        seeds: BTreeMap::new(),
        dependencies: Vec::new(),
        scheduling_priority: 0,
        requested_execution,
    };
    report_progress(
        "Materializing the accepted run definition",
        "Execution plans are resolved. Materializing the accepted run definition from the validated model and Study.",
    );
    let materialization = fullmag_application::prepare_run_intent_materialization(
        &definition,
        &study,
        &catalog,
        authored,
        &asset_paths,
    )
    .map_err(|error| {
        ApiError::unprocessable_with_code(
            "accepted_run_intent_invalid",
            format!("typed live RunIntent materialization failed: {error:#}"),
        )
    })?;
    let mut asset_payloads = BTreeMap::new();
    for (asset_id, path) in &asset_paths {
        let asset = definition.assets.iter().find(|asset| asset.path() == path)
            .ok_or_else(|| ApiError::internal(format!("prepared immutable asset `{asset_id}` is missing")))?;
        asset_payloads.insert(asset_id.clone(), asset.shared_bytes());
    }
    report_progress(
        "Validating and encoding durable inputs",
        "Validating and encoding immutable run inputs before publication. Native domain preparation and Compute have not started.",
    );
    let validated_commit =
        crate::run_intent_persistence::prepare_owned_run_intent_commit_from_materialization(
            materialization,
            asset_payloads,
        )
        .map_err(|error| {
            ApiError::unprocessable_with_code(
                "accepted_run_commit_failed",
                format!("durable accepted RunIntent precommit validation failed: {error:#}"),
            )
        })?;
    Ok(PreparedLiveAcceptedStudy {
        store_root: store_root.to_path_buf(),
        backlog_limit,
        scene: scene.clone(),
        run_id,
        project_id,
        validated_commit,
        step_ids,
        selected_step_id,
        migrated_profile_to_publish,
    })
}

/// Commit one already prepared accepted Study.  This function is deliberately
/// synchronous: callers invoke it only after acquiring the live transition
/// fence, so cancellation cannot abandon a `spawn_blocking` future while its
/// closure continues writing RunIntent/CAS in the background.
pub(crate) fn commit_prepared_live_accepted(
    prepared: &PreparedLiveAcceptedStudy,
) -> Result<AcceptedLiveStudyExecution, ApiError> {
    let store = open_submit_store(&prepared.store_root)?;
    if let Some(profile) = prepared.migrated_profile_to_publish.as_ref() {
        let profile_catalog = store
            .read_execution_profile_catalog()
            .map_err(|error| profile_catalog_error(error.to_string()))?;
        let published = ensure_migrated_profile_published(&store, &profile_catalog, profile)?;
        let expected_sha256 = profile
            .canonical_sha256()
            .map_err(|error| profile_catalog_error(error.to_string()))?;
        if published.profile != *profile || published.profile_sha256 != expected_sha256 {
            return Err(ApiError::conflict_with_code(
                "execution_profile_hash_conflict",
                "legacy execution profile publication did not preserve the prepared profile",
            ));
        }
    }
    // A successful return is the typed commit boundary: the opaque payload
    // was fully validated during preparation, and this helper writes its
    // pinned CAS bytes and RunIntent under one lease. Do not add a fallible
    // post-commit validation here; after acceptance any error path must
    // preserve the accepted identity for recovery.
    let _committed = crate::run_intent_persistence::commit_prepared_run_intent_with_backlog_limit(
        &store,
        &prepared.validated_commit,
        prepared.backlog_limit,
    )
    .map_err(|error| {
        ApiError::unprocessable_with_code(
            "accepted_run_commit_failed",
            format!("durable accepted RunIntent commit failed: {error:#}"),
        )
    })?;
    let preparation_error = match crate::run_intent_persistence::materialize_accepted_run_catalog(
        &store,
        &prepared.run_id,
        &prepared.project_id,
    ) {
        Ok(_) => None,
        Err(error) => {
            let message = format!(
                "durable accepted run catalog materialization failed: {}",
                bounded_recovery_error(format!("{error:#}")),
            );
            tracing::error!(
                run_id = %prepared.run_id,
                error = %message,
                "accepted RunIntent survived derived preparation failure; keeping identity for recovery"
            );
            Some(AcceptedLiveStudyPreparationError {
                code: "accepted_run_catalog_failed".to_string(),
                message,
            })
        }
    };

    Ok(AcceptedLiveStudyExecution {
        run_id: prepared.run_id.clone(),
        step_ids: prepared.step_ids.clone(),
        preparation_error,
    })
}

const MAX_RECOVERY_ERROR_CHARS: usize = 1024;
const ACCEPTED_START_RELEASE_ID_DOMAIN: &str = "fullmag.accepted_run_start_release.v1";

/// Derive the private repository-safe request identity used by the durable
/// accepted-start gate. The public request id remains in the startup/command
/// provenance; this digest only binds the one release record to its run and
/// request without imposing repository-name rules on the public API.
fn accepted_start_release_request_id(run_id: &str, public_request_id: &str) -> String {
    let identity = format!("{ACCEPTED_START_RELEASE_ID_DOMAIN}\0{run_id}\0{public_request_id}");
    format!(
        "accepted-start-{}",
        fullmag_session::hex_sha256(identity.as_bytes())
    )
}

fn bounded_recovery_error(message: String) -> String {
    let mut bounded = message.chars().take(MAX_RECOVERY_ERROR_CHARS).collect::<String>();
    if message.chars().count() > MAX_RECOVERY_ERROR_CHARS {
        bounded.push_str("...");
    }
    bounded
}

fn select_live_step(
    study: &fullmag_authoring::StudyPlan,
    command_kind: &str,
    target: Option<&RuntimeCommandTarget>,
) -> Result<usize, ApiError> {
    use fullmag_authoring::StudyPrimitiveStageKind;
    let expected_kind = match command_kind {
        "run" => StudyPrimitiveStageKind::Run,
        "relax" => StudyPrimitiveStageKind::Relax,
        "hysteresis" => StudyPrimitiveStageKind::Hysteresis,
        _ => return Err(ApiError::unprocessable_with_code(
            "accepted_compute_target_unsupported",
            "selected stage execution requires Run, Relax, or Hysteresis",
        )),
    };
    let candidates = study
        .steps
        .iter()
        .enumerate()
        .filter(|(_, step)| {
            step.enabled
                && matches!(
                    &step.kind,
                    fullmag_authoring::StudyStepKind::Primitive { stage_kind }
                        if *stage_kind == expected_kind
                )
        })
        .map(|(index, _)| index)
        .collect::<Vec<_>>();

    let requested_index = match target {
        Some(RuntimeCommandTarget::StageIndex { stage_index }) => Some(*stage_index as usize),
        Some(RuntimeCommandTarget::StageId { stage_id })
        | Some(RuntimeCommandTarget::CurrentStage {
            stage_id: Some(stage_id),
        }) => Some(study.steps.iter().position(|step| step.step_id == *stage_id)
            .ok_or_else(|| ApiError::not_found_with_code(
                "stage_target_not_found",
                format!("the requested live stage '{stage_id}' does not exist"),
            ))?),
        _ => None,
    };
    if let Some(index) = requested_index {
        if candidates.contains(&index) {
            return Ok(index);
        }
        return Err(ApiError::unprocessable_with_code(
            "accepted_study_step_unsupported",
            "the requested live stage is not an enabled Run/Relax StudyPlan step",
        ));
    }
    if candidates.len() == 1 {
        return Ok(candidates[0]);
    }
    if candidates.is_empty() {
        return Err(ApiError::unprocessable_with_code(
            "accepted_study_step_unsupported",
            "the live StudyPlan has no enabled Run/Relax step for this command",
        ));
    }
    Err(ApiError::unprocessable_with_code(
        "accepted_study_step_ambiguous",
        "a live Run/Relax command must target exactly one enabled StudyPlan step",
    ))
}

fn bind_live_frequency_response_outputs(
    step: &mut fullmag_authoring::StudyStep,
    frequency_count: usize,
) -> anyhow::Result<()> {
    if step.outputs.is_empty() {
        use fullmag_authoring::{StudyOutputPort, StudyPortDataKind};
        step.outputs = std::iter::once("response".to_owned())
            .chain((0..frequency_count).map(|index| format!("response-frequency-{index:06}")))
            .map(|port_id| StudyOutputPort { port_id, data_kind: StudyPortDataKind::Artifact })
            .collect();
    }
    crate::accepted_fem_frequency_response_worker::validate_declared_outputs(
        &step.outputs, frequency_count,
    )
}

fn rebind_live_output_catalog(
    study: &fullmag_authoring::StudyPlan,
    catalog: fullmag_plan::StudyProblemCatalog,
) -> Result<fullmag_plan::StudyProblemCatalog, fullmag_plan::StudyCatalogError> {
    fullmag_plan::StudyProblemCatalog::from_entries(study, catalog.into_entries())
}

/// Supply the accepted-live observation outputs required by the shared FDM/FEM
/// Run/Relax workers when an enabled primitive has no authored outputs. The
/// public authoring projection remains unchanged; explicit outputs and other
/// primitive, macro, group, or unsupported steps retain their authored shape.
fn apply_live_accepted_observation_output_defaults(
    study: &mut fullmag_authoring::StudyPlan,
) -> BTreeSet<String> {
    let mut defaulted = BTreeSet::new();
    for step in &mut study.steps {
        if !step.enabled || !step.outputs.is_empty() {
            continue;
        }
        let needs_observation_outputs = match &step.kind {
            fullmag_authoring::StudyStepKind::Primitive { stage_kind } => matches!(
                *stage_kind,
                fullmag_authoring::StudyPrimitiveStageKind::Run
                    | fullmag_authoring::StudyPrimitiveStageKind::Relax
                    | fullmag_authoring::StudyPrimitiveStageKind::Hysteresis
            ),
            _ => false,
        };
        if needs_observation_outputs {
            defaulted.insert(step.step_id.clone());
            step.outputs = vec![
                fullmag_authoring::StudyOutputPort {
                    port_id: "final_state".to_owned(),
                    data_kind: fullmag_authoring::StudyPortDataKind::State,
                },
                fullmag_authoring::StudyOutputPort {
                    port_id: "total_energy".to_owned(),
                    data_kind: fullmag_authoring::StudyPortDataKind::Scalar,
                },
            ];
        }
    }
    defaulted
}

/// A standalone stationary charge solve preserves M but has no magnetic time
/// step or E_total. Only the implicit energy port may be removed.
fn bind_live_fdm_gpu_charge_outputs(
    step: &mut fullmag_authoring::StudyStep,
    defaulted: &BTreeSet<String>,
) -> Result<bool, ApiError> {
    let Some(index) = step.outputs.iter().position(|port| {
        port.port_id == "total_energy" && port.data_kind == fullmag_authoring::StudyPortDataKind::Scalar
    }) else {
        return Ok(false);
    };
    if !defaulted.contains(&step.step_id) {
        return Err(ApiError::unprocessable_with_code(
            "accepted_fdm_gpu_charge_output_unsupported",
            "stationary FDM GPU charge transport has no magnetic total_energy output",
        ));
    }
    step.outputs.remove(index);
    Ok(true)
}

fn accepted_gpu_scope_error(step_id: &str) -> ApiError {
    ApiError::unprocessable_with_code(
        "accepted_gpu_scope_unsupported",
        format!(
            "accepted GPU execution for study step `{step_id}` requires TimeEvolution, LLG-overdamped Relaxation, Hysteresis, explicit FEM ProjectedGradientBb, strict FP64 FEM Eigenmodes, or explicit FDM ProjectedGradientBb lowered to the qualified native CUDA multilayer scope",
        ),
    )
}

fn explicit_fdm_projected_bb(problem: &fullmag_ir::ProblemIR) -> bool {
    problem.backend_policy.requested_backend == fullmag_ir::BackendTarget::Fdm
        && matches!(&problem.study, fullmag_ir::StudyIR::Relaxation {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb, ..
        })
}

fn bounded_fdm_gpu_bb_plan(
    problem: &fullmag_ir::ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> bool {
    let device = problem.problem_meta.runtime_metadata.get("runtime_selection")
        .and_then(|selection| selection.get("device"))
        .and_then(Value::as_str);
    let explicit_gpu = device.is_some_and(|device| {
        matches!(device, "gpu" | "cuda")
            || device.strip_prefix("cuda:").is_some_and(|index| index.parse::<u32>().is_ok())
    });
    explicit_fdm_projected_bb(problem)
        && explicit_gpu
        && problem.backend_policy.execution_precision == fullmag_ir::ExecutionPrecision::Double
        && problem.validation_profile.execution_mode == fullmag_ir::ExecutionMode::Strict
        && plan.common.execution_mode == fullmag_ir::ExecutionMode::Strict
        && plan.common.requested_backend == fullmag_ir::BackendTarget::Fdm
        && plan.common.resolved_backend == fullmag_ir::BackendTarget::Fdm
        && matches!(&plan.backend_plan, fullmag_ir::BackendPlanIR::FdmMultilayer(multilayer)
            if fullmag_plan::fdm_multilayer_cuda_projected_bb_error(multilayer).is_none())
}

fn bounded_gpu_scope(problem: &fullmag_ir::ProblemIR) -> bool {
    match &problem.study {
        fullmag_ir::StudyIR::TimeEvolution { .. }
        | fullmag_ir::StudyIR::Relaxation {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
            ..
        } => true,
        fullmag_ir::StudyIR::Relaxation {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            ..
        } => bounded_gpu_relaxation_algorithm(
            problem.backend_policy.requested_backend,
            fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        ),
        fullmag_ir::StudyIR::Hysteresis { .. } => {
            matches!(
                problem.backend_policy.requested_backend,
                fullmag_ir::BackendTarget::Fdm | fullmag_ir::BackendTarget::Fem
            )
        }
        fullmag_ir::StudyIR::Eigenmodes { .. } => {
            problem.backend_policy.requested_backend == fullmag_ir::BackendTarget::Fem
                && problem.backend_policy.execution_precision
                    == fullmag_ir::ExecutionPrecision::Double
                && problem.validation_profile.execution_mode == fullmag_ir::ExecutionMode::Strict
        }
        _ => false,
    }
}

/// Accepted GPU direct-minimizer scope is deliberately narrower than the
/// runner support matrix: the first durable Workspace extension is the
/// explicit FEM native CUDA PG-BB lane. Explicit FDM PG-BB is deferred to
/// the separate lowered multilayer-plan gate; other direct minimizers stay closed.
fn bounded_gpu_relaxation_algorithm(
    backend: fullmag_ir::BackendTarget,
    algorithm: fullmag_ir::RelaxationAlgorithmIR,
) -> bool {
    backend == fullmag_ir::BackendTarget::Fem
        && matches!(
            algorithm,
            fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
        )
}

fn minimum_resource_budget(
    problem: &fullmag_ir::ProblemIR,
    requested_device: &str,
    profile_requests_gpu: bool,
) -> Result<fullmag_application::RequestedResourceBudget, ApiError> {
    let resources = fullmag_ir::ComputeResourcesIR::from_problem(problem)
        .map_err(|error| ApiError::unprocessable(format!("invalid compute resources: {error}")))?;
    let cpu_threads = resources
        .as_ref()
        .map(|resources| match resources.parallelism {
            fullmag_ir::ComputeParallelismIR::SingleProcess => {
                resources.cpu.threads.count().map(u64::from).unwrap_or(1)
            }
            fullmag_ir::ComputeParallelismIR::Distributed {
                ranks,
                threads_per_rank,
                ..
            } => u64::from(ranks)
                .checked_mul(u64::from(threads_per_rank))
                .unwrap_or(1),
        })
        .unwrap_or(1);
    let cpu_millis = cpu_threads.checked_mul(1_000).ok_or_else(|| {
        ApiError::unprocessable("compute resources exceed the accepted CPU budget range")
    })?;
    let memory_bytes = resources
        .as_ref()
        .and_then(|resources| resources.ram.reservation_bytes)
        .unwrap_or(1);
    let storage_bytes = resources
        .as_ref()
        .and_then(|resources| resources.scratch.reservation_bytes)
        .unwrap_or(1);
    let authored_gpu_memory = resources
        .as_ref()
        .and_then(|resources| resources.gpu.as_ref())
        .and_then(|gpu| gpu.vram_per_device_bytes)
        .unwrap_or(0);
    let gpu_memory_bytes = authored_gpu_memory.max(
        (requested_device == "gpu" || profile_requests_gpu)
            .then_some(1)
            .unwrap_or(0),
    );
    Ok(fullmag_application::RequestedResourceBudget {
        cpu_millis,
        memory_bytes,
        gpu_memory_bytes,
        storage_bytes,
    })
}

fn max_resource_budget(
    left: fullmag_application::RequestedResourceBudget,
    right: fullmag_application::RequestedResourceBudget,
) -> fullmag_application::RequestedResourceBudget {
    fullmag_application::RequestedResourceBudget {
        cpu_millis: left.cpu_millis.max(right.cpu_millis),
        memory_bytes: left.memory_bytes.max(right.memory_bytes),
        gpu_memory_bytes: left.gpu_memory_bytes.max(right.gpu_memory_bytes),
        storage_bytes: left.storage_bytes.max(right.storage_bytes),
    }
}

pub(crate) fn docker_api_only_runtime() -> bool {
    std::env::var_os("FULLMAG_RUNTIME_SERVICE_CONFIG")
        .is_some_and(|value| !value.is_empty())
}

fn open_submit_store(
    store_root: &Path,
) -> Result<fullmag_session::SessionStore, ApiError> {
    let store = match std::fs::symlink_metadata(store_root) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fullmag_session::SessionStore::open(store_root)
        }
        Ok(_) => fullmag_session::SessionStore::open_existing(store_root),
        Err(error) => {
            return Err(ApiError::with_status_and_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "accepted_execution_store_unavailable",
                format!("failed to inspect durable accepted execution store: {error}"),
            ));
        }
    };
    store.map_err(|error| {
        ApiError::with_status_and_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "accepted_execution_store_unavailable",
            format!("failed to open durable accepted execution store: {error}"),
        )
    })
}

/// Release is an idempotent durable gate operation: the first successful
/// publication is retained and later calls replay its original grant.  Retry
/// only the typed native writer collision around this exact operation; no
/// RunIntent, preparation, or solver work is repeated here.
fn retry_accepted_start_writer_operation<T>(
    operation: impl FnMut() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    fullmag_runtime_control::retry_store_writer_busy(operation)
}

fn exact_catalog_profile(
    catalog: &fullmag_session::execution_profiles::ExecutionProfileCatalog,
    reference: &fullmag_ir::ExecutionProfileIR,
) -> Result<fullmag_session::execution_profiles::ExecutionProfileCatalogEntry, ApiError> {
    let expected_sha256 = reference.canonical_sha256()
        .map_err(|error| profile_catalog_error(error.to_string()))?;
    let entry = catalog
        .entries
        .iter()
        .find(|entry| {
            entry.profile.profile_id == reference.profile_id
                && entry.profile.version == reference.version
        })
        .cloned()
        .ok_or_else(|| {
            ApiError::conflict_with_code(
                "execution_profile_reference_conflict",
                format!(
                    "published execution profile `{}/{}` is not present in the immutable catalogue",
                    reference.profile_id, reference.version
                ),
            )
        })?;
    if entry.profile_sha256 != expected_sha256 || entry.profile != *reference {
        return Err(ApiError::conflict_with_code(
            "execution_profile_hash_conflict",
            "authored live execution profile differs from its immutable catalogue entry",
        ));
    }
    Ok(entry)
}

fn ensure_migrated_profile_published(
    store: &fullmag_session::SessionStore,
    catalog: &fullmag_session::execution_profiles::ExecutionProfileCatalog,
    profile: &fullmag_ir::ExecutionProfileIR,
) -> Result<fullmag_session::execution_profiles::ExecutionProfileCatalogEntry, ApiError> {
    let expected_sha256 = profile
        .canonical_sha256()
        .map_err(|error| profile_catalog_error(error.to_string()))?;
    if let Some(existing) = catalog.entries.iter().find(|entry| {
        entry.profile.profile_id == profile.profile_id && entry.profile.version == profile.version
    }) {
        if existing.profile_sha256 == expected_sha256 && existing.profile == *profile {
            return Ok(existing.clone());
        }
        return Err(ApiError::conflict_with_code(
            "execution_profile_hash_conflict",
            format!(
                "canonical legacy profile `{}/{}` conflicts with the published catalogue hash",
                profile.profile_id, profile.version
            ),
        ));
    }

    const LEGACY_LIVE_PROFILE_INTENT: &str = "live-legacy-execution-default";
    // The scheduler and workers share the store writer. Hold one (re-entrant)
    // writer lease for read-check-publish so a busy writer is retried instead
    // of failing the command, and the catalogue revision cannot move between
    // the lookup and the publication.
    let _publication_lease =
        fullmag_runtime_control::retry_store_writer_busy(|| store.write_transaction())
            .map_err(|error| profile_catalog_error(format!("{error:#}")))?;
    let catalog = store
        .read_execution_profile_catalog()
        .map_err(|error| profile_catalog_error(error.to_string()))?;
    if let Some(existing) = catalog.entries.iter().find(|entry| {
        entry.profile.profile_id == profile.profile_id && entry.profile.version == profile.version
    }) {
        if existing.profile_sha256 == expected_sha256 && existing.profile == *profile {
            return Ok(existing.clone());
        }
        return Err(ApiError::conflict_with_code(
            "execution_profile_hash_conflict",
            format!(
                "canonical legacy profile `{}/{}` conflicts with the published catalogue hash",
                profile.profile_id, profile.version
            ),
        ));
    }
    let publication = store.publish_execution_profile(
        catalog.revision,
        LEGACY_LIVE_PROFILE_INTENT,
        profile.clone(),
    );
    let refreshed = store
        .read_execution_profile_catalog()
        .map_err(|error| profile_catalog_error(error.to_string()))?;
    let entry = refreshed.entries.iter().find(|entry| {
        entry.profile.profile_id == profile.profile_id && entry.profile.version == profile.version
    });
    match (publication, entry) {
        (_, Some(entry))
            if entry.profile_sha256 == expected_sha256 && entry.profile == *profile =>
        {
            Ok(entry.clone())
        }
        (Err(error), _) => Err(ApiError::conflict_with_code(
            "execution_profile_publication_conflict",
            format!("canonical legacy execution profile publication raced: {error}"),
        )),
        (Ok(_), _) => Err(ApiError::conflict_with_code(
            "execution_profile_hash_conflict",
            "canonical legacy execution profile publication did not produce the expected immutable catalogue entry",
        )),
    }
}

fn profile_catalog_error(message: String) -> ApiError {
    ApiError::conflict_with_code(
        "execution_profile_catalog_invalid",
        format!("published execution profile catalogue cannot be used: {message}"),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::Path;

    use crate::types::CurrentLiveRequestContext;

    use super::{
        accepted_frontier_preparation_is_ready, apply_live_output_storage_binding,
        apply_live_accepted_observation_output_defaults,
        apply_resolved_docker_output_storage_binding, bounded_gpu_relaxation_algorithm,
        bounded_recovery_error, bounded_fdm_gpu_bb_plan, explicit_fdm_projected_bb,
        request_accepted_stop_for_catalog, validate_scene_revision_and_content,
        AcceptedLiveStudyExecution, AcceptedLiveStudyPreparationError, MAX_RECOVERY_ERROR_CHARS,
        await_preparation_without_session_transition,
    };

    #[tokio::test]
    async fn accepted_compute_preparation_releases_transition_and_rejects_competing_scene_edit() {
        use std::time::Duration;

        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let context = crate::capture_current_live_request_context(&state)
            .await
            .expect("live request context");
        let captured_scene = crate::router_v2::tests::sample_scene_document();
        {
            let mut current = state.current_live_state.write().await;
            current
                .as_mut()
                .expect("test session")
                .scene_document = Some(captured_scene.clone());
        }

        let transition = state.current_live_session_transition.clone().lock_owned().await;
        let preparation_state = std::sync::Arc::clone(&state);
        let preparation_context = context.clone();
        let preparation_scene = captured_scene.clone();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (continue_tx, continue_rx) = tokio::sync::oneshot::channel();
        let preparation = tokio::spawn(async move {
            await_preparation_without_session_transition(
                &preparation_state,
                &preparation_context,
                &preparation_scene,
                transition,
                async move {
                    let _ = started_tx.send(());
                    let _ = continue_rx.await;
                    Ok::<_, crate::error::ApiError>(())
                },
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(1), started_rx)
            .await
            .expect("preparation should start without retaining the transition")
            .expect("preparation start signal");

        {
            let _transition = tokio::time::timeout(
                Duration::from_secs(1),
                state.current_live_session_transition.lock(),
            )
            .await
            .expect("session reads must acquire the transition during preparation");
            let current = state.current_live_state.read().await;
            assert_eq!(
                current
                    .as_ref()
                    .and_then(|snapshot| snapshot.scene_document.as_ref())
                    .map(|scene| scene.revision),
                Some(captured_scene.revision)
            );
        }

        {
            let _transition = state.current_live_session_transition.lock().await;
            let mut current = state.current_live_state.write().await;
            current
                .as_mut()
                .expect("test session")
                .scene_document
                .as_mut()
                .expect("captured scene")
                .revision += 1;
        }
        continue_tx.send(()).expect("preparation gate is waiting");

        let (result, _transition) = preparation.await.expect("preparation task");
        assert_eq!(
            result.expect_err("scene changes during preparation must fence commit").message,
            "startup_scene_revision_or_content_changed"
        );
    }

    fn grid_refresh_predecessor_snapshot(
        run_status: &str,
    ) -> (
        crate::types::SessionStateResponse,
        CurrentLiveRequestContext,
    ) {
        let request: crate::types::CurrentLiveSnapshotRequest =
            serde_json::from_value(serde_json::json!({
                "session_id": "grid-refresh-predecessor",
                "run": {
                    "run_id": "terminal-run-a",
                    "session_id": "grid-refresh-predecessor",
                    "status": run_status,
                    "total_steps": 1,
                    "artifact_dir": ""
                }
            }))
            .unwrap();
        let mut snapshot = crate::session::default_current_live_state(&request);
        snapshot.run = request.run;
        snapshot.session.run_id = "terminal-run-a".into();
        snapshot.session.status = "awaiting_command".into();
        let context = CurrentLiveRequestContext {
            session_id: snapshot.session.session_id.clone(),
            run_id: Some("terminal-run-a".into()),
            session_epoch: 17,
            request_scope_epoch: "scope:17".into(),
        };
        (snapshot, context)
    }

    fn record_accepted_commit(
        calls: &Cell<usize>,
        run_id: &str,
        step_ids: &[&str],
        preparation_error: Option<AcceptedLiveStudyPreparationError>,
    ) -> Result<AcceptedLiveStudyExecution, crate::error::ApiError> {
        calls.set(calls.get() + 1);
        Ok(AcceptedLiveStudyExecution {
            run_id: run_id.into(),
            step_ids: step_ids.iter().map(|step_id| (*step_id).into()).collect(),
            preparation_error,
        })
    }

    #[test]
    fn accepted_study_grid_refresh_commits_once_then_binds_held_replacement() {
        let (mut snapshot, context) = grid_refresh_predecessor_snapshot("completed");
        let commit_calls = Cell::new(0);
        let accepted = super::commit_prepared_live_study_with_snapshot(
            Some(&mut snapshot),
            &context,
            17,
            "new-grid-study-b",
            &["step-000".into(), "step-001".into()],
            || record_accepted_commit(
                &commit_calls,
                "new-grid-study-b",
                &["step-000", "step-001"],
                Some(AcceptedLiveStudyPreparationError {
                    code: "catalog_pending".into(),
                    message: "held preparation needs recovery".into(),
                }),
            ),
        )
        .expect("a held whole Study may replace its exact terminal predecessor");

        assert_eq!(commit_calls.get(), 1);
        assert_eq!(accepted.run_id, "new-grid-study-b");
        assert_eq!(snapshot.session.run_id, "new-grid-study-b");
        assert_eq!(snapshot.session.status, "waiting_for_compute");
        assert_eq!(snapshot.runtime_status.code, "waiting_for_compute");
        let run = snapshot.run.as_ref().expect("new held Study run");
        assert_eq!(run.run_id, "new-grid-study-b");
        assert_eq!(run.total_steps, 2);
        assert_eq!(snapshot.stage_execution.as_ref().unwrap().stages.len(), 2);
        assert_eq!(
            snapshot
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.get("accepted_preparation"))
                .and_then(|preparation| preparation.get("run_id"))
                .and_then(serde_json::Value::as_str),
            Some("new-grid-study-b")
        );

        let reactivation_context = CurrentLiveRequestContext {
            session_id: snapshot.session.session_id.clone(),
            run_id: Some("new-grid-study-b".into()),
            session_epoch: 17,
            request_scope_epoch: "scope:17".into(),
        };
        let reactivated =
            crate::router_v2::handlers::simulation::commands::prepare_accepted_live_study_snapshot(
                &snapshot,
                &reactivation_context,
                17,
                "new-grid-study-b",
                &["step-000".into(), "step-001".into()],
                "waiting_for_compute",
                None,
            )
            .expect("the exact nonterminal run may rebind its own held context");
        assert_eq!(reactivated.session.run_id, "new-grid-study-b");
    }

    #[test]
    fn accepted_study_preflight_rejects_active_predecessor_before_commit() {
        let (mut snapshot, context) = grid_refresh_predecessor_snapshot("running");
        let commit_calls = Cell::new(0);

        let error = super::commit_prepared_live_study_with_snapshot(
            Some(&mut snapshot),
            &context,
            17,
            "new-grid-study-b",
            &["step-b".into()],
            || record_accepted_commit(
                &commit_calls,
                "new-grid-study-b",
                &["step-b"],
                None,
            ),
        )
        .expect_err("an active predecessor cannot be replaced by a held Study");

        assert_eq!(commit_calls.get(), 0);
        assert_eq!(
            error.message,
            "accepted_live_study_run_replaced_before_publication"
        );
        assert_eq!(snapshot.session.run_id, "terminal-run-a");
        assert_eq!(snapshot.run.as_ref().unwrap().run_id, "terminal-run-a");
    }

    #[test]
    fn accepted_study_preflight_rejects_foreign_or_stale_context_before_commit() {
        let mut missing_snapshot: Option<crate::types::SessionStateResponse> = None;
        let missing_commit_calls = Cell::new(0);
        let error = super::commit_prepared_live_study_with_snapshot(
            missing_snapshot.as_mut(),
            &CurrentLiveRequestContext {
                session_id: "missing-grid-refresh".into(),
                run_id: None,
                session_epoch: 17,
                request_scope_epoch: "scope:17".into(),
            },
            17,
            "new-grid-study-b",
            &["step-b".into()],
            || {
                record_accepted_commit(
                    &missing_commit_calls,
                    "new-grid-study-b",
                    &["step-b"],
                    None,
                )
            },
        )
        .expect_err("a missing current snapshot cannot reach durable commit");
        assert_eq!(missing_commit_calls.get(), 0);
        assert_eq!(error.message, "no active local live workspace");

        let (mut snapshot, mut context) = grid_refresh_predecessor_snapshot("completed");
        context.run_id = Some("foreign-run".into());
        let commit_calls = Cell::new(0);

        let error = super::commit_prepared_live_study_with_snapshot(
            Some(&mut snapshot),
            &context,
            17,
            "new-grid-study-b",
            &["step-b".into()],
            || record_accepted_commit(
                &commit_calls,
                "new-grid-study-b",
                &["step-b"],
                None,
            ),
        )
        .expect_err("a request context for another run must not commit a replacement");

        assert_eq!(commit_calls.get(), 0);
        assert_eq!(error.message, "request_context_stale");
        assert_eq!(snapshot.session.run_id, "terminal-run-a");
        assert_eq!(snapshot.run.as_ref().unwrap().run_id, "terminal-run-a");

        let (mut stale_snapshot, stale_context) =
            grid_refresh_predecessor_snapshot("completed");
        let stale_commit_calls = Cell::new(0);
        let error = super::commit_prepared_live_study_with_snapshot(
            Some(&mut stale_snapshot),
            &stale_context,
            18,
            "new-grid-study-b",
            &["step-b".into()],
            || {
                record_accepted_commit(
                    &stale_commit_calls,
                    "new-grid-study-b",
                    &["step-b"],
                    None,
                )
            },
        )
        .expect_err("a stale session epoch must not reach durable commit");

        assert_eq!(stale_commit_calls.get(), 0);
        assert_eq!(error.message, "request_context_stale");
        assert_eq!(stale_snapshot.session.run_id, "terminal-run-a");
        assert_eq!(stale_snapshot.run.as_ref().unwrap().run_id, "terminal-run-a");
    }

    #[test]
    fn accepted_study_commit_failure_keeps_terminal_predecessor_snapshot() {
        let (mut snapshot, context) = grid_refresh_predecessor_snapshot("completed");
        let commit_calls = Cell::new(0);

        let error = super::commit_prepared_live_study_with_snapshot(
            Some(&mut snapshot),
            &context,
            17,
            "new-grid-study-b",
            &["step-b".into()],
            || {
                commit_calls.set(commit_calls.get() + 1);
                Err(crate::error::ApiError::conflict("test durable commit failure"))
            },
        )
        .expect_err("a failed durable commit must not install its candidate snapshot");

        assert_eq!(commit_calls.get(), 1);
        assert_eq!(error.message, "test durable commit failure");
        assert_eq!(snapshot.session.run_id, "terminal-run-a");
        assert_eq!(snapshot.session.status, "awaiting_command");
        assert_eq!(snapshot.run.as_ref().unwrap().run_id, "terminal-run-a");
        assert_eq!(snapshot.run.as_ref().unwrap().status, "completed");
    }

    fn ui_source_scene() -> fullmag_authoring::SceneDocument {
        serde_json::from_value(serde_json::json!({
            "version": "scene.v2", "revision": 23,
            "scene": {"name": "generated_source_contract"},
            "objects": [{
                "id": "waveguide", "name": "waveguide", "role": "magnet",
                "geometry": {"geometry_kind": "Box",
                    "geometry_params": {"size": [100e-9, 40e-9, 10e-9]}},
                "material_ref": "permalloy", "magnetization_ref": "uniform"
            }],
            "materials": [{"id": "permalloy", "name": "Permalloy",
                "properties": {"Ms": 800e3, "Aex": 13e-12, "alpha": 0.02}}],
            "magnetization_assets": [{"id": "uniform", "name": "Uniform",
                "kind": "preset_texture", "preset_kind": "uniform",
                "preset_params": {"direction": [1.0, 0.0, 0.0]}, "preset_version": 1}],
            "study": {"backend": "fdm", "requested_backend": "fdm",
                "requested_device": "cpu", "requested_precision": "double",
                "fdm": {"default_cell": [10e-9, 10e-9, 10e-9]}}
        })).unwrap()
    }

    fn selected_b_scene_plan() -> (
        fullmag_authoring::SceneDocument,
        fullmag_authoring::StudyPlan,
        fullmag_plan::StudyProblemCatalog,
        fullmag_ir::ProblemIR,
    ) {
        selected_b_scene_plan_with_assignment(None, None)
    }

    #[test]
    fn fem_modal_startup_follows_enabled_tasks_in_the_canonical_plan() {
        use fullmag_authoring::{StudyPrimitiveStageKind, StudyStepKind};

        let (_, mut plan, _, _) = selected_b_scene_plan();
        let submission = super::LiveAcceptedSubmission::Startup {
            request_id: "startup".into(),
            source_sha256: "a".repeat(64),
            auto_run: false,
            source_path: Some(std::path::PathBuf::from("modes.py")),
        };
        for stage_kind in [StudyPrimitiveStageKind::Eigenmodes, StudyPrimitiveStageKind::FrequencyResponse] {
            plan.steps[1].kind = StudyStepKind::Primitive { stage_kind };
            plan.steps[1].enabled = true;
            let source = super::fem_modal_startup_source(&submission, "fem", &plan).unwrap();
            assert_eq!(source.0, std::path::Path::new("modes.py"));
            assert!(super::fem_modal_startup_source(&submission, "fdm", &plan).is_none());
            plan.steps[1].enabled = false;
            assert!(super::fem_modal_startup_source(&submission, "fem", &plan).is_none());
        }
    }

    fn selected_b_scene_plan_with_assignment(
        assignment: Option<serde_json::Value>,
        region_id: Option<&str>,
    ) -> (
        fullmag_authoring::SceneDocument,
        fullmag_authoring::StudyPlan,
        fullmag_plan::StudyProblemCatalog,
        fullmag_ir::ProblemIR,
    ) {
        use fullmag_authoring::{
            StudyExecutionProfileReference, StudyModelReference, StudyPlanMigrationDefaults,
            StudySolverConfigReference,
        };

        let mut scene = ui_source_scene();
        let mut pipeline = serde_json::json!({
            "version": "study_pipeline.v2",
            "nodes": [
                {"node_kind": "primitive", "id": "step:a", "label": "A",
                    "source": "ui_authored", "stage_kind": "run",
                    "payload": {"until_seconds": "1e-12"}},
                {"node_kind": "primitive", "id": "step:b", "label": "B",
                    "source": "ui_authored", "stage_kind": "run",
                    "payload": {"until_seconds": "1e-12"}},
                {"node_kind": "primitive", "id": "step:c", "label": "C",
                    "source": "ui_authored", "stage_kind": "run",
                    "payload": {"until_seconds": "1e-12"}}
            ]
        });
        if let Some(assignment) = assignment {
            pipeline["nodes"][1]["payload"]["stage_magnetization_assignments"] = assignment;
        }
        scene.study.study_pipeline = Some(serde_json::from_value(pipeline).unwrap());

        let profile = fullmag_application::legacy_live_execution_profile();
        let defaults = StudyPlanMigrationDefaults {
            model: StudyModelReference { model_id: "model:p10".into(), version: "1".into() },
            solver_config: StudySolverConfigReference {
                preset_id: "solver:p10".into(), version: "1".into(),
            },
            discretization: fullmag_authoring::StudyDiscretizationReference {
                recipe_id: "mesh:p10".into(), version: "1".into(),
            },
            execution_profile: StudyExecutionProfileReference {
                profile_id: profile.profile_id, version: profile.version,
            },
        };
        let mut study = fullmag_authoring::scene_document_to_study_plan(
            &scene, "study:p10-selected-b", scene.revision, &defaults,
        ).unwrap();
        crate::script::select_scene_pipeline_tasks(&mut study).unwrap();

        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fdm;
        problem.magnets[0].initial_magnetization = Some(
            fullmag_ir::InitialMagnetizationIR::Uniform { value: [1.0, 0.0, 0.0] },
        );
        if let Some(region_id) = region_id {
            problem.object_regions.push(serde_json::from_value(serde_json::json!({
                "region_id": region_id, "owner_object": "strip", "name": "core",
                "shape": {"kind": "box", "size": [80e-9, 20e-9, 6e-9],
                    "center": [0.0, 0.0, 0.0]},
                "texture_override": {"initial_magnetization": {
                    "kind": "uniform", "value": [0.0, 1.0, 0.0]
                }},
            })).unwrap());
        }
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(),
            serde_json::json!({"device": "cpu", "precision": "double"}),
        );
        let inputs = study.steps.iter().filter(|step| step.enabled).map(|step| {
            fullmag_application::StudyStepExecutionInput {
                step_id: step.step_id.clone(),
                problem: problem.clone(),
                layers: Vec::new(),
            }
        }).collect::<Vec<_>>();
        fullmag_application::bind_scene_study_physical_state_flow(
            &mut study, scene.study.study_pipeline.as_ref(), &inputs,
        ).unwrap();
        let entries = study.steps.iter().filter(|step| step.enabled).map(|step| {
            fullmag_plan::StudyProblemCatalogEntry::from_step(step, problem.clone())
        }).collect();
        let catalog = fullmag_plan::StudyProblemCatalog::from_entries(&study, entries).unwrap();
        (scene, study, catalog, problem)
    }

    #[test]
    fn p2_relax_to_provided_rf_binds_only_the_preceding_equilibrium() {
        use fullmag_authoring::{StudyInputSource, StudyPrimitiveStageKind as Kind, StudyStepKind};
        let (_, mut study, _, mut problem) = selected_b_scene_plan();
        study.steps.truncate(2);
        problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
        let mut inputs = Vec::new();
        for (step, stage_kind) in study.steps.iter_mut().zip([Kind::Relax, Kind::FrequencyResponse]) {
            step.inputs.clear();
            step.outputs.clear();
            step.completion_dependencies.clear();
            step.legacy_payload = None;
            step.kind = StudyStepKind::Primitive { stage_kind };
            problem.study = serde_json::from_value(if inputs.is_empty() {
                serde_json::json!({"kind":"relaxation","algorithm":"projected_gradient_bb",
                    "stop":{"torque_tolerance_apm":0.003,"max_steps":500},"sampling":{"outputs":[]}})
            } else {
                serde_json::json!({"kind":"frequency_response",
                    "dynamics":{"kind":"llg","gyromagnetic_ratio":243284.93509399358,"integrator":"auto","fixed_timestep":1e-13},
                    "operator":{"kind":"linearized_llg","include_demag":true},
                    "equilibrium":{"kind":"provided"},"normalization":"unit_l2","damping_policy":"include",
                    "spin_wave_bc":"free","magnetostatic_bc":"open",
                    "excitation":{"field_au_per_m":[0.,0.,795.7747154594767],"phase_rad":0.},
                    "frequencies_hz":{"values_hz":[14.26e9]},"sampling":{"outputs":[
                        {"kind":"frequency_response_output","observable":"m_complex"}]}})
            }).unwrap();
            inputs.push(fullmag_application::StudyStepExecutionInput {
                step_id: step.step_id.clone(), problem: problem.clone(), layers: Vec::new(),
            });
        }
        for order in [1, 2] {
            for input in &mut inputs {
                input.problem.backend_policy.discretization_hints = Some(
                    serde_json::from_value(serde_json::json!({"fem":{"order":order,"hmax":2e-9}}))
                        .unwrap(),
                );
            }
            assert!(inputs.iter().all(|input| input.problem.requests_p2_magnetization() == (order == 2)));
            // An authored relax request must reach the same typed state
            // input in both orders. Conversion is scoped to the live input.
            let mut relaxed = study.clone();
            let mut requested: Vec<_> = inputs.iter().map(|input| {
                fullmag_application::StudyStepExecutionInput {
                    step_id: input.step_id.clone(), problem: input.problem.clone(), layers: Vec::new(),
                }
            }).collect();
            let fullmag_ir::StudyIR::FrequencyResponse { equilibrium, .. } =
                &mut requested[1].problem.study else { unreachable!() };
            *equilibrium = fullmag_ir::EquilibriumSourceIR::RelaxedInitialState;
            fullmag_application::bind_scene_study_physical_state_flow(
                &mut relaxed, None, &requested,
            ).unwrap();
            assert_eq!(relaxed.steps[1].inputs.len(), 1);
            let mut wrong = relaxed.clone();
            wrong.steps[1].inputs[0].required = false;
            assert!(super::bind_relaxed_rf_execution_input(&wrong, &mut requested).is_err());
            assert!(matches!(&requested[1].problem.study, fullmag_ir::StudyIR::FrequencyResponse {
                equilibrium: fullmag_ir::EquilibriumSourceIR::RelaxedInitialState, ..
            }));
            super::bind_relaxed_rf_execution_input(&relaxed, &mut requested).unwrap();
            assert!(matches!(&requested[1].problem.study, fullmag_ir::StudyIR::FrequencyResponse {
                equilibrium: fullmag_ir::EquilibriumSourceIR::Provided, ..
            }));
            assert_eq!(requested[1].problem.problem_meta.runtime_metadata[
                "frequency_response_equilibrium_request"], "relaxed_initial_state");
            assert!(inputs[1].problem.problem_meta.runtime_metadata
                .get("frequency_response_equilibrium_request").is_none());
            if order == 1 {
                let mut provided_p1 = study.clone();
                fullmag_application::bind_scene_study_physical_state_flow(
                    &mut provided_p1, None, &inputs,
                ).unwrap();
                assert!(provided_p1.steps[1].inputs.is_empty());
                assert!(provided_p1.steps[1].completion_dependencies.is_empty());
            }
        }
        // An identical mesh and number of unknowns do not allow crossing
        // from the Bernstein control basis to Lagrange midpoint values.
        let mut nodal: Vec<_> = inputs.iter().map(|input| {
            fullmag_application::StudyStepExecutionInput {
                step_id: input.step_id.clone(), problem: input.problem.clone(), layers: Vec::new(),
            }
        }).collect();
        for input in &mut nodal {
            input.problem.backend_policy.discretization_hints.as_mut().unwrap().fem.as_mut().unwrap()
                .p2_formulation = Some(fullmag_ir::FemP2FormulationIR::LagrangeConsistent);
        }
        let fullmag_ir::StudyIR::FrequencyResponse { equilibrium, solver_policy, .. } =
            &mut nodal[1].problem.study else { unreachable!() };
        *equilibrium = fullmag_ir::EquilibriumSourceIR::RelaxedInitialState;
        *solver_policy = Some(serde_json::from_value(serde_json::json!({"method":"lagrange_direct_fp32"})).unwrap());
        assert!(fullmag_application::bind_scene_study_physical_state_flow(
            &mut study.clone(), None, &nodal,
        ).is_err());
        let fullmag_ir::StudyIR::Relaxation { algorithm, .. } = &mut nodal[0].problem.study else { unreachable!() };
        *algorithm = fullmag_ir::RelaxationAlgorithmIR::TangentNewton;
        let mut lagrange = study.clone();
        fullmag_application::bind_scene_study_physical_state_flow(&mut lagrange, None, &nodal).unwrap();
        super::bind_relaxed_rf_execution_input(&lagrange, &mut nodal).unwrap();
        assert_eq!(lagrange.steps[1].inputs.len(), 1);
        assert!(matches!(&nodal[1].problem.study, fullmag_ir::StudyIR::FrequencyResponse {
            equilibrium: fullmag_ir::EquilibriumSourceIR::RelaxedInitialState, ..
        }));
        let mut standalone = study.clone();
        standalone.steps.remove(0);
        assert!(fullmag_application::bind_scene_study_physical_state_flow(
            &mut standalone.clone(), None, &nodal[1..],
        ).is_err());
        fullmag_application::bind_scene_study_physical_state_flow(
            &mut standalone, None, &inputs[1..],
        ).unwrap();
        assert!(standalone.steps[0].inputs.is_empty());
        let mut incompatible = inputs[1].problem.clone();
        incompatible.magnets[0].region = "different-body".into();
        std::mem::swap(&mut inputs[1].problem, &mut incompatible);
        assert!(fullmag_application::bind_scene_study_physical_state_flow(
            &mut study.clone(), None, &inputs,
        ).is_err());
        inputs[1].problem = incompatible;
        fullmag_application::bind_scene_study_physical_state_flow(
            &mut study, None, &inputs,
        ).unwrap();
        let initial = &study.steps[0];
        let rf = &study.steps[1];
        assert_eq!(initial.outputs[0].port_id, "final_state");
        assert!(rf.outputs.is_empty());
        assert_eq!(rf.completion_dependencies, vec![initial.step_id.clone()]);
        assert_eq!(rf.inputs.len(), 1);
        assert!(rf.inputs[0].required && matches!(
            &rf.inputs[0].source, StudyInputSource::StepOutput { step_id, port, .. }
                if step_id == &initial.step_id && port == "final_state"
        ));
    }

    #[test]
    fn accepted_frequency_response_output_binding_rebinds_derived_study_catalog() {
        let (_, mut study, catalog, _) = selected_b_scene_plan();
        // This inexpensive planner fixture ordinarily binds Run state flow.
        // Isolate its first authored input and restore the empty-output shape
        // seen before live response ports are derived from the native sweep.
        // Remove downstream steps so no state edge depends on those outputs.
        study.steps.truncate(1);
        study.steps[0].inputs.clear();
        study.steps[0].outputs.clear();
        let catalog = fullmag_plan::StudyProblemCatalog::from_entries(
            &study, catalog.into_entries().into_iter().take(1).collect(),
        ).unwrap();
        catalog.validate_for(&study).unwrap();
        let original_entries = catalog.entries().to_vec();
        let revision = study.revision;
        // The live response branch declares outputs only after the first
        // lowering resolves the native sweep size (204 in the pilot).
        assert!(study.steps[0].outputs.is_empty());
        super::bind_live_frequency_response_outputs(&mut study.steps[0], 204).unwrap();
        assert_eq!(study.steps[0].outputs.len(), 205);
        assert_eq!(study.steps[0].outputs[0].port_id, "response");
        assert_eq!(study.steps[0].outputs[204].port_id, "response-frequency-000203");
        assert!(catalog.validate_for(&study).unwrap_err().to_string()
            .contains("different study revision or digest"));

        let rebound = super::rebind_live_output_catalog(&study, catalog).unwrap();
        assert_eq!(study.revision, revision);
        assert_eq!(rebound.entries(), original_entries.as_slice());
        rebound.validate_for(&study).unwrap();
        fullmag_plan::lower_study_plan_with_catalog(&study, &rebound).unwrap();
        // Repeated preparation preserves explicit valid ports and the catalog.
        super::bind_live_frequency_response_outputs(&mut study.steps[0], 204).unwrap();
        assert_eq!(super::rebind_live_output_catalog(&study, rebound.clone()).unwrap(), rebound);
    }

    #[test]
    fn accepted_frequency_response_output_binding_rejects_explicit_invalid_ports() {
        let (_, mut study, _, _) = selected_b_scene_plan();
        study.steps[0].outputs = vec![fullmag_authoring::StudyOutputPort {
            port_id: "final_state".into(),
            data_kind: fullmag_authoring::StudyPortDataKind::State,
        }];
        let explicit = study.steps[0].outputs.clone();
        assert!(super::bind_live_frequency_response_outputs(&mut study.steps[0], 204).is_err());
        assert_eq!(study.steps[0].outputs, explicit);
    }

    fn selected_b_authored_stage_command(scene_revision: u64) -> crate::types::SessionCommand {
        serde_json::from_value(serde_json::json!({
            "seq": 1,
            "command_id": "cmd-selected-b-authored",
            "kind": "run",
            "created_at_unix_ms": 1,
            "target": {"kind": "stage_id", "stage_id": "step:b"},
            "initial_state": {
                "kind": "authored_initial_state",
                "source": {
                    "kind": "stage",
                    "scene_revision": scene_revision,
                    "stage_id": "step:b"
                }
            }
        }))
        .unwrap()
    }

    fn selected_b_request_context() -> crate::types::CurrentLiveRequestContext {
        crate::types::CurrentLiveRequestContext {
            session_id: "session:selected-b-authored".into(),
            run_id: None,
            session_epoch: 1,
            request_scope_epoch: "api:selected-b-authored".into(),
        }
    }

    #[test]
    fn selected_b_null_object_reset_uses_authored_port_before_explicit_stage_resolution() {
        use fullmag_authoring::StudyInputSource;

        let assignment = serde_json::json!({
            "schema_version": "fullmag.magnetization-assignments.v1",
            "assignments": [{
                "object_id": "strip", "region_id": null, "initializer": null
            }]
        });
        let (scene, mut study, catalog, problem) =
            selected_b_scene_plan_with_assignment(Some(assignment), None);
        assert!(study.steps[1].inputs.is_empty());
        let upstream_a_inputs = study.steps[0].inputs.clone();
        assert!(upstream_a_inputs.is_empty());
        let scene_before = serde_json::to_value(&scene).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let store = fullmag_session::SessionStore::open(directory.path()).unwrap();
        let command = selected_b_authored_stage_command(scene.revision);

        let (catalog, _binding, decision) = super::prepare_selected_live_stage_initial_state(
            &store,
            &selected_b_request_context(),
            &scene,
            &mut study,
            catalog.into_entries(),
            1,
            &command,
            None,
            None,
        )
        .expect("the null object initializer is a valid authored full reset for B");

        assert!(matches!(
            decision,
            crate::live_accepted_continuation::InitialStateDecision::Authored { .. }
        ));
        assert!(matches!(
            &study.steps[1].inputs[0].source,
            StudyInputSource::AuthoredInitialState { .. }
        ));
        assert_eq!(study.steps[1].inputs.len(), 1);
        assert!(study.steps[1].inputs[0].required);
        assert_eq!(study.steps[1].inputs[0].data_kind, fullmag_authoring::StudyPortDataKind::State);
        assert!(study.steps[1].initial_state_overlay.is_none());
        assert_eq!(study.steps[0].inputs, upstream_a_inputs);
        assert_eq!(
            study.steps.iter().filter(|step| step.enabled)
                .map(|step| step.step_id.as_str()).collect::<Vec<_>>(),
            vec!["step:b"]
        );
        assert_eq!(
            catalog.entries().iter().map(|entry| entry.step_id()).collect::<Vec<_>>(),
            vec!["step:b"]
        );
        assert_eq!(serde_json::to_value(&scene).unwrap(), scene_before);
        let lowered = fullmag_plan::lower_study_plan(
            &study,
            |_| Ok::<_, String>(problem.clone()),
        )
        .expect("the authored selected-stage plan compiles");
        assert_eq!(
            lowered.steps.iter().filter(|step| step.enabled)
                .map(|step| step.step_id.as_str()).collect::<Vec<_>>(),
            vec!["step:b"]
        );
    }

    #[test]
    fn selected_b_without_reset_still_rejects_explicit_authored_stage_source() {
        let (scene, mut study, catalog, _) = selected_b_scene_plan();
        let original_inputs = study.steps.iter().map(|step| step.inputs.clone()).collect::<Vec<_>>();
        let scene_before = serde_json::to_value(&scene).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let store = fullmag_session::SessionStore::open(directory.path()).unwrap();
        let command = selected_b_authored_stage_command(scene.revision);

        let error = super::prepare_selected_live_stage_initial_state(
            &store,
            &selected_b_request_context(),
            &scene,
            &mut study,
            catalog.into_entries(),
            1,
            &command,
            None,
            None,
        )
        .expect_err("a stage without an authored reset must not gain authored fallback");

        assert_eq!(error.code.as_deref(), Some("stage_state_source_unresolved"));
        assert_eq!(error.message, "the selected stage has no authored texture reset");
        assert_eq!(
            study.steps.iter().map(|step| step.inputs.clone()).collect::<Vec<_>>(),
            original_inputs,
        );
        assert_eq!(serde_json::to_value(&scene).unwrap(), scene_before);
    }

    #[test]
    fn selected_b_rebinds_compatible_predecessor_before_validation_and_compiles_only_b() {
        use fullmag_authoring::StudyInputSource;
        use super::{select_live_step, RuntimeCommandTarget};

        let partial_reset = serde_json::json!({
            "schema_version": "fullmag.magnetization-assignments.v1",
            "assignments": [{
                "object_id": "strip", "region_id": "core",
                "initializer": {"kind": "uniform", "value": [0.0, 1.0, 0.0]}
            }]
        });
        let (scene, mut study, catalog, problem) =
            selected_b_scene_plan_with_assignment(Some(partial_reset), Some("core"));
        let catalog = fullmag_application::bind_scene_study_authored_initial_states(
            &mut study,
            catalog,
        )
        .expect("bind A's authored initial state before selected-stage preparation");
        let upstream_a_inputs = study.steps[0].inputs.clone();
        assert!(matches!(
            &upstream_a_inputs[0].source,
            StudyInputSource::AuthoredInitialState { .. }
        ));
        assert!(study.steps[1].initial_state_overlay.is_some());
        assert!(matches!(
            &study.steps[1].inputs[0].source,
            StudyInputSource::StepOutput { step_id, port, .. }
                if step_id == "step:a" && port == "final_state"
        ));
        assert!(!fullmag_application::bind_scene_study_authored_initial_state_ports(
            &mut study,
            catalog.entries(),
            Some("step:b"),
        )
        .expect("binding selected B must leave its partial overlay input intact"));
        assert_eq!(study.steps[0].inputs, upstream_a_inputs);
        let target = RuntimeCommandTarget::StageId { stage_id: "step:b".into() };
        let selected = select_live_step(&study, "run", Some(&target)).unwrap();
        assert_eq!(study.steps[selected].step_id, "step:b");
        assert!(matches!(
            &study.steps[1].inputs[0].source,
            StudyInputSource::StepOutput { step_id, port, .. }
                if step_id == "step:a" && port == "final_state"
        ));
        assert!(matches!(
            &study.steps[2].inputs[0].source,
            StudyInputSource::StepOutput { step_id, port, .. }
                if step_id == "step:b" && port == "final_state"
        ));

        let directory = tempfile::tempdir().unwrap();
        let store = fullmag_session::SessionStore::open(directory.path()).unwrap();
        let command = selected_b_authored_stage_command(scene.revision);
        let mut unresolved_study = study.clone();
        let error = super::prepare_selected_live_stage_initial_state(
            &store,
            &selected_b_request_context(),
            &scene,
            &mut unresolved_study,
            catalog.entries().to_vec(),
            selected,
            &command,
            None,
            None,
        )
        .expect_err("a partial overlay still needs its qualified predecessor");
        assert!(error.message.contains("unavailable current predecessor"), "{error}");
        assert_eq!(study.steps[0].inputs, upstream_a_inputs);
        assert!(study.steps[1].initial_state_overlay.is_some());

        let a_plan = fullmag_plan::plan(catalog.entries().iter()
            .find(|entry| entry.step_id() == "step:a").unwrap().problem()).unwrap();
        let b_plan = fullmag_plan::plan(catalog.entries().iter()
            .find(|entry| entry.step_id() == "step:b").unwrap().problem()).unwrap();
        let source_layout = fullmag_runner::study_magnetization_layout_for_plan(&a_plan).unwrap();
        let values = match &a_plan.backend_plan {
            fullmag_ir::BackendPlanIR::Fdm(fdm) => vec![[0.6, 0.8, 0.0]; fdm.initial_magnetization.len()],
            _ => panic!("the selected B fixture must use the FDM lane"),
        };
        assert!(!values.is_empty());
        fullmag_runner::materialize_study_magnetization_input(
            &b_plan, &source_layout, &values,
        ).expect("the qualified A layout and samples are compatible with B");
        let decision = crate::live_accepted_continuation::InitialStateDecision::Continuation(
            crate::live_accepted_continuation::ContinuationSource {
                run_id: "run:qualified-a".into(),
                step_id: "step:a".into(),
                case_id: "default".into(),
                artifact_id: "artifact:qualified-a-final-state".into(),
                content_sha256: "a".repeat(64),
                layout: source_layout,
                values,
            },
        );

        crate::live_stage_initial_state::restrict_live_study_to_selected_step(
            &mut study, selected, &problem, &decision,
        ).expect("rebind B to A's qualified result before validating the isolated graph");
        assert_eq!(study.steps[0].inputs, upstream_a_inputs);
        assert!(!study.steps[0].enabled, "A is retained as definition, not scheduled");
        assert!(study.steps[1].enabled);
        assert!(!study.steps[2].enabled, "C is not scheduled by the selected-B request");
        assert!(study.steps[1].completion_dependencies.is_empty());
        assert!(matches!(
            &study.steps[1].inputs[0].source,
            StudyInputSource::PinnedArtifact { artifact_id, content_sha256 }
                if artifact_id == "artifact:qualified-a-final-state"
                    && content_sha256 == &"a".repeat(64)
        ));

        let lowered = fullmag_plan::lower_study_plan(
            &study, |_| Ok::<_, String>(problem.clone()),
        ).expect("the rebound selected plan must pass the normal compiler");
        assert_eq!(
            lowered.steps.iter().filter(|step| step.enabled)
                .map(|step| step.step_id.as_str()).collect::<Vec<_>>(),
            vec!["step:b"],
        );
    }

    #[test]
    fn selected_b_rejects_unqualified_disabled_and_cyclic_predecessors() {
        use fullmag_authoring::StudyInputSource;
        use super::{select_live_step, RuntimeCommandTarget};

        let (scene, study, catalog, _) = selected_b_scene_plan();
        let selected = select_live_step(
            &study,
            "run",
            Some(&RuntimeCommandTarget::StageId { stage_id: "step:b".into() }),
        ).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let store = fullmag_session::SessionStore::open(directory.path()).unwrap();
        let context = crate::types::CurrentLiveRequestContext {
            session_id: "session:p10".into(),
            run_id: None,
            session_epoch: 1,
            request_scope_epoch: "api:p10".into(),
        };

        let error = crate::live_stage_initial_state::resolve_selected_live_initial_state(
            &store, &context, &scene, &study, catalog.entries(), selected, true, None,
        ).unwrap_err();
        assert!(error.message.contains("unavailable current predecessor"), "{error}");

        let mut disabled = study.clone();
        disabled.steps[0].enabled = false;
        let error = crate::live_stage_initial_state::resolve_selected_live_initial_state(
            &store, &context, &scene, &disabled, catalog.entries(), selected, true, None,
        ).unwrap_err();
        assert!(error.message.contains("required predecessor 'step:a' is unavailable"), "{error}");

        let mut cyclic = study;
        cyclic.steps[1].inputs[0].source = StudyInputSource::StepOutput {
            step_id: "step:c".into(), port: "final_state".into(), case_id: "default".into(),
        };
        let error = crate::live_stage_initial_state::resolve_selected_live_initial_state(
            &store, &context, &scene, &cyclic, catalog.entries(), selected, true, None,
        ).unwrap_err();
        assert!(error.message.contains("unsupported predecessor state chain"), "{error}");
    }

    #[test]
    fn legacy_preparation_capture_preserves_cpu_threads_through_python_and_binding() {
        let root = crate::script::repo_root();
        for raw_threads in [
            None,
            Some(serde_json::Value::Null),
            Some(serde_json::json!(1)),
            Some(serde_json::json!(2)),
            Some(serde_json::json!(6)),
        ] {
            let threads = raw_threads
                .as_ref()
                .and_then(serde_json::Value::as_u64)
                .map(|threads| u32::try_from(threads).unwrap());
            let mut document = serde_json::to_value(ui_source_scene()).unwrap();
            if let Some(value) = raw_threads {
                document["study"]["requested_cpu_threads"] = value;
            } else {
                document["study"].as_object_mut().unwrap().remove("requested_cpu_threads");
            }
            let mut authored: fullmag_authoring::SceneDocument =
                serde_json::from_value(document).unwrap();
            authored.study.stages = serde_json::from_value(serde_json::json!([{
                "kind": "run", "entrypoint_kind": "flat_run",
                "until_seconds": 1e-13
            }]))
            .unwrap();
            let (capture_scene, profile) =
                super::select_live_preparation_scene(&authored, true).unwrap();
            let defaults = fullmag_authoring::StudyPlanMigrationDefaults {
                model: fullmag_authoring::StudyModelReference {
                    model_id: "model:legacy-thread-capture".into(),
                    version: "1".into(),
                },
                solver_config: fullmag_authoring::StudySolverConfigReference {
                    preset_id: "solver:legacy-thread-capture".into(),
                    version: "1".into(),
                },
                discretization: fullmag_authoring::StudyDiscretizationReference {
                    recipe_id: "mesh:legacy-thread-capture".into(),
                    version: "1".into(),
                },
                execution_profile: fullmag_authoring::StudyExecutionProfileReference {
                    profile_id: profile.profile_id.clone(),
                    version: profile.version.clone(),
                },
            };
            let study = fullmag_authoring::scene_document_to_study_plan(
                &capture_scene,
                "study:legacy-thread-capture",
                capture_scene.revision,
                &defaults,
            )
            .unwrap();
            let requested = fullmag_application::RequestedExecution {
                backend: "fdm".into(),
                device: "cpu".into(),
                precision: "double".into(),
                mode: "strict".into(),
                minimum_resources: None,
            };
            let workspace = tempfile::tempdir().unwrap();
            let inputs = crate::script::scene_document_to_study_execution_inputs(
                &root,
                workspace.path(),
                &capture_scene,
                &requested,
                &study,
            )
            .expect("capture actual Python Scene-to-IR preparation inputs");
            assert_eq!(inputs.len(), 1);
            for input in inputs {
                assert_eq!(
                    input.problem.problem_meta.runtime_metadata["runtime_selection"]["cpu_threads"]
                        .as_u64(),
                    threads.map(u64::from),
                    "preparation must retain the authored count before migration"
                );
                let location = format!("live.scene.study.legacy_execution.{}", input.step_id);
                let migration = fullmag_application::migrate_legacy_live_execution(
                    &input.problem,
                    &requested,
                    fullmag_ir::ExecutionOriginKindIR::Study,
                    &location,
                )
                .unwrap();
                assert_eq!(migration.profile, profile);
                let bound = fullmag_application::bind_materialized_execution(
                    &input.problem,
                    &migration.materialized,
                )
                .unwrap();
                let worker_resources = fullmag_ir::ComputeResourcesIR::from_problem(&bound)
                    .unwrap()
                    .expect("bound worker resources");
                assert_eq!(worker_resources.cpu.threads.count(), threads);
                assert_eq!(
                    bound.problem_meta.runtime_metadata["runtime_selection"]["cpu_threads"]
                        .as_u64(),
                    threads.map(u64::from)
                );
                let origin = &migration.materialized.origins["resources.cpu.threads"];
                if threads.is_some() {
                    assert_eq!(origin.kind, fullmag_ir::ExecutionOriginKindIR::Study);
                    assert_eq!(origin.location, location);
                } else {
                    assert_eq!(origin.kind, fullmag_ir::ExecutionOriginKindIR::ProductDefault);
                }
            }
            assert!(authored.study.execution_profile.is_none());
        }
    }

    #[test]
    fn preparation_profile_selection_preserves_authored_profiles_and_missing_profile_guard() {
        let legacy = ui_source_scene();
        let error = super::select_live_preparation_scene(&legacy, false).unwrap_err();
        assert!(error.message.contains("published execution profile"));
        let mut authored = legacy;
        let mut profile = fullmag_application::legacy_live_execution_profile();
        profile.profile_id = "exec:authored-thread-capture".into();
        authored.study.execution_profile = Some(profile);
        for allow_legacy in [false, true] {
            let (capture, profile) =
                super::select_live_preparation_scene(&authored, allow_legacy).unwrap();
            assert_eq!(capture, authored);
            assert_eq!(Some(profile), authored.study.execution_profile);
        }
    }

    #[test]
    fn generated_source_projection_keeps_revision_out_of_physics_without_weakening_commit_fence() {
        let authored = ui_source_scene();
        let mut captured = authored.clone();
        captured.revision = 1;
        super::validate_generated_scene_round_trip(&authored, &captured).unwrap();
        let error = validate_scene_revision_and_content(
            authored.revision, captured.revision,
            &serde_json::to_value(&authored).unwrap(), &serde_json::to_value(&captured).unwrap(),
        ).unwrap_err();
        assert_eq!(error.message, "startup_scene_revision_or_content_changed");
    }

    #[test]
    fn generated_source_projection_rejects_changed_physics_and_immutable_object_identity() {
        let authored = ui_source_scene();
        let mut changed = serde_json::to_value(&authored).unwrap();
        changed["materials"][0]["properties"]["Ms"] = serde_json::json!(700e3);
        let changed = serde_json::from_value(changed).unwrap();
        assert!(super::validate_generated_scene_round_trip(&authored, &changed).is_err());
        let mut changed = authored.clone();
        changed.objects[0].id = "foreign-object".into();
        assert!(super::validate_generated_scene_round_trip(&authored, &changed).is_err());
    }

    #[test]
    fn only_an_unchanged_study_command_releases_a_held_run() {
        use super::{command_releases_held_study, RuntimeCommandTarget, SessionCommand};

        let mut command: SessionCommand = serde_json::from_value(serde_json::json!({
            "seq": 1, "command_id": "compute", "kind": "solve", "created_at_unix_ms": 1,
            "target": {"kind": "study"},
        })).unwrap();
        assert!(command_releases_held_study(&command, "held"));
        command.target = Some(RuntimeCommandTarget::StageId { stage_id: "relax".into() });
        assert!(!command_releases_held_study(&command, "held"));
        command.target = Some(RuntimeCommandTarget::Run { run_id: Some("foreign".into()) });
        assert!(!command_releases_held_study(&command, "held"));
        command.target = Some(RuntimeCommandTarget::Study);
        command.until_seconds = Some(1e-12);
        assert!(!command_releases_held_study(&command, "held"));
    }

    #[test]
    fn explicit_unknown_live_stage_never_falls_back_to_the_only_matching_stage() {
        use fullmag_authoring::{StudyPlan, StudyPrimitiveStageKind, StudyStepKind};
        use super::{select_live_step, RuntimeCommandTarget};

        let study = StudyPlan {
            schema_version: "study_plan.v2".into(),
            study_id: "study:test".into(),
            revision: 1,
            source_pipeline_version: None,
            steps: vec![live_step(
                "actual-relax",
                true,
                StudyStepKind::Primitive { stage_kind: StudyPrimitiveStageKind::Relax },
                Vec::new(),
            )],
        };
        for target in [
            RuntimeCommandTarget::StageId { stage_id: "missing".into() },
            RuntimeCommandTarget::CurrentStage { stage_id: Some("missing".into()) },
        ] {
            let error = select_live_step(&study, "relax", Some(&target)).unwrap_err();
            assert_eq!(error.status.as_u16(), 404);
            assert_eq!(error.code.as_deref(), Some("stage_target_not_found"));
        }
        let target = RuntimeCommandTarget::StageId { stage_id: "actual-relax".into() };
        assert_eq!(select_live_step(&study, "relax", Some(&target)).unwrap(), 0);
        assert!(select_live_step(&study, "solve", Some(&target)).is_err());
        assert_eq!(select_live_step(&study, "relax", None).unwrap(), 0);
    }

    fn live_step(
        step_id: &str,
        enabled: bool,
        kind: fullmag_authoring::StudyStepKind,
        outputs: Vec<fullmag_authoring::StudyOutputPort>,
    ) -> fullmag_authoring::StudyStep {
        fullmag_authoring::StudyStep {
            step_id: step_id.to_owned(),
            label: step_id.to_owned(),
            enabled,
            notes: None,
            source: None,
            kind,
            model: fullmag_authoring::StudyModelReference {
                model_id: "model:test".into(),
                version: "1".into(),
            },
            solver_config: fullmag_authoring::StudySolverConfigReference {
                preset_id: "solver:test".into(),
                version: "1".into(),
            },
            discretization: fullmag_authoring::StudyDiscretizationReference {
                recipe_id: "mesh:test".into(),
                version: "1".into(),
            },
            execution_profile: fullmag_authoring::StudyExecutionProfileReference {
                profile_id: "profile:test".into(),
                version: "1".into(),
            },
            until_seconds: None,
            inputs: Vec::new(),
            initial_state_overlay: None,
            completion_dependencies: Vec::new(),
            outputs,
            acceptance: fullmag_authoring::StudyAcceptancePolicy::Any,
            acquisition: fullmag_authoring::StudyAcquisitionPolicy::Exclusive,
            legacy_payload: None,
        }
    }

    fn default_observation_outputs() -> Vec<fullmag_authoring::StudyOutputPort> {
        vec![
            fullmag_authoring::StudyOutputPort {
                port_id: "final_state".into(),
                data_kind: fullmag_authoring::StudyPortDataKind::State,
            },
            fullmag_authoring::StudyOutputPort {
                port_id: "total_energy".into(),
                data_kind: fullmag_authoring::StudyPortDataKind::Scalar,
            },
        ]
    }

    #[test]
    fn fdm_gpu_charge_defaults_preserve_authored_outputs() {
        use fullmag_authoring::{StudyOutputPort, StudyPortDataKind};

        let (_, mut study, _, _) = selected_b_scene_plan();
        study.steps[0].outputs.clear();
        study.steps[1].outputs = default_observation_outputs();
        study.steps[2].outputs.clear();
        let defaults = apply_live_accepted_observation_output_defaults(&mut study);
        // SaveState aliases can be bound after the live defaults.
        let alias = StudyOutputPort {
            port_id: "saved_m".into(),
            data_kind: StudyPortDataKind::State,
        };
        study.steps[0].outputs.push(alias.clone());
        assert!(super::bind_live_fdm_gpu_charge_outputs(&mut study.steps[0], &defaults).unwrap());
        assert_eq!(study.steps[0].outputs, vec![default_observation_outputs()[0].clone(), alias]);
        assert!(!super::bind_live_fdm_gpu_charge_outputs(&mut study.steps[0], &defaults).unwrap());
        // A user declaring the same pair explicitly must get an error, never a partial result.
        assert!(super::bind_live_fdm_gpu_charge_outputs(&mut study.steps[1], &defaults).is_err());
        assert_eq!(study.steps[1].outputs, default_observation_outputs());
        assert_eq!(study.steps[2].outputs, default_observation_outputs());
    }

    #[test]
    fn live_accepted_observation_defaults_are_limited_to_enabled_empty_run_relax_steps() {
        use fullmag_authoring::{StudyPrimitiveStageKind as Stage, StudyStepKind as Kind};

        let explicit = vec![
            fullmag_authoring::StudyOutputPort {
                port_id: "authored-state".into(),
                data_kind: fullmag_authoring::StudyPortDataKind::State,
            },
            fullmag_authoring::StudyOutputPort {
                port_id: "authored-table".into(),
                data_kind: fullmag_authoring::StudyPortDataKind::Table,
            },
        ];
        let antenna = vec![fullmag_authoring::StudyOutputPort {
            port_id: "inspection".into(),
            data_kind: fullmag_authoring::StudyPortDataKind::Artifact,
        }];
        let mut study = fullmag_authoring::StudyPlan {
            schema_version: "study_plan.v2".into(),
            study_id: "study:test".into(),
            revision: 1,
            source_pipeline_version: None,
            steps: vec![
                live_step(
                    "run",
                    true,
                    Kind::Primitive {
                        stage_kind: Stage::Run,
                    },
                    Vec::new(),
                ),
                live_step(
                    "relax",
                    true,
                    Kind::Primitive {
                        stage_kind: Stage::Relax,
                    },
                    Vec::new(),
                ),
                live_step(
                    "disabled-run",
                    false,
                    Kind::Primitive {
                        stage_kind: Stage::Run,
                    },
                    Vec::new(),
                ),
                live_step(
                    "explicit-run",
                    true,
                    Kind::Primitive {
                        stage_kind: Stage::Run,
                    },
                    explicit.clone(),
                ),
                live_step(
                    "eigenmodes",
                    true,
                    Kind::Primitive {
                        stage_kind: Stage::Eigenmodes,
                    },
                    Vec::new(),
                ),
                live_step(
                    "antenna",
                    true,
                    Kind::Primitive {
                        stage_kind: Stage::AntennaFieldSolve,
                    },
                    antenna.clone(),
                ),
                live_step(
                    "empty-antenna",
                    true,
                    Kind::Primitive {
                        stage_kind: Stage::AntennaFieldSolve,
                    },
                    Vec::new(),
                ),
                live_step(
                    "macro",
                    true,
                    Kind::Macro {
                        macro_kind: fullmag_authoring::StudyMacroStageKind::RelaxRun,
                    },
                    Vec::new(),
                ),
                live_step(
                    "group",
                    true,
                    Kind::Group {
                        child_step_ids: Vec::new(),
                    },
                    Vec::new(),
                ),
                live_step(
                    "unsupported",
                    true,
                    Kind::Unsupported {
                        unsupported_kind: "future_step".into(),
                        payload: serde_json::json!({}),
                    },
                    Vec::new(),
                ),
            ],
        };

        apply_live_accepted_observation_output_defaults(&mut study);

        assert_eq!(study.steps[0].outputs, default_observation_outputs());
        assert_eq!(study.steps[1].outputs, default_observation_outputs());
        assert!(study.steps[2].outputs.is_empty());
        assert_eq!(study.steps[3].outputs, explicit);
        assert!(study.steps[4].outputs.is_empty());
        assert_eq!(study.steps[5].outputs, antenna);
        assert!(study.steps[6].outputs.is_empty());
        assert!(study.steps[7].outputs.is_empty());
        assert!(study.steps[8].outputs.is_empty());
        assert!(study.steps[9].outputs.is_empty());
    }

    #[test]
    fn startup_commit_guard_rejects_changed_scene_revision() {
        let scene = serde_json::json!({"scene": "same"});
        let error = validate_scene_revision_and_content(8, 9, &scene, &scene).unwrap_err();
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
        assert_eq!(error.message, "startup_scene_revision_or_content_changed");
    }

    #[test]
    fn startup_commit_guard_rejects_changed_scene_content_at_same_revision() {
        let current = serde_json::json!({"scene": "old"});
        let prepared = serde_json::json!({"scene": "new"});
        let error = validate_scene_revision_and_content(9, 9, &current, &prepared).unwrap_err();
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
        assert_eq!(error.message, "startup_scene_revision_or_content_changed");
    }

    #[test]
    fn docker_output_binding_skips_managed_ui_source_outside_container_prefix() {
        let mut inputs = Vec::new();
        let scene = fullmag_authoring::SceneDocument::default();
        apply_live_output_storage_binding(
            &mut inputs,
            &scene,
            Some(Path::new("/workspace/ui/scene.py")),
        )
        .expect("managed UI sources must retain their existing output policy");
    }

    #[test]
    fn docker_output_binding_applies_resolved_policy_to_each_study_step() {
        let output_storage = fullmag_ir::OutputStorageIR {
            output_dir: Some("/opt/fullmag/script-output/authored_filename.zarr".into()),
            temp_dir: Some("/opt/fullmag/script-output/.fullmag-tmp".into()),
            ..Default::default()
        };
        let binding = serde_json::json!({
            "source_dir": "/opt/fullmag/script-output",
            "output_storage": serde_json::to_value(output_storage).unwrap(),
        });
        let mut inputs = vec![
            fullmag_application::StudyStepExecutionInput {
                step_id: "step-a".into(),
                problem: fullmag_ir::ProblemIR::bootstrap_example(),
                layers: Vec::new(),
            },
            fullmag_application::StudyStepExecutionInput {
                step_id: "step-b".into(),
                problem: fullmag_ir::ProblemIR::bootstrap_example(),
                layers: Vec::new(),
            },
        ];
        inputs[0].problem.problem_meta.runtime_metadata.insert(
            "model_builder".into(),
            serde_json::json!({"problem": {"runtime": {}}}),
        );

        apply_resolved_docker_output_storage_binding(
            inputs.iter_mut().map(|input| &mut input.problem),
            &binding,
            Path::new("/opt/fullmag/source/examples/authored_filename.py"),
        )
        .expect("resolved Docker output policy should bind to every study step");

        for input in &inputs {
            let metadata = &input.problem.problem_meta.runtime_metadata;
            assert_eq!(
                metadata["output_storage"]["output_dir"],
                "/opt/fullmag/script-output/authored_filename.zarr"
            );
            assert_eq!(
                metadata["output_storage"]["temp_dir"],
                "/opt/fullmag/script-output/.fullmag-tmp"
            );
            assert_eq!(
                metadata["output_storage_source_dir"],
                "/opt/fullmag/script-output"
            );
            assert_eq!(metadata["output_storage_source_stem"], "authored_filename");
        }
        assert_eq!(
            inputs[0].problem.problem_meta.runtime_metadata["model_builder"]["problem"]
                ["runtime"]["output_storage"]["output_dir"],
            "/opt/fullmag/script-output/authored_filename.zarr"
        );
    }

    #[test]
    fn accepted_gpu_scope_allows_only_explicit_fem_projected_gradient_bb() {
        use fullmag_ir::{BackendTarget, RelaxationAlgorithmIR};

        assert!(bounded_gpu_relaxation_algorithm(
            BackendTarget::Fem,
            RelaxationAlgorithmIR::ProjectedGradientBb
        ));
        assert!(!bounded_gpu_relaxation_algorithm(
            BackendTarget::Fdm,
            RelaxationAlgorithmIR::ProjectedGradientBb
        ));
        assert!(!bounded_gpu_relaxation_algorithm(
            BackendTarget::Fem,
            RelaxationAlgorithmIR::NonlinearCg
        ));
        assert!(!bounded_gpu_relaxation_algorithm(
            BackendTarget::Fem,
            RelaxationAlgorithmIR::TangentPlaneImplicit
        ));
    }

    fn accepted_multilayer_bb_fixture() -> (fullmag_ir::ProblemIR, fullmag_ir::ExecutionPlanIR) {
        use fullmag_ir::*;
        let mut problem = ProblemIR::bootstrap_example();
        problem.backend_policy.requested_backend = BackendTarget::Fdm;
        problem.backend_policy.execution_precision = ExecutionPrecision::Double;
        problem.validation_profile.execution_mode = ExecutionMode::Strict;
        let mut plan = fullmag_plan::plan(&problem).expect("bootstrap FDM plan");
        let stop: RelaxStopIR = serde_json::from_value(serde_json::json!({"max_steps": 10})).unwrap();
        problem.study = StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb, dynamics: None,
            stop: stop.clone(), sampling: SamplingIR { outputs: vec![], table_autosave: None, stage_autosave: None },
            mechanics: None,
        };
        problem.problem_meta.runtime_metadata.insert("runtime_selection".into(), serde_json::json!({"device": "gpu"}));
        plan.common.requested_backend = BackendTarget::Fdm;
        plan.common.resolved_backend = BackendTarget::Fdm;
        plan.common.execution_mode = ExecutionMode::Strict;
        let layer = FdmLayerPlanIR {
            rotated_interfacial_dmi: None, magnet_name: "magnet".into(), layer_id: "layer:magnet".into(),
            object_id: "magnet".into(), native_grid: [2, 2, 1], native_cell_size: [1e-9; 3],
            native_origin: [0.0; 3], native_active_mask: None, native_region_mask: None, native_region_legend: None,
            initial_magnetization: vec![[1.0, 0.0, 0.0]; 4], material: FdmMaterialIR::default(),
            convolution_grid: [2, 2, 1], convolution_cell_size: [1e-9; 3], convolution_origin: [0.0; 3],
            transfer_kind: "identity".into(),
        };
        plan.backend_plan = BackendPlanIR::FdmMultilayer(FdmMultilayerPlanIR {
            mode: "three_d".into(), common_cells: [2, 2, 1], requested_common_cell_size: None,
            grid_certificate: None, layers: vec![layer], frozen_spins: None,
            enable_exchange: true, enable_demag: true, fft: None, external_field: None,
            interfacial_dmi: None, dmi_interface_normal: None, rotated_interfacial_dmi: None, bulk_dmi: None,
            gyromagnetic_ratio: 2.211e5, precision: ExecutionPrecision::Double,
            precision_policy: FdmPrecisionPolicyIR::default(), exchange_bc: ExchangeBoundaryCondition::Neumann,
            periodicity: None, resolved_periodic_images: None, integrator: IntegratorChoice::Rk23,
            fixed_timestep: None, field_refresh: None,
            relaxation: Some(RelaxationControlIR { algorithm: RelaxationAlgorithmIR::ProjectedGradientBb, stop }),
            interlayer_couplings: Vec::new(),
            exchange_bias_interfaces: Vec::new(),
            interfacial_anisotropies: Vec::new(),
            mtj_transport: None,
            mtj_circuit: None,
            tier2_spin_transport: None,
            planner_summary: FdmMultilayerSummaryIR {
                requested_strategy: "multilayer_convolution".into(), selected_strategy: "multilayer_convolution".into(),
                requested_mode: "three_d".into(), resolved_mode: "three_d".into(), eligibility: "eligible".into(),
                estimated_pair_kernels: 1, estimated_unique_kernels: 1, estimated_kernel_bytes: 0, warnings: vec![],
            },
            elastodynamics: None,
            voronoi_realizations: Vec::new(),
            temperature: None,
            thermal_seed_config: None,
        });
        (problem, plan)
    }

    #[test]
    fn accepted_fdm_bb_requires_qualified_lowered_native_gpu_multilayer() {
        let (problem, plan) = accepted_multilayer_bb_fixture();
        assert!(explicit_fdm_projected_bb(&problem));
        assert!(bounded_fdm_gpu_bb_plan(&problem, &plan));
        for device in ["gpu", "cuda", "cuda:0"] {
            let mut problem = problem.clone();
            problem.problem_meta.runtime_metadata.insert("runtime_selection".into(), serde_json::json!({"device": device}));
            assert!(bounded_fdm_gpu_bb_plan(&problem, &plan));
        }
        let mut single_grid = plan.clone();
        single_grid.backend_plan = fullmag_plan::plan(&fullmag_ir::ProblemIR::bootstrap_example()).unwrap().backend_plan;
        assert!(!bounded_fdm_gpu_bb_plan(&problem, &single_grid));
        for case in 0..3 {
            let mut invalid = plan.clone();
            let fullmag_ir::BackendPlanIR::FdmMultilayer(multilayer) = &mut invalid.backend_plan else { unreachable!() };
            match case {
                0 => multilayer.relaxation.as_mut().unwrap().algorithm = fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
                1 => multilayer.precision = fullmag_ir::ExecutionPrecision::Single,
                _ => multilayer.layers[0].native_cell_size[0] *= 0.5,
            }
            assert!(!bounded_fdm_gpu_bb_plan(&problem, &invalid), "case {case}");
        }
    }

    #[test]
    fn accepted_fdm_bb_rejects_automatic_cpu_backend_and_non_bb_intent() {
        let (problem, plan) = accepted_multilayer_bb_fixture();
        for device in ["auto", "cpu", "cuda:", "cuda:invalid"] {
            let mut invalid = problem.clone();
            invalid.problem_meta.runtime_metadata.insert("runtime_selection".into(), serde_json::json!({"device": device}));
            assert!(!bounded_fdm_gpu_bb_plan(&invalid, &plan));
        }
        let mut missing = problem.clone(); missing.problem_meta.runtime_metadata.remove("runtime_selection");
        assert!(!bounded_fdm_gpu_bb_plan(&missing, &plan));
        for backend in [fullmag_ir::BackendTarget::Auto, fullmag_ir::BackendTarget::Fem] {
            let mut invalid = problem.clone(); invalid.backend_policy.requested_backend = backend;
            assert!(!explicit_fdm_projected_bb(&invalid));
            assert!(!bounded_fdm_gpu_bb_plan(&invalid, &plan));
            let mut invalid_plan = plan.clone(); invalid_plan.common.resolved_backend = backend;
            assert!(!bounded_fdm_gpu_bb_plan(&problem, &invalid_plan));
        }
        let mut invalid = problem.clone();
        if let fullmag_ir::StudyIR::Relaxation { algorithm, .. } = &mut invalid.study {
            *algorithm = fullmag_ir::RelaxationAlgorithmIR::NonlinearCg;
        }
        assert!(!explicit_fdm_projected_bb(&invalid));
        assert!(!bounded_fdm_gpu_bb_plan(&invalid, &plan));
    }

    fn queued_task(task_id: &str) -> fullmag_session::FmsTaskCatalogEntry {
        fullmag_session::FmsTaskCatalogEntry {
            task_id: task_id.into(),
            input_fingerprint: "a".repeat(64),
            lifecycle: fullmag_session::FmsTaskLifecycle::Queued,
            readiness: fullmag_session::FmsTaskReadiness::Ready,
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
    fn accepted_start_release_binding_is_portable_scoped_and_gate_usable() {
        let run_id = "run-held-portable";
        let public_request_ids = ["run:gpu", "CON", "request.", "request.with.dots"];
        assert!(fullmag_session::repository_path::validate_store_id("run:gpu").is_err());
        assert!(fullmag_session::repository_path::validate_store_id("CON").is_err());
        assert!(fullmag_session::repository_path::validate_store_id("request.").is_err());
        assert!(fullmag_session::repository_path::validate_store_id("request.with.dots").is_ok());
        let bindings = public_request_ids
            .iter()
            .map(|public_request_id| {
                let binding = super::accepted_start_release_request_id(run_id, public_request_id);
                fullmag_session::repository_path::validate_store_id(&binding)
                    .expect("private gate binding must be a portable store id");
                assert_ne!(binding, *public_request_id);
                binding
            })
            .collect::<Vec<_>>();
        assert_ne!(bindings[0], bindings[1]);
        assert_ne!(bindings[1], bindings[2]);
        assert_ne!(bindings[2], bindings[3]);
        assert_eq!(
            bindings[0],
            super::accepted_start_release_request_id(run_id, public_request_ids[0])
        );
        assert_ne!(
            bindings[0],
            super::accepted_start_release_request_id("run-other", public_request_ids[0])
        );

        let directory = tempfile::tempdir().expect("temporary accepted store");
        let store = fullmag_session::SessionStore::open(directory.path()).expect("accepted store");
        let intent = fullmag_session::FmsRunIntent::new(
            run_id,
            "intent-held-portable",
            serde_json::json!({
                "run_id": run_id,
                "parameters": {
                    (fullmag_session::ACCEPTED_RUN_START_POLICY_KEY): {
                        "schema_version": "accepted_run_start_policy.v1",
                        "mode": "manual"
                    }
                }
            }),
        );
        store.commit_run_intent(&intent).expect("accepted intent");
        assert!(!store
            .accepted_run_start_permitted(run_id)
            .expect("held gate read"));
        let release = store
            .release_accepted_run_start(run_id, &intent.payload_sha256, &bindings[0])
            .expect("portable binding releases the accepted gate");
        assert_eq!(release.request_id, bindings[0]);
        let replay = store
            .release_accepted_run_start(run_id, &intent.payload_sha256, &bindings[2])
            .expect("replayed portable binding");
        assert_eq!(replay, release);
        assert!(store
            .accepted_run_start_permitted(run_id)
            .expect("gate read"));
    }

    #[test]
    fn accepted_start_release_retries_real_native_writer_contention() {
        let directory = tempfile::tempdir().expect("temporary accepted store");
        let store_root = directory.path().join("store");
        let store = fullmag_session::SessionStore::open(&store_root).expect("accepted store");
        let run_id = "run-held-retry";
        let intent = fullmag_session::FmsRunIntent::new(
            run_id,
            "intent-held-retry",
            serde_json::json!({
                "run_id": run_id,
                "parameters": {
                    (fullmag_session::ACCEPTED_RUN_START_POLICY_KEY): {
                        "schema_version": "accepted_run_start_policy.v1",
                        "mode": "manual"
                    }
                }
            }),
        );
        store.commit_run_intent(&intent).expect("accepted intent");

        // Separate SessionStore handles do not share the in-process Writer;
        // this therefore exercises the same native WRITER.lock conflict that
        // the API sees when a runtime-control process is publishing.
        let holder_store = fullmag_session::SessionStore::open_existing(&store_root)
            .expect("holder store");
        let probe_store = fullmag_session::SessionStore::open_existing(&store_root)
            .expect("probe store");
        let mut held = Some(holder_store.write_transaction().expect("held writer"));
        let mut first_attempt = true;
        let release = super::retry_accepted_start_writer_operation(|| {
            let result = probe_store.release_accepted_run_start(
                run_id,
                &intent.payload_sha256,
                "compute-retry",
            );
            if first_attempt {
                first_attempt = false;
                let native_busy = result.as_ref().err().is_some_and(|error| {
                    error
                        .chain()
                        .any(|cause| cause.is::<fullmag_session::StoreWriterBusy>())
                });
                assert!(native_busy, "first release must observe native writer contention");
                drop(held.take());
            }
            result
        })
        .expect("bounded retry must release the accepted gate after the writer drops");

        assert!(!first_attempt, "the test must exercise the initial busy attempt");
        assert_eq!(release.run_id, run_id);
        assert!(probe_store
            .accepted_run_start_permitted(run_id)
            .expect("released gate read"));
    }

    #[test]
    fn accepted_recovery_preserves_identity_and_bounds_detail() {
        let original = "x".repeat(MAX_RECOVERY_ERROR_CHARS + 32);
        let bounded = bounded_recovery_error(original);
        assert_eq!(bounded.chars().count(), MAX_RECOVERY_ERROR_CHARS + 3);
        assert!(bounded.ends_with("..."));

        let accepted = AcceptedLiveStudyExecution {
            run_id: "run-accepted-recovery".to_string(),
            step_ids: vec!["step-0".to_string(), "step-1".to_string()],
            preparation_error: Some(AcceptedLiveStudyPreparationError {
                code: "accepted_run_catalog_failed".to_string(),
                message: bounded,
            }),
        };
        assert_eq!(accepted.run_id, "run-accepted-recovery");
        assert_eq!(accepted.step_ids, ["step-0", "step-1"]);
        assert_eq!(
            accepted.preparation_error.as_ref().map(|error| error.code.as_str()),
            Some("accepted_run_catalog_failed")
        );
    }

    #[test]
    fn held_compute_gate_requires_current_run_bound_ready_frontier() {
        let preparation: crate::types::SimulationPreparationSnapshot =
            serde_json::from_value(serde_json::json!({
                "preparation_id": "prep-1",
                "revision": 1,
                "status": "ready",
                "active_stage_id": null,
                "started_at_unix_ms": 1,
                "completed_at_unix_ms": 2,
                "stages": [{
                    "id": "startup",
                    "label": "Prepare model and mesh",
                    "detail": "accepted task preparation receipt committed",
                    "status": "completed",
                    "started_at_unix_ms": 1,
                    "completed_at_unix_ms": 2,
                    "duration_ms": 1,
                    "clock_adjustment": null,
                    "progress_percent": 100,
                    "progress_label": "ready"
                }],
                "log_tail": [],
                "failure": null
            }))
            .expect("preparation fixture");
        let workspace = serde_json::json!({
            "status": "completed",
            "accepted_run_id": "run-1",
            "accepted_step_id": "step-1",
            "preparation_id": "prep-1",
            "plan_fingerprint": format!("sha256:{}", "a".repeat(64))
        });
        assert!(accepted_frontier_preparation_is_ready(
            Some(&preparation),
            Some(&workspace),
            "run-1"
        ));

        let mut wrong_run = workspace.clone();
        wrong_run["accepted_run_id"] = serde_json::json!("run-2");
        assert!(!accepted_frontier_preparation_is_ready(
            Some(&preparation),
            Some(&wrong_run),
            "run-1"
        ));

        let mut pending = preparation.clone();
        pending.status = "running".into();
        assert!(!accepted_frontier_preparation_is_ready(
            Some(&pending),
            Some(&workspace),
            "run-1"
        ));

        let mut mismatched_preparation = workspace.clone();
        mismatched_preparation["preparation_id"] = serde_json::json!("prep-other");
        assert!(!accepted_frontier_preparation_is_ready(
            Some(&preparation),
            Some(&mismatched_preparation),
            "run-1"
        ));

        let mut invalid_fingerprint = workspace;
        invalid_fingerprint["plan_fingerprint"] = serde_json::json!("a".repeat(64));
        assert!(!accepted_frontier_preparation_is_ready(
            Some(&preparation),
            Some(&invalid_fingerprint),
            "run-1"
        ));
    }

    #[test]
    fn authored_profile_requires_exact_published_content_not_only_reference() {
        use fullmag_session::execution_profiles::{ExecutionProfileCatalog, ExecutionProfileCatalogEntry};
        let profile = fullmag_application::legacy_live_execution_profile();
        let entry = ExecutionProfileCatalogEntry {
            profile_sha256: profile.canonical_sha256().unwrap(),
            profile: profile.clone(),
            client_intent_id: "publish-profile".into(),
            published_at: "2026-10-15T00:00:00Z".into(),
            revision: 1,
        };
        let catalog = ExecutionProfileCatalog {
            revision: 1,
            entries: vec![entry.clone()],
            ..ExecutionProfileCatalog::default()
        };
        assert_eq!(super::exact_catalog_profile(&catalog, &profile).unwrap(), entry);
        let mut changed = profile;
        changed.description = "different authored profile at the same version".into();
        let error = super::exact_catalog_profile(&catalog, &changed).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("execution_profile_hash_conflict"));
    }

    #[test]
    fn stop_advances_catalog_revision_between_two_queued_study_stages() {
        let directory = tempfile::tempdir().expect("temporary accepted store");
        let store = fullmag_session::SessionStore::open(directory.path().join("store"))
            .expect("accepted store");
        let run_id = "run-stop-two-stages";
        store
            .commit_run_catalog(&fullmag_session::FmsRunCatalog {
                schema_version: fullmag_session::FMS_RUN_CATALOG_SCHEMA.into(),
                run_id: run_id.into(),
                revision: 1,
                updated_at: chrono::Utc::now(),
                tasks: vec![queued_task("task-stop-first"), queued_task("task-stop-second")],
            })
            .expect("two-stage catalog");

        let affected = request_accepted_stop_for_catalog(
            &store,
            run_id,
            "command-stop-two-stages",
            "operator requested cancellation",
            store
                .read_run_catalog(run_id)
                .expect("catalog read")
                .expect("catalog exists"),
        )
        .expect("stop should record both immutable intents");

        assert_eq!(
            affected,
            vec!["task-stop-first".to_string(), "task-stop-second".to_string()]
        );
        assert_eq!(
            store
                .read_task_cancellation_intent(run_id, "task-stop-first")
                .expect("first intent read")
                .expect("first intent")
                .expected_catalog_revision,
            1
        );
        assert_eq!(
            store
                .read_task_cancellation_intent(run_id, "task-stop-second")
                .expect("second intent read")
                .expect("second intent")
                .expected_catalog_revision,
            2
        );
        assert_eq!(
            store
                .read_run_catalog(run_id)
                .expect("catalog reread")
                .expect("catalog exists")
                .revision,
            3
        );

        let replayed = request_accepted_stop_for_catalog(
            &store,
            run_id,
            "command-stop-two-stages",
            "operator requested cancellation",
            store
                .read_run_catalog(run_id)
                .expect("catalog replay read")
                .expect("catalog exists for replay"),
        )
        .expect("same Stop must replay immutable intents");
        assert_eq!(replayed, affected);
        assert_eq!(
            store
                .read_run_catalog(run_id)
                .expect("catalog replay reread")
                .expect("catalog exists after replay")
                .revision,
            3
        );
    }
}

/// Compare the existing canonical public export projection. Scene revision,
/// editor state and Results authoring remain protected by the full scene fence;
/// they are not regenerated physical script semantics.
fn validate_generated_scene_round_trip(
    authored: &fullmag_authoring::SceneDocument,
    captured: &fullmag_authoring::SceneDocument,
) -> Result<(), ApiError> {
    let mut authored = authored.clone();
    let mut captured = captured.clone();
    fullmag_authoring::normalize_scene_document_magnetization_assets(&mut authored);
    fullmag_authoring::normalize_scene_document_magnetization_assets(&mut captured);
    let project = |scene: &fullmag_authoring::SceneDocument| {
        fullmag_authoring::scene_document_to_script_builder_overrides(scene)
            .map_err(|error| ApiError::unprocessable_with_code(
                "accepted_ui_scene_projection_invalid", error.message,
            ))
    };
    if !script_projection_values_equal(&project(&authored)?, &project(&captured)?) {
        return Err(ApiError::conflict_with_code(
            "accepted_ui_scene_round_trip_changed",
            "canonical Python capture does not reproduce the UI scene export projection",
        ));
    }
    Ok(())
}


/// Compare JSON script semantics without conflating a number's value with its
/// integer/float spelling. Source and artifact byte hashes remain exact.
fn script_projection_values_equal(left: &serde_json::Value, right: &serde_json::Value) -> bool {
    use serde_json::Value;
    match (left, right) {
        (Value::Number(left), Value::Number(right)) => {
            if left == right {
                return true;
            }
            let (integer, floating) = if left.is_f64() && !right.is_f64() {
                (right, left)
            } else if right.is_f64() && !left.is_f64() {
                (left, right)
            } else {
                return false;
            };
            let integer = integer.as_i64().map(i128::from)
                .or_else(|| integer.as_u64().map(i128::from));
            let Some(integer) = integer else { return false; };
            let Some(floating) = floating.as_f64() else { return false; };
            // The exclusive upper bound is 2^64, not a saturating u64 cast.
            // Compare the exact integer represented by the float; converting
            // both operands to f64 would merge distinct integers above 2^53.
            floating.fract() == 0.0
                && (i64::MIN as f64..u64::MAX as f64).contains(&floating)
                && floating as i128 == integer
        }
        (Value::Array(left), Value::Array(right)) => left.len() == right.len()
            && left.iter().zip(right).all(|(left, right)| script_projection_values_equal(left, right)),
        (Value::Object(left), Value::Object(right)) => left.len() == right.len()
            && left.iter().all(|(key, value)| right.get(key)
                .is_some_and(|other| script_projection_values_equal(value, other))),
        _ => left == right,
    }
}

#[cfg(test)]
mod script_projection_comparison_tests {
    use super::script_projection_values_equal;
    use serde_json::{json, Value};

    #[test]
    fn browser_integer_spelling_preserves_nested_python_geometry_values() {
        let browser = json!({"geometry_params": {"conductivity_s_per_m": 58000000,
            "stations": [{"s": 0}, {"s": 1}], "transform": [[1, 0], [0, 1]]}});
        let python = json!({"geometry_params": {"conductivity_s_per_m": 58000000.0,
            "stations": [{"s": 0.0}, {"s": 1.0}], "transform": [[1.0, 0.0], [0.0, 1.0]]}});
        assert_ne!(browser, python);
        assert!(script_projection_values_equal(&browser, &python));
        assert!(script_projection_values_equal(&python, &browser));
    }

    #[test]
    fn changed_values_types_structure_and_array_order_remain_rejected() {
        for (left, right) in [
            (json!(58000000), json!(58000001.0)),
            (json!(0), json!(0.25)),
            (json!(1), json!(true)),
            (json!(1), json!("1")),
            (json!({"a": null}), json!({})),
            (json!([0, 1]), json!([1.0, 0.0])),
            (json!([0]), json!([0.0, 0.0])),
        ] {
            assert!(!script_projection_values_equal(&left, &right));
            assert!(!script_projection_values_equal(&right, &left));
        }
    }

    #[test]
    fn integer_float_comparison_is_lossless_at_f64_and_integer_boundaries() {
        for (integer, floating, equal) in [
            (json!(9007199254740992u64), json!(9007199254740992.0), true),
            (json!(9007199254740993u64), json!(9007199254740992.0), false),
            (json!(i64::MIN), json!(-9223372036854775808.0), true),
            (json!(i64::MAX), json!(9223372036854775808.0), false),
            (json!(u64::MAX), json!(18446744073709551616.0), false),
            (json!(u64::MAX - 2047), json!(18446744073709549568.0), true),
            (json!(0), json!(-0.0), true),
        ] {
            assert_eq!(script_projection_values_equal(&integer, &floating), equal);
            assert_eq!(script_projection_values_equal(&floating, &integer), equal);
        }
        let small: Value = serde_json::from_str("1e-300").unwrap();
        assert!(!script_projection_values_equal(&json!(0), &small));
    }
}

fn has_sequential_physical_pipeline(scene: &fullmag_authoring::SceneDocument) -> bool {
    fn physical_count(nodes: &[fullmag_authoring::StudyPipelineNode]) -> usize {
        nodes.iter().map(|node| match node {
            fullmag_authoring::StudyPipelineNode::Primitive(node) if node.enabled
                && matches!(node.stage_kind, fullmag_authoring::StudyPrimitiveStageKind::Run
                    | fullmag_authoring::StudyPrimitiveStageKind::Relax
                    | fullmag_authoring::StudyPrimitiveStageKind::Hysteresis) => 1,
            fullmag_authoring::StudyPipelineNode::Group(node) if node.enabled => physical_count(&node.children),
            _ => 0,
        }).fold(0, |count, next| (count + next).min(2))
    }
    scene.study.study_pipeline.as_ref().is_some_and(|pipeline| physical_count(&pipeline.nodes) >= 2)
}

#[cfg(test)]
#[test]
fn sequential_physical_pipeline_counts_only_enabled_physical_steps() {
    let mut scene = fullmag_authoring::SceneDocument::default();
    let run = serde_json::json!({"node_kind":"primitive","id":"first","label":"First","stage_kind":"run","payload":{"until_seconds":1e-12}});
    let mut second = run.clone(); second["id"] = serde_json::json!("second");
    for (nodes, expected) in [
        (vec![run.clone()], false),
        (vec![run.clone(), second.clone()], true),
        (vec![run.clone(), {let mut disabled=second.clone();disabled["enabled"]=serde_json::json!(false);disabled}], false),
        (vec![run.clone(), serde_json::json!({"node_kind":"group","id":"group","label":"Group","enabled":false,"children":[second.clone()]})], false),
        (vec![run, serde_json::json!({"node_kind":"group","id":"group","label":"Group","children":[second]})], true),
    ] {
        scene.study.study_pipeline = Some(serde_json::from_value(serde_json::json!({"version":"study_pipeline.v1","nodes":nodes})).unwrap());
        assert_eq!(has_sequential_physical_pipeline(&scene), expected);
    }
}

/// Route authored Relax→Eigenmodes pipelines through the immutable source
/// capture and typed accepted-pipeline compiler. The durable scene projection
/// can bind magnetic State edges, but only that compiler declares the exact
/// `relax_handoff` Artifact edge required by FemEigen preparation.
fn has_authored_fem_relax_eigen_handoff_pipeline(scene: &fullmag_authoring::SceneDocument) -> bool {
    if !scene.study.requested_backend.eq_ignore_ascii_case("fem") {
        return false;
    }
    fn contains_handoff(
        nodes: &[fullmag_authoring::StudyPipelineNode],
        previous_task: &mut Option<fullmag_authoring::StudyPrimitiveStageKind>,
    ) -> bool {
        use fullmag_authoring::{StudyPipelineNode, StudyPrimitiveStageKind};

        for node in nodes {
            match node {
                StudyPipelineNode::Primitive(node) if node.enabled => {
                    let kind = node.stage_kind;
                    if kind.is_pipeline_input_configuration()
                        || kind == StudyPrimitiveStageKind::SaveState
                    {
                        continue;
                    }
                    if kind == StudyPrimitiveStageKind::Eigenmodes
                        && *previous_task == Some(StudyPrimitiveStageKind::Relax)
                    {
                        return true;
                    }
                    *previous_task = Some(kind);
                }
                StudyPipelineNode::Macro(node) if node.enabled => {
                    // This first-slice application graph is compiled from
                    // authored primitive snapshots; a macro is a task-order
                    // boundary until it has the same typed compilation path.
                    *previous_task = None;
                }
                StudyPipelineNode::Group(node) if node.enabled => {
                    if contains_handoff(&node.children, previous_task) {
                        return true;
                    }
                }
                StudyPipelineNode::Sweep(node) if node.enabled => {
                    *previous_task = None;
                }
                StudyPipelineNode::Primitive(_)
                | StudyPipelineNode::Macro(_)
                | StudyPipelineNode::Group(_)
                | StudyPipelineNode::Sweep(_) => {}
            }
        }
        false
    }

    scene.study.study_pipeline.as_ref().is_some_and(|pipeline| {
        let mut previous_task = None;
        contains_handoff(&pipeline.nodes, &mut previous_task)
    })
}

#[cfg(test)]
#[test]
fn fem_relax_eigen_pipeline_uses_authored_enabled_task_order_for_source_capture() {
    let mut scene = fullmag_authoring::SceneDocument::default();
    scene.study.requested_backend = "fem".into();
    let relax = serde_json::json!({
        "node_kind": "primitive", "id": "relax", "label": "Relax",
        "stage_kind": "relax", "payload": {"max_steps": 4}
    });
    let eigen = serde_json::json!({
        "node_kind": "primitive", "id": "eigen", "label": "Floquet modes",
        "stage_kind": "eigenmodes", "payload": {"eigen_calculation_mode": "dispersion_modal"}
    });
    let config = serde_json::json!({
        "node_kind": "primitive", "id": "table", "label": "Table",
        "stage_kind": "table_autosave", "payload": {}
    });
    let run = serde_json::json!({
        "node_kind": "primitive", "id": "run", "label": "Run",
        "stage_kind": "run", "payload": {"until_seconds": 1e-12}
    });
    let cases = [
        (vec![relax.clone(), eigen.clone()], true),
        (vec![relax.clone(), config, eigen.clone()], true),
        (vec![eigen.clone(), relax.clone()], false),
        (vec![run, eigen.clone()], false),
        (
            vec![
                {
                    let mut disabled = relax.clone();
                    disabled["enabled"] = serde_json::json!(false);
                    disabled
                },
                eigen.clone(),
            ],
            false,
        ),
        (
            vec![
                relax.clone(),
                serde_json::json!({
                    "node_kind": "primitive", "id": "export", "label": "Export",
                    "stage_kind": "export", "payload": {}
                }),
                eigen.clone(),
            ],
            false,
        ),
        (
            vec![
                relax.clone(),
                serde_json::json!({
                    "node_kind": "sweep",
                    "id": "mid_sweep",
                    "label": "Mid Sweep",
                    "enabled": true,
                    "axes": [{
                        "name": "B_x",
                        "target_path": "interactions.zeeman.field_a_per_m[0]",
                        "generator": {"kind": "linspace", "start_si": 0.0, "stop_si": 100.0, "count": 2},
                        "si_unit": "A/m",
                        "values_si": [0.0, 100.0]
                    }],
                    "state_policy": {"kind": "independent"},
                    "children": [relax.clone()]
                }),
                eigen.clone(),
            ],
            false,
        ),
        (
            vec![
                relax.clone(),
                serde_json::json!({
                    "node_kind": "sweep",
                    "id": "disabled_mid_sweep",
                    "label": "Disabled Mid Sweep",
                    "enabled": false,
                    "axes": [{
                        "name": "B_x",
                        "target_path": "interactions.zeeman.field_a_per_m[0]",
                        "generator": {"kind": "linspace", "start_si": 0.0, "stop_si": 100.0, "count": 2},
                        "si_unit": "A/m",
                        "values_si": [0.0, 100.0]
                    }],
                    "state_policy": {"kind": "independent"},
                    "children": [relax.clone()]
                }),
                eigen.clone(),
            ],
            true,
        ),
    ];

    for (nodes, expected) in cases {
        scene.study.study_pipeline = Some(
            serde_json::from_value(serde_json::json!({
                "version": "study_pipeline.v1", "nodes": nodes
            }))
            .unwrap(),
        );
        assert_eq!(
            has_authored_fem_relax_eigen_handoff_pipeline(&scene),
            expected
        );
    }

    scene.study.requested_backend = "fdm".into();
    scene.study.study_pipeline = Some(
        serde_json::from_value(serde_json::json!({
            "version": "study_pipeline.v1", "nodes": [relax, eigen]
        }))
        .unwrap(),
    );
    assert!(!has_authored_fem_relax_eigen_handoff_pipeline(&scene));
}

fn has_closed_loop_inspection_pipeline(scene: &fullmag_authoring::SceneDocument) -> bool {
    fn enabled_closed_antenna(scene: &fullmag_authoring::SceneDocument,
        nodes: &[fullmag_authoring::StudyPipelineNode]) -> bool {
        nodes.iter().any(|node| match node {
            fullmag_authoring::StudyPipelineNode::Primitive(node) if node.enabled
                && node.stage_kind == fullmag_authoring::StudyPrimitiveStageKind::AntennaFieldSolve => {
                node.payload.get("stage_id").and_then(serde_json::Value::as_str).is_some_and(|id|
                    scene.antenna_field_solve_stages.iter().find(|stage| stage.id == id).is_some_and(|stage|
                        scene.current_transports.iter().any(|module| module.known().is_some_and(|module|
                            module.name == stage.current_transport_id
                                && matches!(&module.structured_current_closure,
                                    Some(fullmag_authoring::SceneStructuredCurrentClosure::ClosedGeometry { schema_version, .. })
                                        if schema_version == "structured_current_closure.v2")))))
            }
            fullmag_authoring::StudyPipelineNode::Group(node) => node.enabled && enabled_closed_antenna(scene, &node.children),
            _ => false,
        })
    }
    scene.study.study_pipeline.as_ref().is_some_and(|pipeline| enabled_closed_antenna(scene, &pipeline.nodes))
}

async fn next_solver_profile_admission_config(state: &Arc<crate::types::AppState>,
    context: &crate::types::CurrentLiveRequestContext,
) -> Result<Option<serde_json::Value>, crate::error::ApiError> {
    let fallback_config = {
        let guard = state.current_live_state.read().await;
        let snapshot = guard.as_ref().ok_or_else(|| crate::error::ApiError::not_found("no current workspace"))?;
        crate::ensure_current_live_request_context(snapshot, context,
            state.current_live_session_epoch.load(std::sync::atomic::Ordering::Acquire))?;
        snapshot.solver_profile.config.clone()
    };
    // The journal is recovered only for this exact session identity. Read its
    // last completed configuration so a crash after the durable ACK cannot
    // silently lose the requested next-admission diagnostics.
    let configured = {
        let ledger = state.current_command_ledger.lock().await;
        ledger.iter().rev().find(|record| record.command.kind == "set_solver_profile"
            && record.status == crate::types::CommandLifecycleState::Completed)
            .and_then(|record| record.command.profile.clone())
    };
    // No live-state lock is held while awaiting the ledger. Refuse a session
    // replacement that happened while waiting rather than borrowing its config.
    crate::validate_current_live_request_context(state, context).await?;
    let value = if let Some(value) = configured {
        value
    } else {
        if !fallback_config.enabled { return Ok(None); }
        serde_json::to_value(&fallback_config)
            .map_err(|error| crate::error::ApiError::internal(error.to_string()))?
    };
    let configuration: fullmag_runner::SolverProfileConfig = serde_json::from_value(value)
        .map_err(|error| crate::error::ApiError::internal(error.to_string()))?;
    if !configuration.enabled { return Ok(None); }
    let value = crate::accepted_solver_profile::parameter(configuration).map_err(|error| crate::error::ApiError::unprocessable(error.to_string()))?;
    crate::accepted_solver_profile::request_digest(&value)
        .map_err(|error| crate::error::ApiError::unprocessable(error.to_string()))?;
    Ok(Some(value))
}

#[cfg(test)]
mod applied_script_compute {
    use super::*;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    fn published_live_profile(store: &fullmag_session::SessionStore) -> fullmag_ir::ExecutionProfileIR {
        let profile = fullmag_application::legacy_live_execution_profile();
        let catalog = store
            .read_execution_profile_catalog()
            .expect("read profile catalog");
        ensure_migrated_profile_published(store, &catalog, &profile)
            .expect("publish live execution profile")
            .profile
    }

    fn solve_command(command_id: &str, allow_canonical_scene_fallback: bool) -> SessionCommand {
        let mut command: SessionCommand = serde_json::from_value(json!({
            "seq": 1,
            "command_id": command_id,
            "kind": "solve",
            "created_at_unix_ms": 1,
            "target": { "kind": "study" },
            "allow_canonical_scene_fallback": allow_canonical_scene_fallback,
        }))
        .expect("deserialize solve command");
        command.allow_canonical_scene_fallback = allow_canonical_scene_fallback;
        command
    }

    fn live_context(session_id: &str) -> CurrentLiveRequestContext {
        CurrentLiveRequestContext {
            session_id: session_id.to_string(),
            run_id: None,
            session_epoch: 1,
            request_scope_epoch: "api:applied-script-compute".to_string(),
        }
    }

    fn load_committed_intent_and_catalog(
        store: &fullmag_session::SessionStore,
        run_id: &str,
    ) -> (fullmag_session::FmsRunIntent, fullmag_plan::StudyProblemCatalog) {
        let intent = store
            .read_run_intent(run_id)
            .expect("read committed run intent")
            .expect("committed run intent must exist");
        let catalog_ref = intent
            .study_catalog_object_ref
            .as_deref()
            .expect("committed run intent must have study_catalog_object_ref");
        let catalog_bytes = store
            .cas()
            .get(catalog_ref)
            .expect("read study catalog blob")
            .expect("study catalog blob must exist");
        let catalog: fullmag_plan::StudyProblemCatalog =
            serde_json::from_slice(&catalog_bytes).expect("deserialize StudyProblemCatalog");
        (intent, catalog)
    }

    fn build_applied_snapshot(
        repo_root: &Path,
        workspace_root: &Path,
        logical_script_path: &Path,
        source: &str,
        scene_revision: u64,
        profile: fullmag_ir::ExecutionProfileIR,
    ) -> (fullmag_authoring::SceneDocument, crate::types::AppliedScriptSnapshot) {
        let exported = crate::script::export_scene_document_from_source_snapshot(
            repo_root,
            workspace_root,
            logical_script_path,
            source.as_bytes(),
        )
        .expect("export_scene_document_from_source_snapshot should succeed");
        let mut scene = exported.scene_document;
        let runtime_trace = exported.runtime_trace;
        let runtime_dependencies = exported.runtime_dependencies;
        scene.revision = scene_revision;
        scene.study.execution_profile = Some(profile);
        scene.study.execution_layers = vec![fullmag_ir::ExecutionRequestLayerIR {
            origin: fullmag_ir::ExecutionFieldOriginIR {
                kind: fullmag_ir::ExecutionOriginKindIR::Study,
                location: "test.applied_script_compute".to_string(),
            },
            request: fullmag_ir::ExecutionRequestPatchIR {
                backend: fullmag_ir::FieldPatch::Value(fullmag_ir::BackendTarget::Fdm),
                device: fullmag_ir::FieldPatch::Value(fullmag_ir::ExecutionDevice::Cpu),
                precision: fullmag_ir::FieldPatch::Value(fullmag_ir::ExecutionPrecision::Double),
                mode: fullmag_ir::FieldPatch::Value(fullmag_ir::ExecutionMode::Strict),
                resources: fullmag_ir::FieldPatch::Absent,
            },
        }];
        let schema = crate::router_v2::handlers::model::script_authoring::cached_enriched_dsl_schema()
            .expect("cached enriched dsl schema");
        let bindings = fullmag_script_cst::join_provenance_for_file(
            source,
            Some(&logical_script_path.display().to_string()),
            &schema.schema,
            &runtime_trace,
        );
        let dependency_fingerprints =
            crate::router_v2::handlers::model::script_authoring::diff::collect_dependency_fingerprints(
                &scene,
                &runtime_trace,
                &runtime_dependencies,
                logical_script_path,
            );
        let source_sha256 = crate::script::sha256_hex(source.as_bytes());
        let snapshot = crate::types::AppliedScriptSnapshot {
            source: source.to_string(),
            source_sha256,
            disk_sha256_at_apply: None,
            scene_revision,
            bindings,
            runtime_trace,
            unpatched_scene_drift: false,
            dependency_fingerprints,
            generated_canonical: false,
            generated_scene_sha256: None,
        };
        (scene, snapshot)
    }

    #[test]
    fn applied_storage_survives_capture_cleanup_and_preserves_explicit_roots() {
        let root = tempfile::tempdir().unwrap();
        let capture = tempfile::tempdir_in(root.path()).unwrap();
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        let metadata = &mut problem.problem_meta.runtime_metadata;
        metadata.insert("output_storage_source_dir".into(), serde_json::json!(capture.path()));
        metadata.insert("model_builder".into(), serde_json::json!({
            "problem": {"runtime": {"output_storage_source_dir": capture.path()}}
        }));
        super::restore_applied_storage_root(&mut problem, capture.path(), root.path());
        capture.close().unwrap();
        let metadata = &problem.problem_meta.runtime_metadata;
        let source = std::path::Path::new(metadata["output_storage_source_dir"].as_str().unwrap());
        assert_eq!(source, root.path());
        assert!(source.is_dir());
        assert_eq!(metadata["model_builder"]["problem"]["runtime"]["output_storage_source_dir"],
                   metadata["output_storage_source_dir"]);
        let other = tempfile::tempdir().unwrap();
        super::restore_applied_storage_root(&mut problem, other.path(), other.path());
        assert_eq!(problem.problem_meta.runtime_metadata["output_storage_source_dir"],
                   serde_json::json!(root.path()));
    }

    #[test]
    fn for_loop_applied_script_executes_s2_applied_directly_and_preserves_custom_physics() {
        let repo_root = crate::script::repo_root();
        let temp = tempfile::tempdir().expect("create temp workspace");
        let script_dir = temp.path().join("user_scripts");
        let workspace_root = temp.path().join("workspace");
        let store_root = temp.path().join("submit_store");
        std::fs::create_dir_all(&script_dir).unwrap();
        std::fs::create_dir_all(&workspace_root).unwrap();

        let helper_path = script_dir.join("local_params.py");
        let helper_bytes = b"RING_MS = 820e3\nSTEP_MS = 50e3\n";
        std::fs::write(&helper_path, helper_bytes).unwrap();
        let expected_helper_sha = crate::script::sha256_hex(helper_bytes);

        let logical_script_path = script_dir.join("loop_study.py");
        // Write a different stale file on disk to prove Compute runs S2_applied bytes
        // directly and NEVER falls back to reading stale disk bytes!
        std::fs::write(&logical_script_path, "# stale disk copy\n").unwrap();

        let applied_source = r#"import fullmag as fm
from local_params import RING_MS, STEP_MS

study = fm.study("for_loop_s2_applied")
study.engine("fdm")
study.device("cpu", precision="double")
study.cell(10e-9, 10e-9, 5e-9)

for idx in range(2):
    island = study.geometry(
        fm.Box(30e-9, 30e-9, 5e-9).translate((idx * 40e-9, 0.0, 0.0)),
        name=f"island_{idx}",
    )
    island.Ms = RING_MS + idx * STEP_MS
    island.Aex = 13e-12
    island.alpha = 0.01
    island.m = fm.texture.uniform(1, 0, 0)

study.stages.add_relax(max_steps=10, dt=1e-13)
"#;

        let store = open_submit_store(&store_root).expect("open submit store");
        let profile = published_live_profile(&store);
        let (scene, applied) = build_applied_snapshot(
            &repo_root,
            &workspace_root,
            &logical_script_path,
            applied_source,
            1,
            profile,
        );
        assert_eq!(
            applied.dependency_fingerprints.get("local_params.py").map(String::as_str),
            Some(expected_helper_sha.as_str()),
            "dependency_fingerprints must record sibling local_params.py"
        );

        let prepared = prepare_live_accepted(
            &repo_root,
            &workspace_root,
            None,
            &store_root,
            NonZeroUsize::new(64).unwrap(),
            "api:test-s2-loop",
            &live_context("session:s2-loop"),
            &scene,
            Some(logical_script_path.clone()),
            LiveAcceptedSubmission::Command {
                command: solve_command("cmd-s2-loop", false),
                request_idempotency_key: Some("idem-s2-loop".to_string()),
                request_receipt: None,
                previous_run_id: None,
                geometry_reuse: None,
                prepared_capture: None,
            },
            None,
            None,
            None,
            Some(applied.clone()),
            false,
        )
        .expect("direct S2_applied preparation for for-loop script must succeed");

        let accepted = commit_prepared_live_accepted(&prepared)
            .expect("commit direct S2_applied run");
        let (intent, catalog) = load_committed_intent_and_catalog(&store, &accepted.run_id);

        assert_eq!(catalog.entries().len(), 1);
        let problem = catalog.entries()[0].problem();
        assert_eq!(
            problem.problem_meta.source_hash.as_deref(),
            Some(applied.source_sha256.as_str()),
            "ProblemIR source_hash must match S2_applied.source_sha256"
        );
        let ir_prov = &problem.problem_meta.runtime_metadata["accepted_provenance"];
        assert_eq!(ir_prov["execution_source"], "s2_applied");
        assert_eq!(ir_prov["source_hash"], applied.source_sha256);
        assert_eq!(ir_prov["canonical_scene_fallback"], false);
        assert_eq!(
            ir_prov["dependency_fingerprints"]["local_params.py"],
            expected_helper_sha
        );

        let live_ws = &intent.specification["parameters"]["live_workspace"];
        assert_eq!(live_ws["applied_script_source_sha256"], applied.source_sha256);
        assert_eq!(live_ws["accepted_provenance"]["execution_source"], "s2_applied");
        assert_eq!(
            live_ws["accepted_provenance"]["source_hash"],
            applied.source_sha256
        );

        // Critical #1 regression: BOTH `validate_accepted_worker_parameters` AND
        // `validate_inspection_run_parameters` must accept the real committed S2_applied
        // RunSpecification (and reject tampered provenance/sha256)!
        let spec: fullmag_application::RunSpecification =
            serde_json::from_value(intent.specification.clone()).expect("deserialize S2_applied RunSpec");
        let step_id = catalog.entries()[0].step_id();
        crate::accepted_study_worker::validate_accepted_worker_parameters(
            &spec.parameters,
            step_id,
            false,
            false,
        )
        .expect("worker parameter validator must accept S2_applied RunSpecification");
        crate::accepted_study_worker::validate_inspection_run_parameters(&spec, step_id, false)
            .expect("inspection parameter validator must accept S2_applied RunSpecification");

        let mut tampered_sha = spec.clone();
        tampered_sha.parameters["live_workspace"]["applied_script_source_sha256"] =
            json!("0".repeat(64));
        assert!(
            crate::accepted_study_worker::validate_accepted_worker_parameters(
                &tampered_sha.parameters,
                step_id,
                false,
                false,
            )
            .is_err(),
            "mismatched applied_script_source_sha256 vs accepted_provenance.source_hash must fail"
        );
        let mut tampered_identity = spec.clone();
        tampered_identity.parameters["live_workspace"]["accepted_provenance"]["source_hash"] =
            json!("0".repeat(64));
        tampered_identity.parameters["live_workspace"]["applied_script_source_sha256"] =
            json!("0".repeat(64));
        assert!(
            crate::accepted_study_worker::validate_inspection_run_parameters(
                &tampered_identity,
                step_id,
                false,
            )
            .is_err(),
            "inspection validator must reject run_id/study_id digest mismatch when source_hash is altered"
        );

        // Verify both loop-generated islands and distinct Ms values survived into ProblemIR.
        let magnet_names: BTreeSet<&str> = problem
            .magnets
            .iter()
            .map(|magnet| magnet.name.as_str())
            .collect();
        assert!(magnet_names.contains("island_0"), "island_0 missing from ProblemIR: {magnet_names:?}");
        assert!(magnet_names.contains("island_1"), "island_1 missing from ProblemIR: {magnet_names:?}");
        let mut ms_values: Vec<f64> = problem
            .materials
            .iter()
            .map(|material| material.saturation_magnetisation)
            .collect();
        ms_values.sort_by(|a, b| a.total_cmp(b));
        assert!(
            ms_values.iter().any(|ms| (ms - 820e3).abs() < 1e-3),
            "expected Ms=820e3 in ProblemIR materials: {ms_values:?}"
        );
        assert!(
            ms_values.iter().any(|ms| (ms - 870e3).abs() < 1e-3),
            "expected Ms=870e3 in ProblemIR materials: {ms_values:?}"
        );
    }

    #[test]
    fn surgically_patched_ui_to_s2_applied_executes_patched_bytes_directly() {
        let repo_root = crate::script::repo_root();
        let temp = tempfile::tempdir().expect("create temp workspace");
        let script_dir = temp.path().join("scripts");
        let workspace_root = temp.path().join("workspace");
        let store_root = temp.path().join("submit_store");
        std::fs::create_dir_all(&script_dir).unwrap();
        std::fs::create_dir_all(&workspace_root).unwrap();

        let logical_script_path = script_dir.join("patched_study.py");
        let source_v1 = r#"import fullmag as fm

# keep-this-user-comment
study = fm.study("surgical_patch_compute")
study.engine("fdm")
study.device("cpu", precision="double")
study.cell(10e-9, 10e-9, 5e-9)
body = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1, 0, 0)
study.stages.add_relax(max_steps=10, dt=1e-13)
"#;
        std::fs::write(&logical_script_path, source_v1).unwrap();

        let store = open_submit_store(&store_root).expect("open submit store");
        let profile = published_live_profile(&store);
        let (_scene_v1, applied_v1) = build_applied_snapshot(
            &repo_root,
            &workspace_root,
            &logical_script_path,
            source_v1,
            1,
            profile.clone(),
        );

        let schema = crate::router_v2::handlers::model::script_authoring::cached_enriched_dsl_schema()
            .expect("cached enriched dsl schema");
        let patch_op = fullmag_script_cst::ScenePatchOp::UpdateValue {
            scope: "base".to_string(),
            entity_id: Some("body".to_string()),
            field_path: "Ms".to_string(),
            value: json!(925e3),
            const_strategy: fullmag_script_cst::ConstEditStrategy::default(),
            force_override: false,
        };
        let patch = fullmag_script_cst::compute_surgical_patch_with_schema(
            source_v1,
            &[patch_op],
            &applied_v1.bindings,
            fullmag_script_cst::PatchMode::Preview,
            &[],
            &fullmag_script_cst::NoopFragmentProvider,
            &schema.schema,
        );
        assert!(
            patch.unpatchable.is_empty() && !patch.edits.is_empty(),
            "surgical patch for body.Ms must succeed: unpatchable={:?}",
            patch.unpatchable
        );

        let source_v2 = patch.patched_source.unwrap_or_else(|| {
            let mut edits = patch.edits.clone();
            edits.sort_by(|a, b| b.byte_start.cmp(&a.byte_start));
            let mut out = source_v1.to_string();
            for edit in edits {
                out.replace_range(edit.byte_start..edit.byte_end, &edit.replacement);
            }
            out
        });
        assert!(source_v2.contains("# keep-this-user-comment"));
        assert!(source_v2.contains("925"));
        assert_ne!(source_v2, source_v1);

        // Note: disk file still holds source_v1 (800e3), while S2_applied holds patched source_v2 (925e3)!
        let (scene_v2, applied_v2) = build_applied_snapshot(
            &repo_root,
            &workspace_root,
            &logical_script_path,
            &source_v2,
            2,
            profile,
        );
        let prepared = prepare_live_accepted(
            &repo_root,
            &workspace_root,
            None,
            &store_root,
            NonZeroUsize::new(64).unwrap(),
            "api:test-s2-patch",
            &live_context("session:s2-patch"),
            &scene_v2,
            Some(logical_script_path),
            LiveAcceptedSubmission::Command {
                command: solve_command("cmd-s2-patch", false),
                request_idempotency_key: Some("idem-s2-patch".to_string()),
                request_receipt: None,
                previous_run_id: None,
                geometry_reuse: None,
                prepared_capture: None,
            },
            None,
            None,
            None,
            Some(applied_v2.clone()),
            false,
        )
        .expect("Compute on surgically patched IN_SYNC S2_applied must succeed");

        let accepted = commit_prepared_live_accepted(&prepared).expect("commit patched run");
        let (intent, catalog) = load_committed_intent_and_catalog(&store, &accepted.run_id);

        let problem = catalog.entries()[0].problem();
        assert_eq!(
            problem.problem_meta.source_hash.as_deref(),
            Some(applied_v2.source_sha256.as_str())
        );
        assert_eq!(
            problem.problem_meta.runtime_metadata["accepted_provenance"]["execution_source"],
            "s2_applied"
        );
        assert_eq!(
            intent.specification["parameters"]["live_workspace"]["applied_script_source_sha256"],
            applied_v2.source_sha256
        );
        assert!(
            problem
                .materials
                .iter()
                .any(|mat| (mat.saturation_magnetisation - 925e3).abs() < 1e-3),
            "patched Ms=925e3 must be materialized in ProblemIR: {:?}",
            problem
                .materials
                .iter()
                .map(|m| m.saturation_magnetisation)
                .collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn unpatched_scene_drift_rejects_with_409_and_allows_explicit_canonical_scene_fallback_with_provenance() {
        let repo_root = crate::script::repo_root();
        let temp = tempfile::tempdir().expect("create temp workspace");
        let script_dir = temp.path().join("scripts");
        let workspace_root = temp.path().join("workspace");
        let store_root = temp.path().join("submit_store");
        std::fs::create_dir_all(&script_dir).unwrap();
        std::fs::create_dir_all(&workspace_root).unwrap();

        let logical_script_path = script_dir.join("drift_study.py");
        let source_v1 = r#"import fullmag as fm

study = fm.study("drift_guard_study")
study.engine("fdm")
study.device("cpu", precision="double")
study.cell(10e-9, 10e-9, 5e-9)
body = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1, 0, 0)
study.stages.add_relax(max_steps=10, dt=1e-13)
"#;
        std::fs::write(&logical_script_path, source_v1).unwrap();

        let store = open_submit_store(&store_root).expect("open submit store");
        let profile = published_live_profile(&store);
        let (scene_v1, mut applied_drifted) = build_applied_snapshot(
            &repo_root,
            &workspace_root,
            &logical_script_path,
            source_v1,
            1,
            profile,
        );

        // Simulate unpatched UI edit advancing SceneDocument to revision 2 (Ms = 950e3).
        let mut scene_v2_val = serde_json::to_value(&scene_v1).unwrap();
        scene_v2_val["materials"][0]["properties"]["Ms"] = json!(950e3);
        let mut scene_v2: fullmag_authoring::SceneDocument =
            serde_json::from_value(scene_v2_val).unwrap();
        scene_v2.revision = 2;

        // Case 1: unpatched_scene_drift=true fails closed with 409 script_scene_unpatched_conflict.
        applied_drifted.unpatched_scene_drift = true;
        let err = prepare_live_accepted(
            &repo_root,
            &workspace_root,
            None,
            &store_root,
            NonZeroUsize::new(64).unwrap(),
            "api:test-drift",
            &live_context("session:drift"),
            &scene_v2,
            Some(logical_script_path.clone()),
            LiveAcceptedSubmission::Command {
                command: solve_command("cmd-drift-reject", false),
                request_idempotency_key: Some("idem-drift-reject".to_string()),
                request_receipt: None,
                previous_run_id: None,
                geometry_reuse: None,
                prepared_capture: None,
            },
            None,
            None,
            None,
            Some(applied_drifted.clone()),
            false,
        )
        .err()
        .expect("SCENE_AHEAD_UNPATCHED without fallback flag must fail closed");
        assert_eq!(err.status, StatusCode::CONFLICT);
        assert_eq!(err.code.as_deref(), Some("script_scene_unpatched_conflict"));

        // Case 2: pure revision mismatch (applied.scene_revision != scene.revision) also fails closed.
        let mut applied_rev_behind = applied_drifted.clone();
        applied_rev_behind.unpatched_scene_drift = false;
        let rev_err = resolve_applied_script_execution(
            Some(&applied_rev_behind),
            &scene_v2,
            Some(&logical_script_path),
            None,
            &workspace_root,
            false,
        )
        .expect_err("applied.scene_revision != scene.revision must fail closed");
        assert_eq!(rev_err.status, StatusCode::CONFLICT);
        assert_eq!(rev_err.code.as_deref(), Some("script_scene_unpatched_conflict"));

        // Case 2b: untouched Fullmag-generated scratch script (`generated_canonical=true`)
        // never blocks Compute with a spurious 409 — Compute falls through to SceneDocument directly.
        let mut generated_behind = applied_drifted.clone();
        generated_behind.generated_canonical = true;
        let gen_res = resolve_applied_script_execution(
            Some(&generated_behind),
            &scene_v2,
            Some(&logical_script_path),
            None,
            &workspace_root,
            false,
        )
        .expect("untouched generated_canonical script behind scene must not fail with 409");
        assert!(
            matches!(gen_res, AppliedScriptResolution::None),
            "expected AppliedScriptResolution::None for untouched generated_canonical script"
        );

        // Case 3: StructuredCommandRequest wire JSON -> command_from_structured ->
        // submit_live_command_with_transition enforces 409 without flag,
        // and succeeds with explicit canonical SceneDocument fallback + provenance when opted in!
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned test AppState");
            state_mut.repo_root = repo_root.clone();
            state_mut.current_workspace_root = workspace_root.clone();
            state_mut.submit_store_root = Some(store_root.clone());
        }
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active live session");
            snapshot.session.script_path = logical_script_path.display().to_string();
            snapshot.scene_document = Some(scene_v2.clone());
            snapshot.applied_script = Some(applied_drifted.clone());
            snapshot.run = None;
        }
        let ctx = crate::capture_current_live_request_context(&state)
            .await
            .expect("capture live request context");

        let default_req: crate::schemas::commands::StructuredCommandRequest =
            serde_json::from_value(json!({ "kind": "solve" }))
                .expect("deserialize default solve command");
        let default_cmd = crate::router_v2::handlers::simulation::commands::command_from_structured(
            default_req,
            "cmd-http-drift-reject".to_string(),
            1,
        );
        assert!(!default_cmd.allow_canonical_scene_fallback);
        let rejected_err = submit_live_command_with_transition(
            &state,
            &default_cmd,
            &ctx,
            Some("idem-http-drift-reject".to_string()),
            None,
        )
        .await
        .err()
        .expect("submit_live_command_with_transition without fallback flag must fail closed");
        let rejected_resp = rejected_err.into_response();
        assert_eq!(rejected_resp.status(), StatusCode::CONFLICT);
        let rejected_json: Value = serde_json::from_slice(
            &crate::router_v2::tests::body_bytes(rejected_resp).await,
        )
        .unwrap();
        assert_eq!(rejected_json["code"], "script_scene_unpatched_conflict");

        let fallback_req: crate::schemas::commands::StructuredCommandRequest =
            serde_json::from_value(json!({
                "kind": "solve",
                "allow_canonical_scene_fallback": true
            }))
            .expect("deserialize explicit fallback solve command");
        let fallback_cmd =
            crate::router_v2::handlers::simulation::commands::command_from_structured(
                fallback_req,
                "cmd-http-drift-fallback".to_string(),
                2,
            );
        assert!(fallback_cmd.allow_canonical_scene_fallback);
        let (accepted, _admission) = submit_live_command_with_transition(
            &state,
            &fallback_cmd,
            &ctx,
            Some("idem-http-drift-fallback".to_string()),
            None,
        )
        .await
        .expect("explicit allow_canonical_scene_fallback=true must succeed")
        .expect("accepted live execution must be returned");
        let run_id = accepted.run_id.as_str();

        let (intent, catalog) = load_committed_intent_and_catalog(&store, run_id);
        let problem = catalog.entries()[0].problem();
        assert!(
            problem
                .materials
                .iter()
                .any(|mat| (mat.saturation_magnetisation - 950e3).abs() < 1e-3),
            "canonical fallback must compute SceneDocument Ms=950e3"
        );
        let ir_prov = &problem.problem_meta.runtime_metadata["accepted_provenance"];
        assert_eq!(ir_prov["execution_source"], "canonical_scene_fallback");
        assert_eq!(ir_prov["canonical_scene_fallback"], true);
        assert_eq!(
            ir_prov["superseded_applied_source_sha256"],
            applied_drifted.source_sha256
        );
        assert_eq!(ir_prov["superseded_applied_scene_revision"], 1);
        assert_eq!(ir_prov["unpatched_scene_drift"], true);
        assert!(
            ir_prov["fallback_reason"]
                .as_str()
                .is_some_and(|reason| !reason.is_empty())
        );

        let intent_prov =
            &intent.specification["parameters"]["live_workspace"]["accepted_provenance"];
        assert_eq!(intent_prov["execution_source"], "canonical_scene_fallback");
        assert_eq!(intent_prov["canonical_scene_fallback"], true);
        assert_eq!(
            intent_prov["superseded_applied_source_sha256"],
            applied_drifted.source_sha256
        );

        // Critical #1 regression: BOTH worker and inspection validators must accept the real
        // committed `canonical_scene_fallback` RunSpecification!
        let fallback_spec: fullmag_application::RunSpecification =
            serde_json::from_value(intent.specification.clone())
                .expect("deserialize canonical_scene_fallback RunSpec");
        let fallback_step_id = catalog.entries()[0].step_id();
        crate::accepted_study_worker::validate_accepted_worker_parameters(
            &fallback_spec.parameters,
            fallback_step_id,
            false,
            false,
        )
        .expect("worker parameter validator must accept canonical_scene_fallback RunSpec");
        crate::accepted_study_worker::validate_inspection_run_parameters(
            &fallback_spec,
            fallback_step_id,
            false,
        )
        .expect("inspection parameter validator must accept canonical_scene_fallback RunSpec");
    }

    #[tokio::test]
    async fn integration_risk_1_dependency_drift_modified_or_deleted_fails_closed_with_409() {
        let repo_root = crate::script::repo_root();
        let temp = tempfile::tempdir().expect("create temp workspace");
        let script_dir = temp.path().join("scripts");
        let workspace_root = temp.path().join("workspace");
        let store_root = temp.path().join("submit_store");
        std::fs::create_dir_all(&script_dir).unwrap();
        std::fs::create_dir_all(&workspace_root).unwrap();

        let helper_path = script_dir.join("local_params.py");
        std::fs::write(&helper_path, b"RING_MS = 820e3\n").unwrap();

        let logical_script_path = script_dir.join("dep_study.py");
        let source = r#"import fullmag as fm
from local_params import RING_MS

study = fm.study("dependency_drift_guard")
study.engine("fdm")
study.device("cpu", precision="double")
study.cell(10e-9, 10e-9, 5e-9)
body = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="body")
body.Ms = RING_MS
body.Aex = 13e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1, 0, 0)
study.stages.add_relax(max_steps=10, dt=1e-13)
"#;
        std::fs::write(&logical_script_path, source).unwrap();

        let store = open_submit_store(&store_root).expect("open submit store");
        let profile = published_live_profile(&store);
        let (scene, applied) = build_applied_snapshot(
            &repo_root,
            &workspace_root,
            &logical_script_path,
            source,
            1,
            profile,
        );
        assert!(
            applied.dependency_fingerprints.contains_key("local_params.py"),
            "sibling local_params.py must be captured in dependency_fingerprints"
        );

        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        {
            let state_mut = Arc::get_mut(&mut state).expect("uniquely owned test AppState");
            state_mut.repo_root = repo_root.clone();
            state_mut.current_workspace_root = workspace_root.clone();
            state_mut.submit_store_root = Some(store_root.clone());
        }
        {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().expect("active live session");
            snapshot.session.script_path = logical_script_path.display().to_string();
            snapshot.scene_document = Some(scene.clone());
            snapshot.applied_script = Some(applied.clone());
            snapshot.run = None;
        }
        let ctx = crate::capture_current_live_request_context(&state)
            .await
            .expect("capture live request context");

        // Case 1: External dependency modified on disk between /apply and Compute.
        std::fs::write(&helper_path, b"RING_MS = 600e3\n").unwrap();
        let mod_err = prepare_live_accepted(
            &repo_root,
            &workspace_root,
            None,
            &store_root,
            NonZeroUsize::new(64).unwrap(),
            "api:test-dep-mod",
            &live_context("session:dep-mod"),
            &scene,
            Some(logical_script_path.clone()),
            LiveAcceptedSubmission::Command {
                command: solve_command("cmd-dep-mod", false),
                request_idempotency_key: Some("idem-dep-mod".to_string()),
                request_receipt: None,
                previous_run_id: None,
                geometry_reuse: None,
                prepared_capture: None,
            },
            None,
            None,
            None,
            Some(applied.clone()),
            false,
        )
        .err()
        .expect("modified external dependency must fail closed with 409 script_dependency_drift");
        assert_eq!(mod_err.status, StatusCode::CONFLICT);
        assert_eq!(mod_err.code.as_deref(), Some("script_dependency_drift"));

        let mod_req: crate::schemas::commands::StructuredCommandRequest =
            serde_json::from_value(json!({ "kind": "solve" })).unwrap();
        let mod_cmd = crate::router_v2::handlers::simulation::commands::command_from_structured(
            mod_req,
            "cmd-http-dep-mod".to_string(),
            1,
        );
        let http_mod = submit_live_command_with_transition(
            &state,
            &mod_cmd,
            &ctx,
            Some("idem-http-dep-mod".to_string()),
            None,
        )
        .await
        .err()
        .expect("submit_live_command_with_transition must fail closed on modified dependency")
        .into_response();
        assert_eq!(http_mod.status(), StatusCode::CONFLICT);
        let http_mod_json: Value =
            serde_json::from_slice(&crate::router_v2::tests::body_bytes(http_mod).await).unwrap();
        assert_eq!(http_mod_json["code"], "script_dependency_drift");

        // Case 2: External dependency deleted from disk between /apply and Compute.
        std::fs::remove_file(&helper_path).unwrap();
        let del_err = prepare_live_accepted(
            &repo_root,
            &workspace_root,
            None,
            &store_root,
            NonZeroUsize::new(64).unwrap(),
            "api:test-dep-del",
            &live_context("session:dep-del"),
            &scene,
            Some(logical_script_path),
            LiveAcceptedSubmission::Command {
                command: solve_command("cmd-dep-del", false),
                request_idempotency_key: Some("idem-dep-del".to_string()),
                request_receipt: None,
                previous_run_id: None,
                geometry_reuse: None,
                prepared_capture: None,
            },
            None,
            None,
            None,
            Some(applied),
            false,
        )
        .err()
        .expect("deleted external dependency must fail closed with 409 script_dependency_drift");
        assert_eq!(del_err.status, StatusCode::CONFLICT);
        assert_eq!(del_err.code.as_deref(), Some("script_dependency_drift"));

        let del_req: crate::schemas::commands::StructuredCommandRequest =
            serde_json::from_value(json!({ "kind": "solve" })).unwrap();
        let del_cmd = crate::router_v2::handlers::simulation::commands::command_from_structured(
            del_req,
            "cmd-http-dep-del".to_string(),
            2,
        );
        let http_del = submit_live_command_with_transition(
            &state,
            &del_cmd,
            &ctx,
            Some("idem-http-dep-del".to_string()),
            None,
        )
        .await
        .err()
        .expect("submit_live_command_with_transition must fail closed on deleted dependency")
        .into_response();
        assert_eq!(http_del.status(), StatusCode::CONFLICT);
        let http_del_json: Value =
            serde_json::from_slice(&crate::router_v2::tests::body_bytes(http_del).await).unwrap();
        assert_eq!(http_del_json["code"], "script_dependency_drift");
    }

    #[test]
    fn single_capture_multi_stage_compute_runs_python_once_and_tracks_runtime_dependencies() {
        let runtime = crate::build_api_runtime().expect("build production API runtime");
        runtime.block_on(async {
            tokio::task::spawn_blocking(check_single_capture_multi_stage_compute)
                .await
                .expect("run Solve on a production API blocking thread");
        });
    }

    fn check_single_capture_multi_stage_compute() {
        let repo_root = crate::script::repo_root();
        let temp = tempfile::tempdir().expect("create temp workspace");
        let script_dir = temp.path().join("scripts");
        let workspace_root = temp.path().join("workspace");
        let store_root = temp.path().join("submit_store");
        std::fs::create_dir_all(&script_dir).unwrap();
        std::fs::create_dir_all(&workspace_root).unwrap();

        let helper_b = script_dir.join("helper_b.py");
        let helper_a = script_dir.join("helper_a.py");
        let params_json = script_dir.join("params.json");
        let unused_branch = script_dir.join("unused_branch.py");

        std::fs::write(&helper_b, b"BASE_MS = 815e3\n").unwrap();
        std::fs::write(&helper_a, b"from helper_b import BASE_MS\nRESOLVED_MS = BASE_MS\n")
            .unwrap();
        std::fs::write(&params_json, br#"{"alpha": 0.015}"#).unwrap();
        std::fs::write(&unused_branch, b"UNUSED = 1\n").unwrap();

        let logical_script_path = script_dir.join("multi_stage_single_capture.py");
        let source = r#"import json
import os
import fullmag as fm
from helper_a import RESOLVED_MS

if False:
    import unused_branch

with open(os.path.join(os.path.dirname(__file__), "params.json"), "r", encoding="utf-8") as _pf:
    _cfg = json.load(_pf)

study = fm.study("multi_stage_single_capture")
study.engine("fdm")
study.device("cpu", precision="double")
study.cell(10e-9, 10e-9, 5e-9)
body = study.geometry(fm.Box(80e-9, 40e-9, 5e-9), name="body")
body.Ms = RESOLVED_MS
body.Aex = 13e-12
body.alpha = float(_cfg["alpha"])
body.m = fm.texture.uniform(1, 0, 0)
study.solver(dt=1e-13)
study.stages.add_relax(max_steps=5, dt=1e-13)
study.stages.add_run(until=1e-12)
"#
        .to_string();
        std::fs::write(&logical_script_path, &source).unwrap();

        let store = open_submit_store(&store_root).expect("open submit store");
        let profile = published_live_profile(&store);
        let (scene, applied) = build_applied_snapshot(
            &repo_root,
            &workspace_root,
            &logical_script_path,
            &source,
            1,
            profile,
        );
        assert!(
            applied.dependency_fingerprints.contains_key("helper_a.py"),
            "direct local import helper_a.py must be fingerprinted: {:?}",
            applied.dependency_fingerprints
        );
        assert!(
            applied.dependency_fingerprints.contains_key("helper_b.py"),
            "transitive local import helper_b.py must be fingerprinted: {:?}",
            applied.dependency_fingerprints
        );
        assert!(
            applied.dependency_fingerprints.contains_key("params.json"),
            "runtime-read params.json must be fingerprinted: {:?}",
            applied.dependency_fingerprints
        );
        assert!(
            !applied.dependency_fingerprints.contains_key("unused_branch.py"),
            "unexecuted `if False: import unused_branch` must NOT be fingerprinted: {:?}",
            applied.dependency_fingerprints
        );

        // Mutating an unexecuted branch module must NOT cause false 409!
        std::fs::write(&unused_branch, b"UNUSED = 999\n").unwrap();

        // Multi-stage `source_bound_pipeline` derives BOTH provenance capture AND config
        // from ONE single immutable staged capture (audited by accepted_source_capture.py)!
        let prepared = prepare_live_accepted(
            &repo_root,
            &workspace_root,
            None,
            &store_root,
            NonZeroUsize::new(64).unwrap(),
            "api:test-single-capture",
            &live_context("session:single-capture"),
            &scene,
            Some(logical_script_path.clone()),
            LiveAcceptedSubmission::Command {
                command: solve_command("cmd-single-capture", false),
                request_idempotency_key: Some("idem-single-capture".to_string()),
                request_receipt: None,
                previous_run_id: None,
                geometry_reuse: None,
                prepared_capture: None,
            },
            None,
            None,
            None,
            Some(applied.clone()),
            false,
        )
        .expect("single-capture multi-stage S2_applied Compute must succeed");

        let accepted = commit_prepared_live_accepted(&prepared).expect("commit single-capture run");
        let (intent, catalog) = load_committed_intent_and_catalog(&store, &accepted.run_id);
        assert_eq!(catalog.entries().len(), 2);
        let relax_problem = catalog.entries()[0].problem();
        let run_problem = catalog.entries()[1].problem();
        assert!(
            (relax_problem.materials[0].saturation_magnetisation - 815e3).abs() < 1e-3,
            "transitive helper_b.py Ms must flow into ProblemIR"
        );
        assert!(
            (run_problem.materials[0].damping - 0.015).abs() < 1e-9,
            "runtime-read params.json alpha must flow into Run stage ProblemIR (got {})",
            run_problem.materials[0].damping
        );
        assert_eq!(
            relax_problem.problem_meta.source_hash.as_deref(),
            Some(applied.source_sha256.as_str())
        );
        assert_eq!(
            run_problem.problem_meta.source_hash.as_deref(),
            Some(applied.source_sha256.as_str())
        );
        assert_eq!(
            intent.specification["parameters"]["live_workspace"]["accepted_provenance"]
                ["execution_source"],
            "s2_applied"
        );
        let source_ref = &intent.asset_object_refs[fullmag_application::SCRIPT_PIPELINE_SOURCE_ASSET_ID];
        let source: Value = serde_json::from_slice(&store.cas().get(source_ref).unwrap().unwrap()).unwrap();
        let capture = &source["capture"];
        assert_eq!(capture["schema_version"], "fullmag.script-source-capture.v3");
        let records = capture["records"].as_array().unwrap();
        let reads = capture["observed_reads"].as_array().unwrap();
        for dependency in ["helper_a.py", "helper_b.py", "params.json"] {
            assert!(reads.iter().any(|path| path.as_str().unwrap().ends_with(dependency)));
        }
        assert!(capture["runtime"]["python_version"].is_string());
        assert_eq!(
            intent.asset_object_refs.keys().filter(|id| id.starts_with("script-file-")).count(),
            records.len(),
            "a run must not store the system Python runtime"
        );
        for record in records {
            let id = record["asset_id"].as_str().unwrap();
            assert_eq!(record["role"], "source");
            assert_eq!(intent.asset_object_refs[id], record["sha256"].as_str().unwrap());
        }
        let specification: fullmag_application::RunSpecification =
            serde_json::from_value(intent.specification.clone()).unwrap();
        let run_id = fullmag_application::RunId::parse(&accepted.run_id).unwrap();
        fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &run_id,
            &specification.snapshot.project_id,
        )
        .expect("accepted runtime must hydrate and verify the source capture");

        // Mutating `params.json` -> 409 script_dependency_drift.
        std::fs::write(&params_json, br#"{"alpha": 0.099}"#).unwrap();
        let data_drift = prepare_live_accepted(
            &repo_root,
            &workspace_root,
            None,
            &store_root,
            NonZeroUsize::new(64).unwrap(),
            "api:test-data-drift",
            &live_context("session:data-drift"),
            &scene,
            Some(logical_script_path.clone()),
            LiveAcceptedSubmission::Command {
                command: solve_command("cmd-data-drift", false),
                request_idempotency_key: Some("idem-data-drift".to_string()),
                request_receipt: None,
                previous_run_id: None,
                geometry_reuse: None,
                prepared_capture: None,
            },
            None,
            None,
            None,
            Some(applied.clone()),
            false,
        )
        .err()
        .expect("mutated params.json must fail closed with 409 script_dependency_drift");
        assert_eq!(data_drift.status, StatusCode::CONFLICT);
        assert_eq!(data_drift.code.as_deref(), Some("script_dependency_drift"));

        // Restore params.json and mutate transitive `helper_b.py` -> 409 script_dependency_drift.
        std::fs::write(&params_json, br#"{"alpha": 0.015}"#).unwrap();
        std::fs::write(&helper_b, b"BASE_MS = 500e3\n").unwrap();
        let trans_drift = prepare_live_accepted(
            &repo_root,
            &workspace_root,
            None,
            &store_root,
            NonZeroUsize::new(64).unwrap(),
            "api:test-trans-drift",
            &live_context("session:trans-drift"),
            &scene,
            Some(logical_script_path),
            LiveAcceptedSubmission::Command {
                command: solve_command("cmd-trans-drift", false),
                request_idempotency_key: Some("idem-trans-drift".to_string()),
                request_receipt: None,
                previous_run_id: None,
                geometry_reuse: None,
                prepared_capture: None,
            },
            None,
            None,
            None,
            Some(applied),
            false,
        )
        .err()
        .expect("mutated transitive helper_b.py must fail closed with 409 script_dependency_drift");
        assert_eq!(trans_drift.status, StatusCode::CONFLICT);
        assert_eq!(trans_drift.code.as_deref(), Some("script_dependency_drift"));
    }

    #[test]
    fn mumax3_add_run_with_add_save_state_direct_s2_applied_compute_succeeds() {
        let repo_root = crate::script::repo_root();
        let temp = tempfile::tempdir().expect("create temp workspace");
        let script_dir = temp.path().join("scripts");
        let workspace_root = temp.path().join("workspace");
        let store_root = temp.path().join("submit_store");
        std::fs::create_dir_all(&script_dir).unwrap();
        std::fs::create_dir_all(&workspace_root).unwrap();

        let logical_script_path = script_dir.join("mx3_run_and_save.py");
        let source = r#"import fullmag as fm

study = fm.study("mx3_run_and_save")
study.engine("fdm")
study.device("cpu", precision="double")
study.cell(10e-9, 10e-9, 5e-9)
body = study.geometry(fm.Box(80e-9, 40e-9, 5e-9), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1, 0, 0)
study.solver(dt=1e-13)
study.stages.add_run(until=1e-12)
study.stages.add_save_state(artifact_name="m_final")
"#;
        std::fs::write(&logical_script_path, source).unwrap();

        let store = open_submit_store(&store_root).expect("open submit store");
        let profile = published_live_profile(&store);
        let (scene, applied) = build_applied_snapshot(
            &repo_root,
            &workspace_root,
            &logical_script_path,
            source,
            1,
            profile,
        );

        let prepared = prepare_live_accepted(
            &repo_root,
            &workspace_root,
            None,
            &store_root,
            NonZeroUsize::new(64).unwrap(),
            "api:test-mx3-save-state",
            &live_context("session:mx3-save-state"),
            &scene,
            Some(logical_script_path),
            LiveAcceptedSubmission::Command {
                command: solve_command("cmd-mx3-save-state", false),
                request_idempotency_key: Some("idem-mx3-save-state".to_string()),
                request_receipt: None,
                previous_run_id: None,
                geometry_reuse: None,
                prepared_capture: None,
            },
            None,
            None,
            None,
            Some(applied.clone()),
            false,
        )
        .expect("MuMax3 add_run + add_save_state direct S2_applied Compute must succeed without 422");

        let accepted = commit_prepared_live_accepted(&prepared).expect("commit mx3 save_state run");
        let (intent, catalog) = load_committed_intent_and_catalog(&store, &accepted.run_id);
        assert_eq!(catalog.entries().len(), 1);
        let run_entry = &catalog.entries()[0];
        let save_actions = run_entry
            .problem()
            .problem_meta
            .runtime_metadata
            .get("post_stage_save_state_actions")
            .and_then(Value::as_array)
            .expect("preceding Run step must retain post_stage_save_state_actions metadata");
        assert!(
            save_actions
                .iter()
                .any(|item| item["artifact_name"] == "m_final"),
            "post_stage_save_state_actions must preserve artifact_name=m_final: {save_actions:?}"
        );
        assert_eq!(
            run_entry.problem().problem_meta.source_hash.as_deref(),
            Some(applied.source_sha256.as_str())
        );
        let study_ref = intent
            .study_object_ref
            .as_deref()
            .expect("committed intent must have study_object_ref");
        let study_bytes = store
            .cas()
            .get(study_ref)
            .expect("read committed StudyPlan")
            .expect("committed StudyPlan blob must exist");
        let committed_study: fullmag_authoring::StudyPlan =
            serde_json::from_slice(&study_bytes).expect("deserialize committed StudyPlan");
        let run_step = committed_study
            .steps
            .iter()
            .find(|step| step.enabled)
            .expect("enabled Run step in committed StudyPlan");
        assert!(
            run_step.outputs.iter().any(|port| {
                port.port_id == "m_final"
                    && port.data_kind == fullmag_authoring::StudyPortDataKind::State
            }),
            "StudyPlan Run step must declare named State output port `m_final` so accepted_study_worker persists it: {:?}",
            run_step.outputs
        );
        assert!(
            run_step.outputs.iter().any(|port| {
                port.port_id == "final_state"
                    && port.data_kind == fullmag_authoring::StudyPortDataKind::State
            }),
            "StudyPlan Run step must also keep canonical `final_state` State output port: {:?}",
            run_step.outputs
        );

        // Critical #2(a): FEM `validate_declared_outputs` AND FDM `collect_runner_study_outputs`
        // (with budget == exact single-state byte size to prove ZERO double-counting of m_final.json!)
        // must both accept the committed `add_run` + `add_save_state("m_final")` outputs!
        crate::accepted_fem_study_worker::validate_declared_outputs(&run_step.outputs)
            .expect("FEM validate_declared_outputs must accept final_state + aliased m_final");
        let worker_out_dir = temp.path().join("attempt_outputs");
        std::fs::create_dir_all(&worker_out_dir).unwrap();
        let layout = json!({
            "backend": "fdm",
            "origin_m": [0.0, 0.0, 0.0],
            "grid_cells": [1, 1, 1],
            "cell_size": [1.0e-9, 1.0e-9, 1.0e-9],
            "total_cell_count": 1,
            "grid_fingerprint": "a".repeat(64),
        });
        let layout_sha256 = fullmag_application::study_state_layout_sha256(&layout).unwrap();
        let state_bytes = serde_json::to_vec(&json!({
            "observable": "m",
            "unit": "1",
            "step": 1,
            "time": 1e-12,
            "solver_dt": 1e-13,
            "layout": layout,
            "provenance": {"execution_resolution": {"resolved_backend": "fdm"}},
            "state_identity": {
                "schema_version": fullmag_application::MAGNETIZATION_STATE_IDENTITY_SCHEMA,
                "backend": "fdm",
                "layout_sha256": layout_sha256,
                "sample_count": 1,
            },
            "values": [[1.0, 0.0, 0.0]],
        }))
        .unwrap();
        std::fs::write(worker_out_dir.join("m_final.json"), &state_bytes).unwrap();
        let dummy_result = fullmag_runner::RunResult {
            status: fullmag_runner::RunStatus::Completed,
            steps: vec![fullmag_runner::StepStats {
                step: 1,
                time: 1e-12,
                dt: 1e-13,
                e_total: -1e-18,
                ..fullmag_runner::StepStats::default()
            }],
            final_magnetization: vec![[1.0, 0.0, 0.0]],
            completion: None,
        };
        let collected = crate::accepted_study_worker::collect_runner_study_outputs(
            &run_step.outputs,
            "default",
            &dummy_result,
            &worker_out_dir,
            state_bytes.len() as u64,
        )
        .expect("identical final_state + m_final bytes must NOT double-count against max_output_bytes");
        assert_eq!(collected.len(), 2);
        assert!(collected.iter().any(|o| o.port_id == "final_state"));
        assert!(collected.iter().any(|o| o.port_id == "m_final"));

        // Critical #2(c): Invalid MuMax3 path-like artifact_name ("states/m0.ovf") -> 422!
        let bad_script_path = script_dir.join("mx3_bad_save_name.py");
        let bad_source = r#"import fullmag as fm

study = fm.study("mx3_bad_save_name")
study.engine("fdm")
study.device("cpu", precision="double")
study.cell(10e-9, 10e-9, 5e-9)
body = study.geometry(fm.Box(80e-9, 40e-9, 5e-9), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1, 0, 0)
study.solver(dt=1e-13)
study.stages.add_run(until=1e-12)
study.stages.add_save_state(artifact_name="states/m0.ovf")
"#;
        std::fs::write(&bad_script_path, bad_source).unwrap();
        let bad_profile = published_live_profile(&store);
        let (bad_scene, bad_applied) = build_applied_snapshot(
            &repo_root,
            &workspace_root,
            &bad_script_path,
            bad_source,
            1,
            bad_profile,
        );
        let bad_err = prepare_live_accepted(
            &repo_root,
            &workspace_root,
            None,
            &store_root,
            NonZeroUsize::new(64).unwrap(),
            "api:test-mx3-bad-save",
            &live_context("session:mx3-bad-save"),
            &bad_scene,
            Some(bad_script_path),
            LiveAcceptedSubmission::Command {
                command: solve_command("cmd-mx3-bad-save", false),
                request_idempotency_key: Some("idem-mx3-bad-save".to_string()),
                request_receipt: None,
                previous_run_id: None,
                geometry_reuse: None,
                prepared_capture: None,
            },
            None,
            None,
            None,
            Some(bad_applied),
            false,
        )
        .err()
        .expect("invalid SaveAs path-like artifact_name must fail closed with 422");
        assert_eq!(bad_err.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            bad_err.code.as_deref(),
            Some("accepted_save_state_artifact_invalid")
        );

        // Critical #2(b): Multi-stage `add_relax` -> `add_save_state("m_eq")` -> `add_run`
        // (`source_bound_pipeline == true`!) must compile, preserve `m_eq` on the relax step's
        // outputs, and pass worker/inspection/FEM validators cleanly!
        let multi_script_path = script_dir.join("mx3_relax_save_run.py");
        let multi_source = r#"import fullmag as fm

study = fm.study("mx3_relax_save_run")
study.engine("fdm")
study.device("cpu", precision="double")
study.cell(10e-9, 10e-9, 5e-9)
body = study.geometry(fm.Box(80e-9, 40e-9, 5e-9), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1, 0, 0)
study.solver(dt=1e-13)
study.stages.add_relax(max_steps=5, dt=1e-13)
study.stages.add_save_state(artifact_name="m_eq")
study.stages.add_run(until=1e-12)
"#;
        std::fs::write(&multi_script_path, multi_source).unwrap();
        let multi_profile = published_live_profile(&store);
        let (multi_scene, multi_applied) = build_applied_snapshot(
            &repo_root,
            &workspace_root,
            &multi_script_path,
            multi_source,
            1,
            multi_profile,
        );
        let multi_prepared = prepare_live_accepted(
            &repo_root,
            &workspace_root,
            None,
            &store_root,
            NonZeroUsize::new(64).unwrap(),
            "api:test-mx3-multi-save",
            &live_context("session:mx3-multi-save"),
            &multi_scene,
            Some(multi_script_path),
            LiveAcceptedSubmission::Command {
                command: solve_command("cmd-mx3-multi-save", false),
                request_idempotency_key: Some("idem-mx3-multi-save".to_string()),
                request_receipt: None,
                previous_run_id: None,
                geometry_reuse: None,
                prepared_capture: None,
            },
            None,
            None,
            None,
            Some(multi_applied),
            false,
        )
        .expect("multi-stage add_relax + add_save_state('m_eq') + add_run must compile cleanly");
        let multi_accepted =
            commit_prepared_live_accepted(&multi_prepared).expect("commit multi-stage save_state run");
        let (multi_intent, multi_catalog) =
            load_committed_intent_and_catalog(&store, &multi_accepted.run_id);
        assert_eq!(multi_catalog.entries().len(), 2);
        let multi_study_bytes = store
            .cas()
            .get(multi_intent.study_object_ref.as_deref().unwrap())
            .unwrap()
            .unwrap();
        let multi_study: fullmag_authoring::StudyPlan =
            serde_json::from_slice(&multi_study_bytes).unwrap();
        assert_eq!(multi_study.steps.len(), 2);
        assert!(
            multi_study.steps[0].outputs.iter().any(|p| {
                p.port_id == "m_eq" && p.data_kind == fullmag_authoring::StudyPortDataKind::State
            }),
            "compiled multi-stage relax step must preserve m_eq State output port: {:?}",
            multi_study.steps[0].outputs
        );
        crate::accepted_fem_study_worker::validate_declared_outputs(&multi_study.steps[0].outputs)
            .expect("FEM validate_declared_outputs must accept multi-stage relax final_state + m_eq");
        let multi_spec: fullmag_application::RunSpecification =
            serde_json::from_value(multi_intent.specification.clone()).unwrap();
        crate::accepted_study_worker::validate_accepted_worker_parameters(
            &multi_spec.parameters,
            multi_catalog.entries()[0].step_id(),
            false,
            false,
        )
        .expect("worker validator must accept multi-stage S2_applied RunSpec");
        crate::accepted_study_worker::validate_inspection_run_parameters(
            &multi_spec,
            multi_catalog.entries()[0].step_id(),
            false,
        )
        .expect("inspection validator must accept multi-stage S2_applied RunSpec");
    }

    #[test]
    fn held_supersession_wait_timeout_parses_clamps_and_defaults() {
        assert_eq!(
            held_supersession_wait_timeout_from_raw(None),
            std::time::Duration::from_millis(DEFAULT_HELD_SUPERSESSION_TIMEOUT_MS),
        );
        assert_eq!(
            held_supersession_wait_timeout_from_raw(Some("invalid")),
            std::time::Duration::from_millis(DEFAULT_HELD_SUPERSESSION_TIMEOUT_MS),
        );
        assert_eq!(
            held_supersession_wait_timeout_from_raw(Some("250")),
            std::time::Duration::from_millis(MIN_HELD_SUPERSESSION_TIMEOUT_MS),
        );
        assert_eq!(
            held_supersession_wait_timeout_from_raw(Some("999999")),
            std::time::Duration::from_millis(MAX_HELD_SUPERSESSION_TIMEOUT_MS),
        );
        assert_eq!(
            held_supersession_wait_timeout_from_raw(Some("22500")),
            std::time::Duration::from_millis(22_500),
        );
    }

    #[test]
    fn bounded_gpu_scope_admits_fdm_and_fem_hysteresis_studies() {
        let mut fdm_problem = fullmag_ir::ProblemIR::bootstrap_example();
        fdm_problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fdm;
        fdm_problem.study = serde_json::from_value(serde_json::json!({
            "kind": "hysteresis",
            "field_min_mT": -50.0,
            "field_max_mT": 50.0,
            "field_step_mT": 10.0,
            "direction": [1.0, 0.0, 0.0],
            "sampling": { "outputs": [] }
        }))
        .expect("hysteresis study ir");
        assert!(bounded_gpu_scope(&fdm_problem));

        let mut fem_problem = fdm_problem.clone();
        fem_problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
        assert!(bounded_gpu_scope(&fem_problem));
    }

    #[test]
    fn failed_preparation_clears_when_scene_updates_or_mesh_rebuilds() {
        let request = serde_json::from_value(json!({"session_id": "b5-2-recovery"})).unwrap();
        let mut snapshot = crate::session::default_current_live_state(&request);
        let mut scene = fullmag_authoring::SceneDocument::default();
        scene.revision = 10;
        snapshot.scene_document = Some(scene.clone());

        let err = AcceptedLiveStudyPreparationError {
            code: "execution_intent_conflict".to_string(),
            message: "GPU resources contradict runtime_selection.device=cpu".to_string(),
        };
        snapshot.metadata = Some(
            accepted_preparation_failure_metadata(&snapshot, "run-failed-1", &["step-1".into()], &err)
                .into(),
        );
        assert!(
            accepted_preparation_recovery_error(&snapshot).is_some(),
            "preparation failure at same scene_revision should report recovery error"
        );

        // Advancing scene_revision immediately supersedes the stale preparation failure.
        scene.revision = 11;
        snapshot.scene_document = Some(scene);
        assert!(
            accepted_preparation_recovery_error(&snapshot).is_none(),
            "advancing scene_revision must unblock Compute/Prepare from older failed preparation"
        );

        // Explicit clear_accepted_preparation_failure (called on scene commit & mesh rebuild) removes latched metadata.
        clear_accepted_preparation_failure(&mut snapshot);
        assert!(
            snapshot
                .metadata
                .as_ref()
                .and_then(|m| m.get("accepted_preparation"))
                .is_none(),
            "clear_accepted_preparation_failure must remove latched accepted_preparation metadata"
        );
    }

    #[test]
    fn mo11b_synced_generated_canonical_script_returns_none_while_user_applied_executes_directly() {
        let mut scene = fullmag_authoring::SceneDocument::default();
        scene.revision = 13;
        let source = "import fullmag as fm\n".to_string();
        let source_sha256 = crate::script::sha256_hex(source.as_bytes());
        let workspace_root = PathBuf::from("/tmp/mo11b-addendum-9e");
        let script_path = workspace_root.join("scene_document.py");

        let mut applied = crate::types::AppliedScriptSnapshot {
            source,
            source_sha256,
            disk_sha256_at_apply: None,
            scene_revision: 13,
            bindings: Vec::new(),
            runtime_trace: Vec::new(),
            unpatched_scene_drift: false,
            dependency_fingerprints: BTreeMap::new(),
            generated_canonical: true,
            generated_scene_sha256: None,
        };

        let synced_generated = resolve_applied_script_execution(
            Some(&applied),
            &scene,
            Some(&script_path),
            None,
            &workspace_root,
            false,
        )
        .expect("synchronized generated_canonical script should resolve cleanly");
        assert!(
            matches!(synced_generated, AppliedScriptResolution::None),
            "synchronized auto-generated scene_document.py (generated_canonical=true) must return AppliedScriptResolution::None so Compute uses canonical SceneDocument and CAS mesh reuse"
        );

        // User-applied script (generated_canonical=false) at the same synced revision keeps verbatim ADR 0091 Option 1A ExecuteDirectly.
        applied.generated_canonical = false;
        let user_applied = resolve_applied_script_execution(
            Some(&applied),
            &scene,
            Some(&script_path),
            None,
            &workspace_root,
            false,
        )
        .expect("synchronized user-applied script should resolve cleanly");
        assert!(
            matches!(user_applied, AppliedScriptResolution::ExecuteDirectly { .. }),
            "explicit user-applied script (generated_canonical=false) must continue returning AppliedScriptResolution::ExecuteDirectly"
        );
    }
}
