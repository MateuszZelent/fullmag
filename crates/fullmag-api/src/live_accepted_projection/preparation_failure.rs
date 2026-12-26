//! Projection of a failed native preparation attempt. The accepted task and
//! its Compute command remain eligible for the existing explicit retry.

use anyhow::{Context, Result};
use fullmag_session::{FmsResourceLeaseState, FmsRunCatalog, FmsTaskLifecycle, FmsTaskReadiness, SessionStore};

use super::{ApiError, SessionStateResponse};
use crate::types::{SimulationPreparationSnapshot, StageExecutionState, StageLifecycleState};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FailureKey {
    task_id: String,
    attempt_id: String,
    receipt_id: String,
}

/// Called under the short shared catalog fence. A process exit and its retry
/// decision are separate durable records. Neither advances the task catalog.
pub(super) fn candidate(store: &SessionStore, catalog: &FmsRunCatalog) -> Result<Option<FailureKey>> {
    let blocked = |task: &fullmag_session::FmsTaskCatalogEntry| {
        task.lifecycle == FmsTaskLifecycle::Accepted
            && matches!(&task.readiness, FmsTaskReadiness::Blocked { reason }
                if reason == fullmag_session::FMS_TASK_AWAITING_PREPARATION_REASON)
    };
    if !catalog.tasks.iter().any(blocked) {
        return Ok(None);
    }
    let exits = store.list_preparation_process_exit_receipts(&catalog.run_id)?;
    if !exits.iter().any(|exit| !exit.status_success) {
        return Ok(None);
    }
    let decisions = store.list_preparation_retry_decisions(&catalog.run_id)?;
    for task in catalog.tasks.iter().filter(|task| blocked(task)) {
        for exit in exits.iter().filter(|exit| !exit.status_success && exit.task_id == task.task_id) {
            if decisions.iter().any(|decision| decision.task_id == task.task_id
                && decision.failed_preparation_attempt_id == exit.preparation_attempt_id) {
                continue;
            }
            // The supervisor writes its exit before releasing the exact lease.
            let lease = store.read_preparation_resource_lease(
                &catalog.run_id, &exit.resource_id, &exit.lease_token,
            )?.context("preparation exit has no durable lease")?;
            if lease.state == FmsResourceLeaseState::Active {
                exit.validate_for_lease(&lease)?;
                continue;
            }
            return Ok(Some(FailureKey {
                task_id: task.task_id.clone(),
                attempt_id: exit.preparation_attempt_id.clone(),
                receipt_id: exit.receipt_id.clone(),
            }));
        }
    }
    Ok(None)
}

pub(super) fn project(
    store: &SessionStore,
    catalog: &FmsRunCatalog,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    key: &FailureKey,
    execution: &mut StageExecutionState,
) -> Result<SimulationPreparationSnapshot> {
    let step = accepted.lowered.steps.iter().find(|step| {
        step.enabled && matches!(step.status, fullmag_plan::StudyStepLoweringStatus::Planned)
            && fullmag_session::task_id_for_study_step(&catalog.run_id, &step.step_id)
                .is_ok_and(|id| id == key.task_id)
    }).context("failed preparation is not a planned step")?;
    let task = catalog.tasks.iter().find(|task| task.task_id == key.task_id)
        .context("failed preparation task disappeared")?;
    let inputs = std::collections::BTreeMap::from([(
        key.task_id.clone(),
        (step.step_id.clone(), fullmag_application::study_task_input_fingerprint(
            &accepted.run.specification, step,
        )?),
    )]);
    let failure = {
        let _read = store.read_transaction()?;
        anyhow::ensure!(store.read_run_intent(&catalog.run_id)?.as_ref() == Some(&accepted.run.intent)
            && store.read_run_catalog(&catalog.run_id)?.as_ref() == Some(catalog),
            "accepted Study changed during preparation projection");
        crate::development_accepted_restore::load_task_preparation_failure(
            store, &catalog.run_id, task, &inputs,
        )?.context("preparation failure is no longer current")?
    };
    anyhow::ensure!(failure["preparation_attempt_id"].as_str() == Some(key.attempt_id.as_str())
        && failure["exit_receipt_id"].as_str() == Some(key.receipt_id.as_str()),
        "preparation failure identity changed during projection");
    let stage = execution.stages.iter_mut()
        .find(|stage| stage.stage_id.as_deref() == Some(step.step_id.as_str()))
        .context("failed preparation has no matching live stage")?;
    anyhow::ensure!(stage.status == StageLifecycleState::Pending,
        "preparation failure cannot replace an executing or finished stage");
    let reason = failure["error"].as_str().context("missing preparation failure diagnostic")?;
    stage.status = StageLifecycleState::Failed;
    stage.state_transition_reason = Some(format!(
        "Preparation failed: {}", reason.chars().take(768).collect::<String>(),
    ));
    execution.stage_statuses = execution.stages.iter().map(|stage| stage.status).collect();
    let mut preparation = crate::development_accepted_restore::restored_preparation_failure_snapshot(
        &serde_json::json!({"failures": [failure]}),
    )?;
    if let Some(diagnostic) = &mut preparation.failure {
        diagnostic.summary = format!(
            "Preparation failed for stage {}. See stage recovery for the recorded attempt.",
            step.step_id,
        );
    }
    Ok(preparation)
}

pub(super) fn install(
    next: &mut SessionStateResponse,
    preparation: Option<SimulationPreparationSnapshot>,
    previous: Option<&FailureKey>,
) -> bool {
    if preparation.is_none() && !previous.is_some_and(|key| {
        next.simulation_preparation.as_ref().is_some_and(|current| {
            current.preparation_id == key.attempt_id && current.status == "failed"
                && current.failure.as_ref().is_some_and(|failure| {
                    failure.error_code == "accepted_preparation_process_failed"
                })
        })
    }) {
        return false;
    }
    let revision = next.simulation_preparation.as_ref().map_or(0, |current| current.revision)
        .max(next.simulation_preparation_revision).saturating_add(1);
    next.simulation_preparation = preparation.map(|mut observed| {
        observed.revision = revision;
        observed
    });
    next.simulation_preparation_revision = revision;
    true
}

/// Recheck the sidecar identity immediately before publication. A retry can
/// arrive after the initial read while the rest of the projection is built.
pub(super) async fn publication_fence(
    root: std::path::PathBuf, run_id: String, revision: u64, expected: Option<FailureKey>,
) -> Result<fullmag_session::ReadTransaction, ApiError> {
    tokio::task::spawn_blocking(move || -> Result<_> {
        let store = SessionStore::open_existing(root)?;
        let read = store.read_transaction()?;
        let catalog = store.read_run_catalog(&run_id)?.context("missing preparation catalog")?;
        anyhow::ensure!(catalog.revision == revision && candidate(&store, &catalog)? == expected,
            "preparation attempt changed before publication");
        Ok(read)
    }).await.map_err(|error| ApiError::internal(format!("preparation read failed: {error}")))?
        .map_err(|error| ApiError::conflict_with_code(
            "accepted_projection_store_pending", format!("recheck preparation attempt: {error:#}"),
        ))
}
