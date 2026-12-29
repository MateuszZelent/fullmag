//! Bind solver checkpoints to the accepted plan, worker attempt and durable
//! operator decision. Neither paths nor a client-supplied step are trusted.
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use fullmag_ir::ExecutionPlanIR;
use fullmag_runner::solver_recovery::{
    self, CheckpointOwner, CheckpointSource, SavedStep, StepRecovery,
};
use fullmag_session::{FmsTaskCatalogEntry, SessionStore};

use super::{WorkerExecutionReceiptIdentity, WorkerExecutionStartedReceipt};

fn owner(identity: &WorkerExecutionReceiptIdentity) -> CheckpointOwner {
    let claim = &identity.claim;
    CheckpointOwner {
        run_id: claim.run_id.as_str().into(),
        task_id: claim.task_id.as_str().into(),
        attempt_id: claim.attempt_id.as_str().into(),
        ownership_epoch: claim.ownership_epoch.value(),
        plan_sha256: identity.plan_fingerprint.clone(),
    }
}

fn read_source(
    store: &SessionStore,
    expected: &CheckpointOwner,
) -> Result<(PathBuf, WorkerExecutionReceiptIdentity)> {
    let path = super::existing_private_attempt_output_dir_for_identity(
        store,
        &expected.run_id,
        &expected.task_id,
        &expected.attempt_id,
        expected.ownership_epoch,
    )?;
    let bytes = fullmag_session::repository_path::read_bounded_regular_file(
        &path,
        super::WORKER_EXECUTION_STARTED_RECEIPT,
        1024 * 1024,
    )?;
    let WorkerExecutionStartedReceipt { identity } = serde_json::from_slice(&bytes)?;
    if identity.schema_version != super::WORKER_EXECUTION_RECEIPT_SCHEMA
        || identity.case_id != super::DEFAULT_ACCEPTED_CASE_ID
        || owner(&identity) != *expected
    {
        bail!("solver checkpoint has no matching accepted Start receipt");
    }
    match std::fs::symlink_metadata(path.join(super::WORKER_EXECUTION_COMPLETED_RECEIPT)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        Ok(_) => bail!("completed execution cannot be resumed"),
    }
    Ok((path, identity))
}

/// Called only after the shared retry gate checked exit, lease and accepted inputs.
/// The previous worker is dead. No store lock is held during payload verification.
pub(crate) fn latest_for_attempt(
    store: &SessionStore,
    run_id: &str,
    task: &FmsTaskCatalogEntry,
    plan: &ExecutionPlanIR,
) -> Result<Option<SavedStep>> {
    let (Some(attempt_id), Some(ownership_epoch)) = (&task.attempt_id, task.ownership_epoch) else {
        return Ok(None);
    };
    let expected = CheckpointOwner {
        run_id: run_id.into(),
        task_id: task.task_id.clone(),
        attempt_id: attempt_id.clone(),
        ownership_epoch,
        plan_sha256: fullmag_session::canonical_json_sha256(&serde_json::to_value(plan)?),
    };
    let (dir, identity) = read_source(store, &expected)?;
    if task.resource_id.as_deref() != Some(identity.claim.lease.resource_id.as_str()) {
        bail!("solver checkpoint resource does not match failed attempt");
    }
    Ok(solver_recovery::latest_with_budget(
        &dir,
        &expected,
        identity.claim.lease.budget.storage_bytes,
    )?)
}

pub(super) fn bind(
    store: &SessionStore,
    directory: &Path,
    identity: &WorkerExecutionReceiptIdentity,
    materialized: &ExecutionPlanIR,
    until_seconds: f64,
    device: &str,
    gpu_uuid: Option<&str>,
) -> Result<StepRecovery> {
    let current = owner(identity);
    let source = if current.ownership_epoch > 1 {
        let mut decisions = store
            .list_retry_decisions(&current.run_id)?
            .into_iter()
            .filter(|decision| {
                decision.task_id == current.task_id
                    && decision.ownership_epoch.checked_add(1) == Some(current.ownership_epoch)
            });
        let prior = decisions.next();
        if decisions.next().is_some() {
            bail!("ambiguous solver checkpoint retry history");
        }
        if let Some(decision) = prior.filter(|item| item.resume_checkpoint_sha256.is_some()) {
            decision.validate()?;
            let previous = CheckpointOwner {
                attempt_id: decision.attempt_id,
                ownership_epoch: decision.ownership_epoch,
                ..current.clone()
            };
            let (directory, old) = read_source(store, &previous)?;
            if old.case_id != identity.case_id || decision.run_id != current.run_id {
                bail!("the selected solver checkpoint belongs to another case");
            }
            Some(CheckpointSource {
                directory,
                owner: previous,
                sha256: decision
                    .resume_checkpoint_sha256
                    .context("missing checkpoint digest")?,
            })
        } else {
            None
        }
    } else {
        None
    };
    // The immutable accepted Plan alone does not bind materialized input state.
    // Exclude ephemeral lease tokens and paths. Include the resolved device.
    let gpu_id = (device == "gpu").then(|| gpu_uuid.unwrap_or(&identity.claim.lease.resource_id));
    use sha2::{Digest, Sha256};

    let mut hash = Sha256::new();
    serde_json::to_writer(
        &mut hash,
        &(materialized, until_seconds.to_bits(), device, gpu_id),
    )?;
    Ok(StepRecovery::new(
        directory.to_owned(),
        current,
        format!("{:x}", hash.finalize()),
        identity.claim.lease.budget.storage_bytes,
        source,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_application::{
        AttemptId, OwnershipEpoch, ResourceBudget, ResourceKind, ResourceLease, RunId, TaskRecord,
    };
    use fullmag_runner::{DisplaySelectionState, LiveFieldCadence, StepAction};
    use fullmag_session::{
        FmsRetryAction, FmsRetryDecision, FmsRetryTrigger, FmsRunCatalog, FmsTaskLifecycle,
        FmsTaskReadiness,
    };

    #[test]
    fn stage_recovery_binds_the_selected_step_to_the_next_worker() -> Result<()> {
        const CHILD_DIR: &str = "FULLMAG_TEST_ACCEPTED_RECOVERY_CHILD_DIR";
        const CHILD_STORE: &str = "FULLMAG_TEST_ACCEPTED_RECOVERY_CHILD_STORE";
        let child_dir = std::env::var_os(CHILD_DIR).map(PathBuf::from);
        let tmp = if child_dir.is_none() {
            Some(tempfile::tempdir()?)
        } else {
            None
        };
        let store = match &tmp {
            Some(tmp) => SessionStore::open(tmp.path().join("session"))?,
            None => SessionStore::open_existing(PathBuf::from(
                std::env::var_os(CHILD_STORE).context("missing child session")?,
            ))?,
        };
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        if let fullmag_ir::StudyIR::TimeEvolution { sampling, .. } = &mut problem.study {
            sampling.outputs.clear();
        }
        problem.problem_meta.runtime_metadata.insert(
            "runtime_device_override".into(),
            serde_json::json!({"device":"cpu", "source":"managed_launcher"}),
        );
        let plan = fullmag_plan::plan(&problem)?;
        let horizon = 8e-13;
        let execute =
            |dir: &Path, who: &WorkerExecutionReceiptIdentity, interrupt: bool| -> Result<_> {
                // The child is killed after three steps, long before the default interval.
                let recovery = bind(&store, dir, who, &plan, horizon, "cpu", None)?
                    .with_checkpoint_interval(std::time::Duration::ZERO);
                Ok(fullmag_runner::run_with_accepted_step_recovery(
                    &problem,
                    &plan,
                    None,
                    horizon,
                    dir,
                    dir,
                    LiveFieldCadence::every_n_steps(1),
                    &DisplaySelectionState::default,
                    None,
                    recovery,
                    |update| {
                        if interrupt && update.stats.step >= 3 {
                            // Only the child test process can take this branch.
                            #[cfg(target_os = "linux")]
                            unsafe {
                                libc::kill(libc::getpid(), libc::SIGKILL);
                            }
                            std::process::exit(86)
                        } else {
                            StepAction::Continue
                        }
                    },
                )?)
            };
        if let Some(dir) = child_dir {
            let WorkerExecutionStartedReceipt { identity } = serde_json::from_slice(
                &fullmag_session::repository_path::read_bounded_regular_file(
                    &dir,
                    super::super::WORKER_EXECUTION_STARTED_RECEIPT,
                    1024 * 1024,
                )?,
            )?;
            execute(&dir, &identity, true)?;
            bail!("solver child did not reach the crash boundary");
        }
        let tmp = tmp.context("missing parent fixture")?;
        let mut record = TaskRecord::new(RunId::parse("run-checkpoint")?, "a".repeat(64))?;
        record.queue()?;
        let claim = record.claim(ResourceLease::new(
            "cpu-test",
            ResourceKind::Cpu,
            ResourceBudget {
                cpu_millis: 1000,
                memory_bytes: 1 << 26,
                gpu_memory_bytes: 0,
                storage_bytes: 1 << 26,
            },
        )?)?;
        let mut identity = WorkerExecutionReceiptIdentity {
            schema_version: super::super::WORKER_EXECUTION_RECEIPT_SCHEMA.into(),
            claim,
            start_message_id: "start-checkpoint".into(),
            start_sequence: 1,
            case_id: super::super::DEFAULT_ACCEPTED_CASE_ID.into(),
            plan_fingerprint: fullmag_session::canonical_json_sha256(&serde_json::to_value(&plan)?),
        };
        let prior = owner(&identity);
        let task = FmsTaskCatalogEntry {
            task_id: prior.task_id.clone(),
            input_fingerprint: "a".repeat(64),
            lifecycle: FmsTaskLifecycle::Failed,
            readiness: FmsTaskReadiness::Ready,
            observation: Some(fullmag_session::FmsObservationState::Reconciling),
            attempt_id: Some(prior.attempt_id.clone()),
            ownership_epoch: Some(prior.ownership_epoch),
            resolved_input_fingerprint: None,
            artifact_ids: Vec::new(),
            resource_id: Some(identity.claim.lease.resource_id.clone()),
            coordinator_watermark: None,
            coordinator_genesis: None,
        };
        store.commit_run_catalog(&FmsRunCatalog {
            schema_version: fullmag_session::FMS_RUN_CATALOG_SCHEMA.into(),
            run_id: prior.run_id.clone(),
            revision: 1,
            updated_at: chrono::Utc::now(),
            tasks: vec![task.clone()],
        })?;
        let directory = store
            .root()
            .join("runs")
            .join(&prior.run_id)
            .join("worker-attempts")
            .join(&prior.task_id)
            .join(&prior.attempt_id)
            .join(format!("epoch-{}", prior.ownership_epoch));
        std::fs::create_dir_all(&directory)?;
        super::super::write_immutable_attempt_receipt(
            &directory,
            super::super::WORKER_EXECUTION_STARTED_RECEIPT,
            &WorkerExecutionStartedReceipt {
                identity: identity.clone(),
            },
        )?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", "accepted_study_worker::step_recovery::tests::stage_recovery_binds_the_selected_step_to_the_next_worker", "--nocapture"])
            .env(CHILD_DIR, &directory)
            .env(CHILD_STORE, store.root())
            .status()?;
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(status.signal(), Some(libc::SIGKILL));
        }
        #[cfg(not(target_os = "linux"))]
        assert_eq!(status.code(), Some(86));
        assert!(!directory
            .join(super::super::WORKER_EXECUTION_COMPLETED_RECEIPT)
            .exists());
        let saved =
            latest_for_attempt(&store, &prior.run_id, &task, &plan)?.context("no saved step")?;
        assert!(saved.step > 0 && saved.step < 8);
        let decision = FmsRetryDecision {
            schema_version: fullmag_session::FMS_RETRY_DECISION_SCHEMA.into(),
            decision_id: "resume-selected-step".into(),
            run_id: prior.run_id.clone(),
            task_id: prior.task_id.clone(),
            attempt_id: prior.attempt_id.clone(),
            ownership_epoch: prior.ownership_epoch,
            resume_checkpoint_sha256: Some(saved.sha256.clone()),
            trigger: FmsRetryTrigger::ExplicitOperatorRequest,
            action: FmsRetryAction::Retry,
            reason: "Resume the selected accepted step".into(),
            created_at: chrono::Utc::now(),
        };
        store.commit_retry_decision(&decision)?;
        store.apply_retry_decision(&decision)?;
        identity.claim.attempt_id = AttemptId::parse("resumed-attempt")?;
        identity.claim.ownership_epoch = OwnershipEpoch::new(prior.ownership_epoch + 1)?;
        let next = tmp.path().join("resumed");
        std::fs::create_dir(&next)?;
        let resumed = execute(&next, &identity, false)?;
        let metadata: serde_json::Value =
            serde_json::from_slice(&std::fs::read(next.join("metadata.json"))?)?;
        let origin = &metadata["solver_resume"];
        assert_eq!(origin["previous_attempt_id"], prior.attempt_id);
        assert_eq!(origin["checkpoint_sha256"], saved.sha256);
        assert_eq!(origin["step"], saved.step);
        assert_eq!(origin["time_s"], saved.time_s);
        assert_eq!(origin["earlier_samples_included"], false);
        let baseline_dir = tmp.path().join("uninterrupted");
        std::fs::create_dir(&baseline_dir)?;
        let (_, original_identity) = read_source(&store, &prior)?;
        let baseline = execute(&baseline_dir, &original_identity, false)?;
        let components = |run: &fullmag_runner::RunResult| {
            run.final_magnetization
                .iter()
                .flatten()
                .map(|component| component.to_bits())
                .collect::<Vec<_>>()
        };
        assert!(!baseline.final_magnetization.is_empty());
        assert_eq!(components(&resumed), components(&baseline));
        let original: serde_json::Value =
            serde_json::from_slice(&std::fs::read(baseline_dir.join("metadata.json"))?)?;
        assert!(original.get("solver_resume").is_none());
        assert!(resumed.steps.iter().all(|s| s.step >= saved.step));
        assert_eq!(
            resumed.steps.last().context("missing terminal step")?.step,
            8
        );
        assert_eq!(
            latest_for_attempt(&store, &prior.run_id, &task, &plan)?
                .unwrap()
                .sha256,
            saved.sha256
        );
        Ok(())
    }
}
