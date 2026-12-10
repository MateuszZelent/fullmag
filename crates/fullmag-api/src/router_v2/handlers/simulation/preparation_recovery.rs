//! Exact retry authorization for a finalized, pre-claim accepted preparation failure.
//!
//! This module only observes durable preparation proofs and writes the existing
//! immutable retry decision. It does not claim a solver task or release the
//! accepted-run Solve gate.

use fullmag_runtime_control::AcceptedStudySnapshot;
use fullmag_session::{
    FMS_PREPARATION_RETRY_DECISION_SCHEMA, FmsPreparationRetryDecision, FmsRunCatalog,
    PreparationRetryDecisionCommitDisposition, SessionStore,
};
use serde_json::{Value, json};

use crate::error::ApiError;
use crate::schemas::stage_recovery::StageRecoveryPhase;
use crate::types::{AppState, CurrentLiveRequestContext};

const LIVE_PREPARATION_RETRY_REASON: &str =
    "operator approved preparation retry from current live stage recovery";

#[derive(Debug, Clone)]
pub(crate) struct PreparationRetryAction {
    pub failure_id: String,
    pub step_id: String,
    pub task_id: String,
    pub failed_preparation_attempt_id: String,
    pub decision: FmsPreparationRetryDecision,
}

#[derive(Debug, Clone)]
pub(crate) struct PreparationRecovery {
    pub step_id: String,
    pub task_id: String,
    pub preparation_attempt_id: String,
    pub message: String,
    pub unavailable_reason: Option<String>,
    pub retry_action: Option<PreparationRetryAction>,
}

/// Observe one exact finalized preparation failure among dependency-ready
/// accepted Study steps. The caller holds the store writer transaction, which
/// fences the catalog and retry-history reads as one recovery observation.
pub(crate) fn find_preparation_recovery(
    store: &SessionStore,
    run_id: &str,
    accepted_study: &AcceptedStudySnapshot,
    catalog: &FmsRunCatalog,
) -> Result<Option<PreparationRecovery>, ApiError> {
    validate_recovery_snapshot(store, run_id, accepted_study, catalog)?;
    let typed_run_id = fullmag_application::RunId::parse(run_id.to_owned()).map_err(|error| {
        ApiError::bad_request(format!("stage recovery run id is invalid: {error}"))
    })?;

    for step in accepted_study.lowered.steps.iter().filter(|step| {
        step.enabled && matches!(step.status, fullmag_plan::StudyStepLoweringStatus::Planned)
    }) {
        let is_frontier =
            fullmag_runtime_control::accepted_run_step_is_preparation_frontier_from_snapshot(
                store,
                &typed_run_id,
                &step.step_id,
                accepted_study,
            )
            .map_err(|error| {
                ApiError::conflict_with_code(
                    "stage_recovery_preparation_frontier_invalid",
                    format!("accepted preparation frontier validation failed: {error:#}"),
                )
            })?;
        if !is_frontier {
            continue;
        }

        let task_id =
            fullmag_session::task_id_for_study_step(run_id, &step.step_id).map_err(|error| {
                ApiError::conflict_with_code(
                    "stage_recovery_preparation_task_invalid",
                    format!("accepted preparation task identity is invalid: {error}"),
                )
            })?;
        let Some(task) = catalog.tasks.iter().find(|task| task.task_id == task_id) else {
            return Err(ApiError::conflict_with_code(
                "stage_recovery_preparation_task_missing",
                format!("accepted preparation task `{task_id}` is missing from its catalog"),
            ));
        };
        let input_fingerprint = fullmag_application::study_task_input_fingerprint(
            &accepted_study.run.specification,
            step,
        )
        .map_err(|error| {
            ApiError::conflict_with_code(
                "stage_recovery_preparation_inputs_invalid",
                format!("accepted preparation inputs are invalid: {error:#}"),
            )
        })?;
        let planned_inputs = std::collections::BTreeMap::from([(
            task_id.clone(),
            (step.step_id.clone(), input_fingerprint),
        )]);
        let failure = crate::development_accepted_restore::load_task_preparation_failure(
            store,
            run_id,
            task,
            &planned_inputs,
        )
        .map_err(|error| {
            ApiError::conflict_with_code(
                "stage_recovery_preparation_proof_invalid",
                format!("finalized preparation failure proof is invalid: {error:#}"),
            )
        })?;
        let Some(failure) = failure else {
            continue;
        };

        let preparation_attempt_id = required_failure_string(
            &failure,
            "preparation_attempt_id",
            "finalized preparation failure is missing its attempt identity",
        )?
        .to_owned();
        let message = failure
            .get("error")
            .and_then(Value::as_str)
            .filter(|message| !message.trim().is_empty())
            .unwrap_or("native preparation failed")
            .to_owned();
        let failure_id = super::stage_recovery::failure_id(
            StageRecoveryPhase::Preparation,
            run_id,
            &task_id,
            &preparation_attempt_id,
            None,
        );
        let (retry_action, unavailable_reason) = build_retry_action(
            store,
            run_id,
            &task_id,
            &step.step_id,
            &preparation_attempt_id,
            &failure_id,
        )?;

        return Ok(Some(PreparationRecovery {
            step_id: step.step_id.clone(),
            task_id,
            preparation_attempt_id,
            message,
            unavailable_reason,
            retry_action,
        }));
    }
    Ok(None)
}

/// Reconstruct the exact action for a retry whose response may have been lost.
/// This works after the failure notice clears because the durable decision is
/// keyed by the original failed preparation attempt.
pub(crate) fn replay_preparation_retry(
    store: &SessionStore,
    run_id: &str,
    failure_id: &str,
    accepted_study: &AcceptedStudySnapshot,
    catalog: &FmsRunCatalog,
) -> Result<Option<PreparationRetryAction>, ApiError> {
    validate_recovery_snapshot(store, run_id, accepted_study, catalog)?;
    let decisions = store
        .list_preparation_retry_decisions(run_id)
        .map_err(|error| {
            ApiError::conflict_with_code(
                "stage_recovery_retry_history_invalid",
                format!("preparation retry history cannot be read: {error:#}"),
            )
        })?;
    let mut matched = None;
    for decision in decisions {
        if decision.run_id != run_id {
            continue;
        }
        let Some(step) = accepted_study.lowered.steps.iter().find(|step| {
            fullmag_session::task_id_for_study_step(run_id, &step.step_id)
                .is_ok_and(|task_id| task_id == decision.task_id)
                && step.enabled
                && matches!(step.status, fullmag_plan::StudyStepLoweringStatus::Planned)
        }) else {
            continue;
        };
        if !catalog
            .tasks
            .iter()
            .any(|task| task.task_id == decision.task_id)
        {
            continue;
        }
        let expected_failure_id = super::stage_recovery::failure_id(
            StageRecoveryPhase::Preparation,
            run_id,
            &decision.task_id,
            &decision.failed_preparation_attempt_id,
            None,
        );
        if expected_failure_id != failure_id {
            continue;
        }
        decision.validate().map_err(|error| {
            ApiError::conflict_with_code(
                "stage_recovery_retry_history_invalid",
                format!("durable preparation retry decision is invalid: {error:#}"),
            )
        })?;
        if matched.is_some() {
            return Err(ApiError::conflict_with_code(
                "stage_recovery_retry_history_invalid",
                "more than one durable retry decision matches the preparation failure id",
            ));
        }
        matched = Some(PreparationRetryAction {
            failure_id: expected_failure_id,
            step_id: step.step_id.clone(),
            task_id: decision.task_id.clone(),
            failed_preparation_attempt_id: decision.failed_preparation_attempt_id.clone(),
            decision,
        });
    }
    Ok(matched)
}

/// Commit the exact UI-authorized decision. The store revalidates the failed
/// exit, released lease, catalog task and monotonic retry history atomically.
pub(crate) fn commit_preparation_retry(
    store: &SessionStore,
    action: &PreparationRetryAction,
    requested_failure_id: &str,
) -> Result<PreparationRetryDecisionCommitDisposition, ApiError> {
    validate_retry_action(action, requested_failure_id)?;
    fullmag_runtime_control::retry_store_writer_busy(|| {
        store.commit_preparation_retry_decision(&action.decision)
    })
    .map_err(|error| {
        ApiError::conflict_with_code(
            "stage_recovery_retry_rejected",
            format!("durable preparation retry was rejected: {error:#}"),
        )
    })
}

/// Continue publication after the caller has released the live-session
/// transition. Only the exact accepted run and retried step are considered;
/// this continuation never releases Solve or starts a solver.
pub(crate) async fn continue_preparation_retry(
    state: std::sync::Arc<AppState>,
    context: CurrentLiveRequestContext,
    action: PreparationRetryAction,
) -> Result<(), ApiError> {
    validate_retry_action(&action, &action.failure_id)?;
    let result = crate::live_scene_preparation::publish_accepted_preparation_for_retry(
        &state,
        &context,
        &action.step_id,
        &action.decision,
    )
    .await;

    if let Err(error) = &result {
        crate::live_scene_preparation::publish_preparation_retry_failure(
            &state,
            &context,
            &action.decision.run_id,
            &action.step_id,
            &action.task_id,
            &action.failed_preparation_attempt_id,
            &action.decision.decision_id,
            action.decision.retry_sequence,
            error,
        )
        .await;
    }
    result
}

fn validate_recovery_snapshot(
    store: &SessionStore,
    run_id: &str,
    accepted_study: &AcceptedStudySnapshot,
    catalog: &FmsRunCatalog,
) -> Result<(), ApiError> {
    if accepted_study.run.specification.run_id.as_str() != run_id || catalog.run_id != run_id {
        return Err(ApiError::conflict_with_code(
            "stage_recovery_run_identity_mismatch",
            "accepted Study and task catalog do not belong to the requested run",
        ));
    }
    catalog.validate().map_err(|error| {
        ApiError::conflict_with_code(
            "stage_recovery_catalog_invalid",
            format!("accepted run catalog is invalid: {error:#}"),
        )
    })?;
    if store
        .read_run_intent(run_id)
        .map_err(|error| {
            ApiError::conflict_with_code(
                "stage_recovery_run_intent_invalid",
                format!("accepted RunIntent cannot be read: {error:#}"),
            )
        })?
        .as_ref()
        != Some(&accepted_study.run.intent)
    {
        return Err(ApiError::conflict_with_code(
            "stage_recovery_run_intent_changed",
            "accepted RunIntent changed during stage recovery observation",
        ));
    }
    if store
        .read_run_catalog(run_id)
        .map_err(|error| {
            ApiError::conflict_with_code(
                "stage_recovery_catalog_invalid",
                format!("accepted run catalog cannot be read: {error:#}"),
            )
        })?
        .as_ref()
        != Some(catalog)
    {
        return Err(ApiError::conflict_with_code(
            "stage_recovery_catalog_changed",
            "accepted run catalog changed during stage recovery observation",
        ));
    }
    Ok(())
}

fn build_retry_action(
    store: &SessionStore,
    run_id: &str,
    task_id: &str,
    step_id: &str,
    failed_attempt_id: &str,
    failure_id: &str,
) -> Result<(Option<PreparationRetryAction>, Option<String>), ApiError> {
    let mut prior = store
        .list_preparation_retry_decisions(run_id)
        .map_err(|error| {
            ApiError::conflict_with_code(
                "stage_recovery_retry_history_invalid",
                format!("preparation retry history cannot be read: {error:#}"),
            )
        })?
        .into_iter()
        .filter(|decision| decision.task_id == task_id)
        .collect::<Vec<_>>();
    prior.sort_by_key(|decision| decision.retry_sequence);
    let next_retry_sequence = u32::try_from(prior.len())
        .ok()
        .and_then(|sequence| sequence.checked_add(1))
        .ok_or_else(|| {
            ApiError::conflict_with_code(
                "stage_recovery_retry_history_invalid",
                "preparation retry sequence is exhausted",
            )
        })?;
    let max_attempts = prior
        .first()
        .map(|decision| decision.max_attempts)
        // A live UI action is explicit and each additional attempt still
        // requires a separate operator decision. Use the largest representable
        // total-attempt limit instead of imposing an undocumented quota.
        .unwrap_or(u32::MAX);
    if prior
        .iter()
        .any(|decision| decision.max_attempts != max_attempts)
    {
        return Err(ApiError::conflict_with_code(
            "stage_recovery_retry_history_invalid",
            "preparation retry history changes its fixed max-attempts policy",
        ));
    }
    if next_retry_sequence >= max_attempts {
        return Ok((
            None,
            Some(format!(
                "The durable preparation retry limit of {max_attempts} total attempts has been reached."
            )),
        ));
    }
    let decision_id = deterministic_decision_id(
        run_id,
        task_id,
        failed_attempt_id,
        next_retry_sequence,
        max_attempts,
        LIVE_PREPARATION_RETRY_REASON,
    );
    let decision = FmsPreparationRetryDecision {
        schema_version: FMS_PREPARATION_RETRY_DECISION_SCHEMA.into(),
        decision_id,
        run_id: run_id.to_owned(),
        task_id: task_id.to_owned(),
        failed_preparation_attempt_id: failed_attempt_id.to_owned(),
        retry_sequence: next_retry_sequence,
        max_attempts,
        reason: LIVE_PREPARATION_RETRY_REASON.to_owned(),
        created_at: chrono::Utc::now(),
    };
    decision.validate().map_err(|error| {
        ApiError::conflict_with_code(
            "stage_recovery_retry_action_invalid",
            format!("preparation retry action is invalid: {error:#}"),
        )
    })?;
    Ok((
        Some(PreparationRetryAction {
            failure_id: failure_id.to_owned(),
            step_id: step_id.to_owned(),
            task_id: task_id.to_owned(),
            failed_preparation_attempt_id: failed_attempt_id.to_owned(),
            decision,
        }),
        None,
    ))
}

fn deterministic_decision_id(
    run_id: &str,
    task_id: &str,
    failed_attempt_id: &str,
    retry_sequence: u32,
    max_attempts: u32,
    reason: &str,
) -> String {
    let payload = serde_json::to_vec(&json!({
        "run_id": run_id,
        "task_id": task_id,
        "failed_preparation_attempt_id": failed_attempt_id,
        "retry_sequence": retry_sequence,
        "max_attempts": max_attempts,
        "reason": reason,
    }))
    .expect("serializing a fixed preparation retry payload cannot fail");
    let digest = fullmag_session::hex_sha256(&payload);
    format!("prep-retry-{retry_sequence}-{}", &digest[..32])
}

fn validate_retry_action(
    action: &PreparationRetryAction,
    requested_failure_id: &str,
) -> Result<(), ApiError> {
    let derived_task_id =
        fullmag_session::task_id_for_study_step(&action.decision.run_id, &action.step_id).map_err(
            |error| {
                ApiError::conflict_with_code(
                    "stage_recovery_retry_identity_mismatch",
                    format!("preparation retry step identity is invalid: {error}"),
                )
            },
        )?;
    let expected_failure_id = super::stage_recovery::failure_id(
        StageRecoveryPhase::Preparation,
        &action.decision.run_id,
        &action.task_id,
        &action.failed_preparation_attempt_id,
        None,
    );
    if action.failure_id != requested_failure_id
        || expected_failure_id != requested_failure_id
        || derived_task_id != action.task_id
        || action.decision.task_id != action.task_id
        || action.decision.failed_preparation_attempt_id != action.failed_preparation_attempt_id
    {
        return Err(ApiError::conflict_with_code(
            "stage_recovery_retry_identity_mismatch",
            "preparation retry action does not match the requested exact failure",
        ));
    }
    action.decision.validate().map_err(|error| {
        ApiError::conflict_with_code(
            "stage_recovery_retry_action_invalid",
            format!("preparation retry action is invalid: {error:#}"),
        )
    })
}

fn required_failure_string<'a>(
    failure: &'a Value,
    field: &str,
    message: &str,
) -> Result<&'a str, ApiError> {
    failure
        .get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            ApiError::conflict_with_code("stage_recovery_preparation_proof_invalid", message)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_action_is_bound_to_the_exact_preparation_failure() {
        let run_id = "run-recovery";
        let step_id = "step-recovery";
        let task_id = fullmag_session::task_id_for_study_step(run_id, step_id).unwrap();
        let attempt_id = "prep-attempt-r0-failed";
        let failure_id = super::super::stage_recovery::failure_id(
            StageRecoveryPhase::Preparation,
            run_id,
            &task_id,
            attempt_id,
            None,
        );
        let decision = FmsPreparationRetryDecision {
            schema_version: FMS_PREPARATION_RETRY_DECISION_SCHEMA.into(),
            decision_id: "prep-retry-first".into(),
            run_id: run_id.into(),
            task_id: task_id.clone(),
            failed_preparation_attempt_id: attempt_id.into(),
            retry_sequence: 1,
            // Every retry still requires another explicit UI action.
            max_attempts: u32::MAX,
            reason: LIVE_PREPARATION_RETRY_REASON.into(),
            created_at: chrono::Utc::now(),
        };
        let action = PreparationRetryAction {
            failure_id: failure_id.clone(),
            step_id: step_id.into(),
            task_id,
            failed_preparation_attempt_id: attempt_id.into(),
            decision,
        };

        assert!(validate_retry_action(&action, &failure_id).is_ok());
        assert!(validate_retry_action(&action, "stage-retry-other").is_err());
    }
}
