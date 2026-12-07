//! Durable modal CPU execution on the shared accepted worker lifecycle.

use super::*;
use crate::accepted_fem_modal_worker as adapter;

pub(crate) fn execute(
    store: &SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    start: &fullmag_application::WorkerCommandEnvelope,
    step: &AcceptedWorkerStep,
    study_step: &fullmag_authoring::StudyStep,
    case_id: &str,
    interrupt: Option<&AtomicBool>,
) -> Result<AcceptedRunnerExecution> {
    let identity = worker_execution_receipt_identity(start, step, case_id)?;
    let runtime = resolve_accepted_fem_runtime(store, step)?;
    let session_id = accepted
        .run
        .specification
        .parameters
        .pointer("/live_workspace/session_id")
        .and_then(serde_json::Value::as_str)
        .context("accepted FEM modal result needs its immutable Live session binding")?;
    let artifact_identity = fullmag_runner::eigen::FrequencyDomainArtifactIdentity::try_new(
        session_id,
        step.claim.run_id.as_str(),
        &step.step_id,
        format!(
            "runtime:modal:{}:epoch-{}",
            step.claim.attempt_id.as_str(),
            step.claim.ownership_epoch.value(),
        ),
    )?;
    let prepared = adapter::prepare(
        store,
        accepted,
        step,
        study_step,
        case_id,
        &runtime,
        artifact_identity,
    )?;
    let recover = |attempt: PathBuf| -> Result<AcceptedRunnerExecution> {
        let current = retry_worker_claim_store_busy(
            store,
            step.claim.run_id.as_str(),
            step.claim.task_id.as_str(),
            || {
                fullmag_runtime_control::load_current_task_claim(
                    store,
                    &step.claim.run_id,
                    step.claim.task_id.as_str(),
                )
            },
        )?;
        if !step.claim.is_same_or_renewed_by(&current) {
            bail!("FEM modal recovery belongs to a stale claim");
        }
        refuse_known_prelaunch_failure(&attempt, &identity)?;
        let result = recover_completed_worker_execution(
            store,
            &attempt,
            &identity,
            &study_step.outputs,
            prepared.storage_bytes,
            None,
            None,
        )?;
        if result.accepted_state_ref.is_some()
            || result.observation_source.is_some()
            || result.terminal_stats.is_some()
            || result.completion.is_some()
            || result.completed_step_count != prepared.sample_count()
            || result.outputs.len() != 1
        {
            bail!("modal completion cannot carry a magnetic state or an incomplete k path");
        }
        adapter::restore_published_closure(
            &result.outputs[0],
            &prepared,
            &attempt.join("analysis"),
        )?;
        Ok(result)
    };
    match existing_private_attempt_output_dir(store, &step.claim) {
        Ok(attempt) => return recover(attempt),
        Err(error) if is_not_found_error(&error) => {}
        Err(error) => return Err(error).context("inspect accepted FEM modal attempt"),
    }
    crate::accepted_project_storage::AcceptedProjectStorage::preflight(
        &prepared.problem,
        store,
        &step.claim,
        &step.step_id,
    )?;
    if prepared
        .problem
        .problem_meta
        .runtime_metadata
        .contains_key("output_storage")
    {
        crate::accepted_project_storage::AcceptedProjectStorage::preflight_capacity(
            &prepared.problem,
            store,
            &step.step_id,
            prepared.required_free_storage_bytes,
        )
        .with_context(|| {
            format!(
                "FEM modal solve preflight storage check failed: estimated_bytes={}, required_free_storage_bytes={}",
                prepared.estimated_generation_bytes,
                prepared.required_free_storage_bytes,
            )
        })?;
    } else {
        adapter::preflight_storage_capacity(
            prepared.estimated_generation_bytes,
            prepared.required_free_storage_bytes,
            store.root(),
        )?;
    }
    let attempt =
        match retry_store_writer_busy(|| create_private_attempt_output_dir(store, &step.claim)) {
            Ok(path) => path,
            Err(error) => match existing_private_attempt_output_dir(store, &step.claim) {
                Ok(path) => return recover(path),
                Err(_) => return Err(error).context("reserve FEM modal attempt"),
            },
        };
    write_immutable_attempt_receipt(
        &attempt,
        WORKER_EXECUTION_STARTED_RECEIPT,
        &WorkerExecutionStartedReceipt {
            identity: identity.clone(),
        },
    )?;
    let mut storage = prepare_accepted_project_storage(
        &prepared.problem,
        store,
        accepted,
        step,
        &identity,
        &attempt,
    )?;
    let execution: Result<AcceptedRunnerExecution> = (|| {
        let native_root = storage
            .as_ref()
            .map(|storage| storage.data_root())
            .unwrap_or(&attempt);
        let output = adapter::execute(&prepared, native_root, interrupt)?;
        let (status, completed_step_count, outputs) = match output {
            Some(output) => (RunStatus::Completed, prepared.sample_count(), vec![output]),
            None => (RunStatus::Cancelled, 0, Vec::new()),
        };
        if status == RunStatus::Completed {
            if let Some(storage) = &mut storage {
                storage.finish(true, &attempt)?;
            }
            persist_completed_worker_execution(
                store,
                &attempt,
                &identity,
                &study_step.outputs,
                status,
                completed_step_count,
                &outputs,
                None,
                None,
                None,
                None,
            )?;
            adapter::restore_published_closure(&outputs[0], &prepared, &attempt.join("analysis"))?;
        }
        Ok(AcceptedRunnerExecution {
            status,
            completed_step_count,
            outputs,
            attempt_output_dir: attempt.clone(),
            recovered_from_receipt: false,
            accepted_state_ref: None,
            observation_source: None,
            terminal_publication: None,
            terminal_stats: None,
            completion: None,
        })
    })();
    if let Some(storage) = &mut storage {
        match &execution {
            Ok(result) if result.status == RunStatus::Cancelled => {
                storage.note_outcome("cancelled", None)
            }
            Err(error) => storage.note_outcome("failed", Some(format!("{error:#}"))),
            _ => {}
        }
        storage.finish(
            execution
                .as_ref()
                .is_ok_and(|r| r.status == RunStatus::Completed),
            &attempt,
        )?;
    }
    execution
}
