//! Operator recovery for the current accepted Study.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::{extract::State, http::StatusCode, Json};
use fullmag_application::{ProjectId, RunId, TaskId};
use fullmag_authoring::{SceneDocument, StudyStepKind};
use fullmag_plan::StudyStepExecutionPlan;
use fullmag_runtime_control::AcceptedStudySnapshot;
use fullmag_session::{FmsRunCatalog, FmsTaskCatalogEntry, FmsTaskLifecycle, SessionStore};
use serde_json::json;

use super::preparation_recovery::{self, PreparationRetryAction};
use crate::error::ApiError;
use crate::router_v2::handlers::persistence::projects::{
    retry_run_task_with_checkpoint_in_store, validate_run_task_retry_in_store,
};
use crate::router_v2::handlers::sessions::current_live_session_epoch;
use crate::schemas::projects::{ProjectRunTaskRetryRequest, ProjectRunTaskRetryResource};
use crate::schemas::stage_recovery::{
    StageRecoveryNotice, StageRecoveryPhase, StageRecoveryResource, StageRecoveryRetryDisposition,
    StageRecoveryRetryRequest, StageRecoveryRetryResource,
};
use crate::types::{AppState, CurrentLiveRequestContext};

#[utoipa::path(
    get,
    path = "/v2/sessions/current/simulation/stage-recovery",
    responses(
        (status = 200, description = "Current accepted Study failure and available action", body = StageRecoveryResource),
        (status = 404, description = "No current live workspace", body = crate::schemas::common::ApiErrorResponse),
        (status = 409, description = "Current workspace changed", body = crate::schemas::common::ApiErrorResponse),
        (status = 503, description = "Recovery evidence is temporarily unavailable", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "simulation"
)]
pub(crate) async fn get_stage_recovery(
    State(state): State<Arc<AppState>>,
) -> Result<Json<StageRecoveryResource>, ApiError> {
    let context = crate::capture_current_live_read_context(&state).await?;
    let view = capture_view(&state, &context).await?;
    let notice = match (&state.submit_store_root, &view.run_id) {
        (Some(root), Some(run_id)) => {
            let root = root.clone();
            let run_id = run_id.clone();
            let context = context.clone();
            let scene = view.scene;
            tokio::task::spawn_blocking(move || -> Result<Option<StageRecoveryNotice>, ApiError> {
                let store = SessionStore::open_existing(root).map_err(store_error)?;
                let Some(study) = load_study(&store, &context, &run_id, scene.as_ref())? else {
                    return Ok(None);
                };
                Ok(find_recovery(&store, &study)?.map(|recovery| recovery.notice))
            })
            .await
            .map_err(join_error)??
        }
        _ => None,
    };
    crate::validate_current_live_request_context(&state, &context).await?;
    Ok(Json(StageRecoveryResource {
        session_id: context.session_id,
        session_epoch: view.session_epoch,
        request_scope_epoch: context.request_scope_epoch,
        run_id: view.run_id,
        notice,
    }))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/simulation/stage-recovery/retry",
    request_body = StageRecoveryRetryRequest,
    responses(
        (status = 200, description = "Replayed the previously accepted retry", body = StageRecoveryRetryResource),
        (status = 202, description = "Persisted operator authorization for the exact failed stage", body = StageRecoveryRetryResource),
        (status = 400, description = "Invalid retry request", body = crate::schemas::common::ApiErrorResponse),
        (status = 404, description = "No current live workspace", body = crate::schemas::common::ApiErrorResponse),
        (status = 409, description = "Failure identity, input, or catalog changed, or retry is unavailable", body = crate::schemas::common::ApiErrorResponse),
        (status = 503, description = "Recovery evidence is temporarily unavailable", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "simulation"
)]
pub(crate) async fn retry_failed_stage(
    State(state): State<Arc<AppState>>,
    Json(request): Json<StageRecoveryRetryRequest>,
) -> Result<(StatusCode, Json<StageRecoveryRetryResource>), ApiError> {
    TaskId::parse(request.failure_id.clone())
        .map_err(|error| ApiError::bad_request(format!("invalid failure_id: {error}")))?;
    if request.expected_catalog_revision == 0 {
        return Err(ApiError::bad_request(
            "expected_catalog_revision must be positive",
        ));
    }
    let context = crate::capture_current_live_request_context(&state).await?;
    if context.run_id.as_deref() != Some(request.run_id.as_str()) {
        return Err(stale_failure());
    }
    // The commit task owns the transition even if the HTTP connection drops.
    // A repeat uses the same durable decision identity.
    tokio::spawn(async move {
        let _compiled_verification_guard =
            crate::compiled_verification_lock::acquire_compute_admission_guard()?;
        let transition = state.current_live_session_transition.lock().await;
        let view = capture_view(&state, &context).await?;
        if view.run_id.as_deref() != Some(request.run_id.as_str()) {
            return Err(stale_failure());
        }
        let root = state
            .submit_store_root
            .clone()
            .ok_or_else(|| unavailable("accepted Study storage is not configured"))?;
        let run_id = request.run_id.clone();
        let failure_id = request.failure_id.clone();
        let worker_context = context.clone();
        let (status, wake) = tokio::task::spawn_blocking(move || {
            let store = SessionStore::open_existing(root).map_err(store_error)?;
            let study = load_study(
                &store,
                &worker_context,
                &request.run_id,
                view.scene.as_ref(),
            )?
            .ok_or_else(stale_failure)?;
            commit_retry(&store, &study, &request)
        })
        .await
        .map_err(join_error)??;
        drop(transition);

        match wake {
            RetryWake::Execution(retry) => {
                crate::live_accepted_projection::wake_after_exact_retry(
                    &state,
                    &retry.run_id,
                    &retry.task_id,
                    retry.catalog_revision,
                )
                .await;
            }
            RetryWake::Preparation(action) => {
                tokio::spawn(async move {
                    if let Err(error) =
                        preparation_recovery::continue_preparation_retry(state, context, action)
                            .await
                    {
                        tracing::warn!(error = %error, "stage preparation retry publication ended");
                    }
                });
            }
        }
        let disposition = if status == StatusCode::ACCEPTED {
            StageRecoveryRetryDisposition::Accepted
        } else {
            StageRecoveryRetryDisposition::Replayed
        };
        Ok((
            status,
            Json(StageRecoveryRetryResource {
                run_id,
                failure_id,
                disposition,
            }),
        ))
    })
    .await
    .map_err(join_error)?
}

struct CurrentRecoveryView {
    session_epoch: String,
    run_id: Option<String>,
    scene: Option<SceneDocument>,
}

async fn capture_view(
    state: &AppState,
    context: &CurrentLiveRequestContext,
) -> Result<CurrentRecoveryView, ApiError> {
    let current = state.current_live_state.read().await;
    let snapshot = current
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        context,
        state.current_live_session_epoch.load(Ordering::Acquire),
    )?;
    let run_id = snapshot.run.as_ref().and_then(|run| {
        (context.run_id.as_deref() == Some(run.run_id.as_str())
            && run.session_id == context.session_id
            && !matches!(run.status.as_str(), "cancelled" | "stopped" | "closed"))
        .then(|| run.run_id.clone())
    });
    Ok(CurrentRecoveryView {
        session_epoch: current_live_session_epoch(snapshot),
        scene: if run_id.is_some() {
            snapshot.scene_document.clone()
        } else {
            None
        },
        run_id,
    })
}

struct RecoveryStudy {
    run_id: RunId,
    project_id: ProjectId,
    accepted: AcceptedStudySnapshot,
    input_issue: Option<String>,
}

fn load_study(
    store: &SessionStore,
    context: &CurrentLiveRequestContext,
    run_id: &str,
    scene: Option<&SceneDocument>,
) -> Result<Option<RecoveryStudy>, ApiError> {
    let run_id = RunId::parse(run_id.to_owned()).map_err(|_| stale_failure())?;
    let Some(intent) = store
        .read_run_intent(run_id.as_str())
        .map_err(store_error)?
    else {
        return Ok(None);
    };
    if !crate::live_execution_binding::live_owner_matches(
        &intent.specification,
        &context.session_id,
        context.session_epoch,
    ) {
        return Ok(None);
    }
    let project_id =
        crate::live_accepted_execution::accepted_project_id_from_intent(&intent, &run_id)
            .map_err(store_error)?;
    let input_issue = match scene {
        Some(scene) => {
            let identity = crate::live_execution_binding::input_identity(scene)?;
            crate::live_execution_binding::validate_input_binding(
                &intent.specification,
                &identity,
                scene.revision,
            )
            .err()
            .map(|error| error.message)
        }
        None => Some("The authored inputs of this accepted Study are unavailable.".into()),
    };
    let accepted =
        fullmag_runtime_control::load_accepted_study_snapshot(store, &run_id, &project_id)
            .map_err(store_error)?;
    Ok(Some(RecoveryStudy {
        run_id,
        project_id,
        accepted,
        input_issue,
    }))
}

struct Recovery {
    notice: StageRecoveryNotice,
    action: Option<RetryAction>,
}

enum RetryAction {
    Execution(TaskId),
    Preparation(PreparationRetryAction),
}

enum RetryWake {
    Execution(ProjectRunTaskRetryResource),
    Preparation(PreparationRetryAction),
}

fn find_recovery(
    store: &SessionStore,
    study: &RecoveryStudy,
) -> Result<Option<Recovery>, ApiError> {
    let run_id = study.run_id.as_str();
    let read = store.read_transaction().map_err(store_error)?;
    let Some(catalog) = store.read_run_catalog(run_id).map_err(store_error)? else {
        return Ok(None);
    };
    let steps = catalog_steps(study, &catalog)?;
    {
        if let Some(mut recovery) = find_execution_recovery(store, &read, study, &catalog, &steps)?
        {
            drop(read);
            if let Some(RetryAction::Execution(id)) = &recovery.action {
                if let Some((step, task)) =
                    steps.iter().find(|(_, task)| task.task_id == id.as_str())
                {
                    if let Some(plan) = &step.execution_plan {
                        // Missing, incompatible or damaged optional state must never
                        // prevent recovery from the beginning of the stage.
                        if let Ok(Some(saved)) =
                            crate::accepted_study_worker::step_recovery::latest_for_attempt(
                                store, run_id, task, plan,
                            )
                        {
                            recovery.notice.checkpoint_step = Some(saved.step);
                            recovery.notice.checkpoint_time_s = Some(saved.time_s);
                            recovery.notice.checkpoint_sha256 = Some(saved.sha256);
                        }
                    }
                }
            }
            return Ok(Some(recovery));
        }
        if !store
            .list_preparation_process_exit_receipts(run_id)
            .map_err(store_error)?
            .iter()
            .any(|receipt| !receipt.status_success)
        {
            return Ok(None);
        }
    }
    // Keep the same snapshot through retry-history validation. Only the
    // later retry commit acquires EX and rechecks the expected revision.
    read.validate_writer_admission().map_err(store_error)?;
    let Some(preparation) =
        preparation_recovery::find_preparation_recovery(store, run_id, &study.accepted, &catalog)?
    else {
        return Ok(None);
    };
    let position = steps
        .iter()
        .position(|(step, task)| {
            step.step_id == preparation.step_id && task.task_id == preparation.task_id
        })
        .ok_or_else(|| unavailable("failed preparation is not a step in the accepted Study"))?;
    let phase = StageRecoveryPhase::Preparation;
    let failure_id = failure_id(
        phase,
        run_id,
        &preparation.task_id,
        &preparation.preparation_attempt_id,
        None,
    );
    let unavailable_reason = study.input_issue.clone().or(preparation.unavailable_reason);
    let action = if unavailable_reason.is_none() {
        preparation.retry_action.map(RetryAction::Preparation)
    } else {
        None
    };
    Ok(Some(Recovery {
        notice: make_notice(
            &catalog,
            &steps,
            position,
            failure_id,
            phase,
            preparation.message,
            unavailable_reason,
            action.is_some(),
        ),
        action,
    }))
}

fn catalog_steps<'a>(
    study: &'a RecoveryStudy,
    catalog: &'a FmsRunCatalog,
) -> Result<Vec<(&'a StudyStepExecutionPlan, &'a FmsTaskCatalogEntry)>, ApiError> {
    let tasks = catalog
        .tasks
        .iter()
        .map(|task| (task.task_id.as_str(), task))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut steps = Vec::new();
    for id in &study.accepted.lowered.topological_order {
        let task_id = fullmag_session::task_id_for_study_step(study.run_id.as_str(), id)
            .map_err(store_error)?;
        if let Some(task) = tasks.get(task_id.as_str()) {
            let step = study
                .accepted
                .lowered
                .steps
                .iter()
                .find(|step| &step.step_id == id)
                .ok_or_else(|| unavailable("accepted Study task has no corresponding step"))?;
            steps.push((step, *task));
        }
    }
    Ok(steps)
}

fn find_execution_recovery(
    store: &SessionStore,
    read: &fullmag_session::ReadTransaction,
    study: &RecoveryStudy,
    catalog: &FmsRunCatalog,
    steps: &[(&StudyStepExecutionPlan, &FmsTaskCatalogEntry)],
) -> Result<Option<Recovery>, ApiError> {
    let Some(position) = steps.iter().position(|(_, task)| {
        matches!(
            task.lifecycle,
            FmsTaskLifecycle::Failed | FmsTaskLifecycle::Interrupted
        )
    }) else {
        return Ok(None);
    };
    let (_, task) = steps[position];
    let task_id =
        TaskId::parse(task.task_id.clone()).map_err(|error| unavailable(error.to_string()))?;
    let run_id = study.run_id.as_str();
    let receipts = store.list_worker_process_exit_receipts(run_id).map_err(store_error)?;
    let message = execution_failure_message(store, run_id, task, &receipts);
    let unavailable_reason = match &study.input_issue {
        Some(issue) => Some(issue.clone()),
        None => match validate_run_task_retry_in_store(
            store,
            read,
            &study.project_id,
            &study.run_id,
            &task_id,
            Some(catalog.revision),
        ) {
            Ok(_) => None,
            Err(error) if error.status == StatusCode::CONFLICT => Some(error.message),
            Err(error) => return Err(error),
        },
    };
    let phase = StageRecoveryPhase::Execution;
    let id = failure_id(
        phase,
        run_id,
        &task.task_id,
        task.attempt_id.as_deref().unwrap_or("unclaimed"),
        task.ownership_epoch,
    );
    let action = unavailable_reason
        .is_none()
        .then_some(RetryAction::Execution(task_id));
    Ok(Some(Recovery {
        notice: make_notice(
            catalog,
            steps,
            position,
            id,
            phase,
            message,
            unavailable_reason,
            action.is_some(),
        ),
        action,
    }))
}

fn execution_failure_message(
    store: &SessionStore,
    run_id: &str,
    task: &FmsTaskCatalogEntry,
    receipts: &[fullmag_session::FmsWorkerProcessExitReceipt],
) -> String {
    use crate::live_accepted_projection::{verified_worker_failure, WorkerFailureSource};
    verified_worker_failure(store, run_id, task, receipts, WorkerFailureSource::History)
        .unwrap_or_else(|| {
            if task.lifecycle == FmsTaskLifecycle::Interrupted {
                "The stage was interrupted. No verified worker error is available for this attempt.".into()
            } else if task.attempt_id.is_some() {
                "The stage failed. No verified worker error is available for this attempt.".into()
            } else {
                "The stage failed before a worker attempt could be started.".into()
            }
        })
}

pub(crate) fn worker_failure_summary(message: &str, lease_token: &str) -> String {
    let summary = message
        .split_once("; native GPU evidence:")
        .map_or(message, |(reason, _)| reason);
    let detail = summary
        .split_once(": RunError: ")
        .map_or(summary, |(_, reason)| reason)
        .trim();
    detail.replace(lease_token, "[redacted lease token]")
}

fn make_notice(
    catalog: &FmsRunCatalog,
    steps: &[(&StudyStepExecutionPlan, &FmsTaskCatalogEntry)],
    position: usize,
    failure_id: String,
    phase: StageRecoveryPhase,
    message: String,
    retry_unavailable_reason: Option<String>,
    can_retry: bool,
) -> StageRecoveryNotice {
    let (step, _) = steps[position];
    let previous = steps[..position]
        .iter()
        .rev()
        .find(|(_, task)| task.lifecycle == FmsTaskLifecycle::Succeeded)
        .map(|(step, _)| *step);
    StageRecoveryNotice {
        failure_id,
        phase,
        stage_id: step.step_id.clone(),
        stage_kind: stage_kind(step),
        message: message.chars().take(2048).collect(),
        catalog_revision: catalog.revision,
        last_completed_stage_id: previous.map(|step| step.step_id.clone()),
        last_completed_stage_kind: previous.and_then(stage_kind),
        can_retry,
        checkpoint_step: None,
        checkpoint_time_s: None,
        checkpoint_sha256: None,
        retry_unavailable_reason,
    }
}

fn stage_kind(step: &StudyStepExecutionPlan) -> Option<String> {
    let StudyStepKind::Primitive { stage_kind } = &step.kind else {
        return None;
    };
    serde_json::to_value(stage_kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
}

fn commit_retry(
    store: &SessionStore,
    study: &RecoveryStudy,
    request: &StageRecoveryRetryRequest,
) -> Result<(StatusCode, RetryWake), ApiError> {
    if let Some(issue) = &study.input_issue {
        return Err(ApiError::conflict_with_code(
            "stage_retry_inputs_changed",
            issue.clone(),
        ));
    }
    let run_id = study.run_id.as_str();
    if let Some(existing) = store
        .read_retry_decision(run_id, &request.failure_id)
        .map_err(store_error)?
    {
        let replay_id = failure_id(
            StageRecoveryPhase::Execution,
            run_id,
            &existing.task_id,
            &existing.attempt_id,
            Some(existing.ownership_epoch),
        );
        if replay_id != request.failure_id
            || existing.resume_checkpoint_sha256 != request.resume_checkpoint_sha256
        {
            return Err(stale_failure());
        }
        let task_id = TaskId::parse(existing.task_id).map_err(|_| stale_failure())?;
        return commit_execution_retry(store, study, &task_id, request);
    }
    if let Some(action) = replay_preparation_action(store, study, request)? {
        if request.resume_checkpoint_sha256.is_some() {
            return Err(stale_failure());
        }
        let status =
            preparation_recovery::commit_preparation_retry(store, &action, &request.failure_id)?;
        return Ok((
            preparation_retry_status(status),
            RetryWake::Preparation(action),
        ));
    }
    let Some(recovery) = find_recovery(store, study)? else {
        return Err(stale_failure());
    };
    if recovery.notice.failure_id != request.failure_id
        || recovery.notice.catalog_revision != request.expected_catalog_revision
        || (request.resume_checkpoint_sha256.is_some()
            && request.resume_checkpoint_sha256 != recovery.notice.checkpoint_sha256)
    {
        return Err(stale_failure());
    }
    match recovery.action {
        Some(RetryAction::Execution(task_id)) => {
            commit_execution_retry(store, study, &task_id, request)
        }
        Some(RetryAction::Preparation(action)) => {
            let _writer = store.write_transaction().map_err(store_error)?;
            let current = store.read_run_catalog(run_id).map_err(store_error)?;
            if current.as_ref().map(|catalog| catalog.revision)
                != Some(request.expected_catalog_revision)
            {
                return Err(stale_failure());
            }
            let status = preparation_recovery::commit_preparation_retry(
                store,
                &action,
                &request.failure_id,
            )?;
            Ok((
                preparation_retry_status(status),
                RetryWake::Preparation(action),
            ))
        }
        None => Err(ApiError::conflict_with_code(
            "stage_retry_unavailable",
            recovery
                .notice
                .retry_unavailable_reason
                .unwrap_or_else(|| "Retry is unavailable for this stage.".into()),
        )),
    }
}

fn preparation_retry_status(
    disposition: fullmag_session::PreparationRetryDecisionCommitDisposition,
) -> StatusCode {
    match disposition {
        fullmag_session::PreparationRetryDecisionCommitDisposition::Accepted => {
            StatusCode::ACCEPTED
        }
        fullmag_session::PreparationRetryDecisionCommitDisposition::Replayed => StatusCode::OK,
    }
}

fn replay_preparation_action(
    store: &SessionStore,
    study: &RecoveryStudy,
    request: &StageRecoveryRetryRequest,
) -> Result<Option<PreparationRetryAction>, ApiError> {
    let _read = store.read_transaction().map_err(store_error)?;
    let run_id = study.run_id.as_str();
    let Some(catalog) = store.read_run_catalog(run_id).map_err(store_error)? else {
        return Ok(None);
    };
    preparation_recovery::replay_preparation_retry(
        store,
        run_id,
        &request.failure_id,
        &study.accepted,
        &catalog,
    )
}

fn commit_execution_retry(
    store: &SessionStore,
    study: &RecoveryStudy,
    task_id: &TaskId,
    request: &StageRecoveryRetryRequest,
) -> Result<(StatusCode, RetryWake), ApiError> {
    let (status, result) = retry_run_task_with_checkpoint_in_store(
        store,
        &study.project_id,
        &study.run_id,
        task_id,
        &ProjectRunTaskRetryRequest {
            retry_id: request.failure_id.clone(),
            expected_catalog_revision: request.expected_catalog_revision,
        },
        request.resume_checkpoint_sha256.as_deref(),
    )?;
    Ok((status, RetryWake::Execution(result)))
}

pub(crate) fn failure_id(
    phase: StageRecoveryPhase,
    run: &str,
    task: &str,
    attempt: &str,
    epoch: Option<u64>,
) -> String {
    let digest = fullmag_session::canonical_json_sha256(&json!([phase, run, task, attempt, epoch]));
    format!("stage-retry-{digest}")
}

fn stale_failure() -> ApiError {
    ApiError::conflict_with_code("stage_recovery_stale", "The current failed stage or its catalog changed. Review the latest failure before retrying.")
}

fn unavailable(message: impl Into<String>) -> ApiError {
    ApiError::with_status_and_code(
        StatusCode::SERVICE_UNAVAILABLE,
        "stage_recovery_evidence_unavailable",
        message,
    )
}

fn store_error(error: anyhow::Error) -> ApiError {
    tracing::warn!(error = %error, "stage recovery evidence unavailable");
    unavailable("Accepted Study recovery evidence is temporarily unavailable.")
}

fn join_error(error: tokio::task::JoinError) -> ApiError {
    store_error(error.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_recovery_uses_only_the_released_current_worker_failure() {
        let fixture = crate::accepted_study_worker::recovered_modal_publication::tests::setup_failed_modal_attempt(false);
        let store = &fixture.store;
        let _read = store.read_transaction().unwrap();
        let catalog = store.read_run_catalog(&fixture.run_id).unwrap().unwrap();
        let task = catalog.tasks.iter().find(|task| task.task_id == fixture.task_id).unwrap();
        let mut exit = store.list_worker_process_exit_receipts(&fixture.run_id).unwrap()
            .into_iter().find(|receipt| receipt.task_id == task.task_id).unwrap();
        // This fixture represents a legacy wait receipt.
        assert!(exit.termination_evidence.is_none());
        let message = |receipts: &[fullmag_session::FmsWorkerProcessExitReceipt]| {
            execution_failure_message(store, &fixture.run_id, task, receipts)
        };
        assert!(message(&[exit.clone()]).contains("modal completion"));
        exit.failure_reason = Some(format!(
            "worker: RunError: solver failed {} /private/input.py | stdout: private output",
            fixture.lease_token,
        ));
        assert_eq!(message(&[exit.clone()]), "solver failed [redacted lease token] [redacted]");
        let unavailable = message(&[]);
        assert!(unavailable.contains("No verified worker error"));
        for change in 0..5 {
            let mut other = exit.clone();
            match change {
                0 => other.lease_token = "another-lease".into(),
                1 => other.lease_heartbeat_sequence += 1,
                2 => other.stop_requested = true,
                3 => other.attempt_id = "earlier-attempt".into(),
                _ => other.ownership_epoch += 1,
            }
            assert_eq!(message(&[other]), unavailable);
        }
        let mut duplicate = exit.clone();
        duplicate.receipt_id = "another-exit".into();
        assert_eq!(message(&[duplicate, exit]), unavailable);
    }

    #[test]
    fn stage_recovery_worker_error_keeps_the_cause_and_omits_gpu_trace_data() {
        let native_error = concat!(
            "accepted worker failed: execute worker Start: RunError: ",
            "GPU attestation unavailable; native solve error: context identity missing (lease-a)",
            r#"; native GPU evidence: {"operator_state_generation":0}"#
        );
        assert_eq!(
            worker_failure_summary(native_error, "lease-a"),
            "GPU attestation unavailable; native solve error: context identity missing ([redacted lease token])"
        );
        assert_eq!(
            worker_failure_summary("native solver did not converge", "lease-a"),
            "native solver did not converge"
        );
    }

    #[test]
    fn retry_identity_cannot_follow_a_different_run_stage_or_attempt() {
        let id = failure_id(
            StageRecoveryPhase::Execution,
            "run",
            "task",
            "attempt",
            Some(1),
        );
        assert!(TaskId::parse(id.clone()).is_ok());
        assert_eq!(
            id,
            failure_id(
                StageRecoveryPhase::Execution,
                "run",
                "task",
                "attempt",
                Some(1)
            )
        );
        for (phase, run, task, attempt, epoch) in [
            (
                StageRecoveryPhase::Preparation,
                "run",
                "task",
                "attempt",
                Some(1),
            ),
            (
                StageRecoveryPhase::Execution,
                "other",
                "task",
                "attempt",
                Some(1),
            ),
            (
                StageRecoveryPhase::Execution,
                "run",
                "other",
                "attempt",
                Some(1),
            ),
            (
                StageRecoveryPhase::Execution,
                "run",
                "task",
                "other",
                Some(1),
            ),
            (
                StageRecoveryPhase::Execution,
                "run",
                "task",
                "attempt",
                Some(2),
            ),
        ] {
            assert_ne!(id, failure_id(phase, run, task, attempt, epoch));
        }
    }

    #[tokio::test]
    async fn operator_retries_only_the_failed_eigen_stage_and_keeps_relax_output() {
        use axum::{
            body::{to_bytes, Body},
            http::{Method, Request},
            Router,
        };
        use fullmag_session::FmsRunIntent;
        use tower::ServiceExt;

        let fixture = crate::accepted_study_worker::recovered_modal_publication::tests::setup_failed_modal_attempt(false);
        let store = &fixture.store;
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        Arc::get_mut(&mut state).unwrap().submit_store_root = Some(store.root().to_path_buf());
        let scene = SceneDocument {
            revision: 1,
            ..SceneDocument::default()
        };
        let session_epoch = state.current_live_session_epoch.load(Ordering::Acquire);
        let original = store.read_run_intent(&fixture.run_id).unwrap().unwrap();
        let mut specification = original.specification;
        specification["parameters"]["live_workspace"] = json!({
            "api_instance_id": state.request_scope_instance_id,
            "session_id": fixture.session_id,
            "session_epoch": session_epoch,
            "scene_revision": scene.revision,
            "execution_input": crate::live_execution_binding::input_identity(&scene).unwrap(),
        });
        // Install the fixture's live binding before any API operation. The
        // synthetic native receipts and immutable Study inputs retain their IDs.
        let mut intent =
            FmsRunIntent::new(&fixture.run_id, &original.idempotency_key, specification);
        intent.accepted_at = original.accepted_at;
        intent.definition_object_ref = original.definition_object_ref;
        intent.study_object_ref = original.study_object_ref;
        intent.study_catalog_object_ref = original.study_catalog_object_ref;
        intent.asset_object_refs = original.asset_object_refs;
        std::fs::write(
            store
                .root()
                .join("runs")
                .join(&fixture.run_id)
                .join("run_intent.json"),
            serde_json::to_vec(&intent).unwrap(),
        )
        .unwrap();
        {
            let mut current = state.current_live_state.write().await;
            let snapshot = current.as_mut().unwrap();
            snapshot.session.session_id = fixture.session_id.clone();
            snapshot.session.run_id = fixture.run_id.clone();
            snapshot.scene_document = Some(scene);
            snapshot.run = Some(
                serde_json::from_value(json!({
                    "run_id": fixture.run_id, "session_id": fixture.session_id,
                    "status": "failed", "total_steps": 2, "artifact_dir": ""
                }))
                .unwrap(),
            );
        }
        let app = crate::router_v2::build_v2_router().with_state(state.clone());
        async fn request(
            app: &Router,
            method: Method,
            path: &str,
            body: serde_json::Value,
        ) -> (StatusCode, serde_json::Value) {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let value =
                serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap())
                    .unwrap();
            (status, value)
        }
        let get = "/v2/sessions/current/simulation/stage-recovery";
        let post = "/v2/sessions/current/simulation/stage-recovery/retry";
        let before = store.read_run_catalog(&fixture.run_id).unwrap().unwrap();
        let mut completed = before
            .tasks
            .iter()
            .filter(|task| task.lifecycle == FmsTaskLifecycle::Succeeded);
        let relax = completed.next().expect("fixture has a completed Relax");
        assert!(!relax.artifact_ids.is_empty());
        assert!(completed.next().is_none());
        let artifacts = store
            .read_artifact_catalog(&fixture.run_id)
            .unwrap()
            .unwrap();

        let (status, resource) = request(&app, Method::GET, get, json!(null)).await;
        assert_eq!(status, StatusCode::OK, "{resource}");
        let notice = &resource["notice"];
        assert_eq!(notice["stage_id"], fixture.step_id);
        assert_eq!(notice["phase"], "execution");
        assert_eq!(notice["stage_kind"], "eigenmodes");
        assert!(notice.get("checkpoint_sha256").is_none());
        assert_eq!(notice["last_completed_stage_kind"], "relax");
        assert_eq!(notice["can_retry"], true);
        assert!(notice["message"]
            .as_str()
            .unwrap()
            .contains("modal completion"));
        assert!(!resource.to_string().contains(&fixture.lease_token));

        let retry = |revision| {
            json!({
                "run_id": fixture.run_id, "failure_id": notice["failure_id"],
                "expected_catalog_revision": revision,
            })
        };
        let mut forged = retry(before.revision);
        forged["resume_checkpoint_sha256"] = json!("f".repeat(64));
        assert_eq!(
            request(&app, Method::POST, post, forged.clone()).await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            request(&app, Method::POST, post, retry(before.revision + 1))
                .await
                .0,
            StatusCode::CONFLICT
        );
        assert!(store
            .list_retry_decisions(&fixture.run_id)
            .unwrap()
            .is_empty());
        let (status, acknowledgement) =
            request(&app, Method::POST, post, retry(before.revision)).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{acknowledgement}");
        let after = store.read_run_catalog(&fixture.run_id).unwrap().unwrap();
        let queued = after
            .tasks
            .iter()
            .find(|task| task.task_id == fixture.task_id)
            .unwrap();
        assert_eq!(queued.lifecycle, FmsTaskLifecycle::Queued);
        assert!(queued.attempt_id.is_none());
        assert_eq!(
            after
                .tasks
                .iter()
                .find(|task| task.task_id == relax.task_id),
            Some(relax)
        );
        assert_eq!(
            store.read_artifact_catalog(&fixture.run_id).unwrap(),
            Some(artifacts)
        );

        let (status, replay) = request(&app, Method::POST, post, retry(before.revision)).await;
        assert_eq!(status, StatusCode::OK, "{replay}");
        assert_eq!(replay["disposition"], "replayed");
        assert_eq!(
            request(&app, Method::POST, post, forged).await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(
            store.list_retry_decisions(&fixture.run_id).unwrap().len(),
            1
        );
        let (status, recovered) = request(&app, Method::GET, get, json!(null)).await;
        assert_eq!(status, StatusCode::OK, "{recovered}");
        assert!(recovered.get("notice").is_none());

        // A historical preparation exit for the completed producer triggers
        // the recovery scan, but cannot authorize another retry or require EX.
        let historical = fullmag_session::FmsPreparationProcessExitReceipt {
            schema_version: fullmag_session::FMS_PREPARATION_PROCESS_EXIT_RECEIPT_SCHEMA.into(),
            receipt_id: "prep-exit-old".into(),
            run_id: fixture.run_id.clone(),
            task_id: relax.task_id.clone(),
            preparation_attempt_id: "prep-attempt-r0-old".into(),
            resource_id: "cpu-old".into(),
            lease_token: "prep-lease-old".into(),
            lease_heartbeat_sequence: 0,
            process_id: 42,
            process_start_token: None,
            status_success: false,
            exit_code: Some(1),
            timed_out: false,
            failure_reason: Some("old preparation".into()),
            observed_at: chrono::Utc::now(),
        };
        let path = store.root().join(historical.relative_path().unwrap());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_vec(&historical).unwrap()).unwrap();
        let owner = store.root().join("WRITER.owner.json");
        let before = std::fs::read(&owner).unwrap();
        let _reader = store.read_transaction().unwrap();
        let (status, observed) = request(&app, Method::GET, get, json!(null)).await;
        assert_eq!(status, StatusCode::OK, "{observed}");
        assert!(observed.get("notice").is_none());
        assert_eq!(std::fs::read(&owner).unwrap(), before);
    }
}
