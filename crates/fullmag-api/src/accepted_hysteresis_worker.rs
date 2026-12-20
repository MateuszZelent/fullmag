use anyhow::{bail, Context, Result};
use fullmag_application::PreparationBinding;
use fullmag_authoring::StudyOutputPort;
use fullmag_quantities::{accepted_state_digests, AcceptedPrimaryCarrier, ObservationClock};
use fullmag_runner::{AcceptedStateGeneration, AcceptedStateId, AcceptedStateRef, RunStatus, StageFemMeshAsset, StepAction};
use fullmag_runtime_control::{AcceptedStudySnapshot, AcceptedWorkerStep};
use fullmag_session::SessionStore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// RAII guard that sets `FULLMAG_HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO=1`
/// for the duration of an accepted hysteresis worker execution so CAS-pinned
/// accepted runs cannot be silently mutated by `restart_auto`, restoring the
/// previous environment value cleanly on drop.
struct DisableSupervisorRestartAutoGuard {
    previous: Option<OsString>,
}

impl DisableSupervisorRestartAutoGuard {
    fn activate() -> Self {
        let key = fullmag_runner::hysteresis_supervisor::HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO_ENV;
        let previous = std::env::var_os(key);
        std::env::set_var(key, "1");
        Self { previous }
    }
}

impl Drop for DisableSupervisorRestartAutoGuard {
    fn drop(&mut self) {
        let key = fullmag_runner::hysteresis_supervisor::HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO_ENV;
        match self.previous.take() {
            Some(prev) => std::env::set_var(key, prev),
            None => std::env::remove_var(key),
        }
    }
}

use super::{
    accepted_fdm_execution_precision, collect_runner_study_outputs,
    create_private_attempt_output_dir, existing_private_attempt_output_dir,
    has_inactive_time_dependent_slonczewski, is_not_found_error, materialize_resolved_study_inputs,
    persist_completed_worker_execution, prepare_accepted_project_storage,
    read_explicit_runner_artifact, recover_completed_worker_execution,
    refuse_known_prelaunch_failure, resolve_accepted_fem_runtime, retry_store_writer_busy,
    retry_worker_claim_store_busy, scalar_history, terminal_stats_is_recordable,
    validate_accepted_worker_parameters, worker_execution_receipt_identity,
    write_immutable_attempt_receipt, write_live_file_atomically, AcceptedLiveObservationWriter,
    AcceptedRunnerExecution, WorkerExecutionReceiptIdentity, WorkerExecutionStartedReceipt,
    RUNNER_FINAL_STATE_FILE, WORKER_EXECUTION_STARTED_RECEIPT,
};

pub(crate) const HYSTERESIS_ACCEPTED_STATE_SNAPSHOT_FILE: &str =
    "hysteresis_accepted_state.v1.json";
const HYSTERESIS_ACCEPTED_STATE_SNAPSHOT_SCHEMA: &str =
    "fullmag.hysteresis.accepted-state-snapshot.v1";
const HYSTERESIS_TERMINAL_CARRIER_ID: &str = "hysteresis.terminal-magnetization-f64be.v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HysteresisAcceptedStateSnapshotV1 {
    schema_version: String,
    realization: String,
    clock: ObservationClock,
    magnetization_digest: String,
    clock_digest: String,
    state_digest: String,
    accepted_state_ref: AcceptedStateRef,
}

fn magnetization_digest_f64be(values: &[[f64; 3]]) -> Result<String> {
    if values.is_empty() {
        bail!("hysteresis terminal magnetization must not be empty");
    }
    let mut hasher = Sha256::new();
    for sample in values {
        for component in sample {
            if !component.is_finite() {
                bail!("hysteresis terminal magnetization contains non-finite component");
            }
            let canonical = if *component == 0.0 { 0.0 } else { *component };
            hasher.update(canonical.to_bits().to_be_bytes());
        }
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

fn build_hysteresis_accepted_state_snapshot(
    accepted_step: &AcceptedWorkerStep,
    realization: &str,
    clock: ObservationClock,
    magnetization: &[[f64; 3]],
) -> Result<HysteresisAcceptedStateSnapshotV1> {
    let magnetization_digest = magnetization_digest_f64be(magnetization)?;
    let digests = accepted_state_digests(
        clock,
        &[AcceptedPrimaryCarrier {
            carrier_id: HYSTERESIS_TERMINAL_CARRIER_ID,
            canonical_bytes: magnetization_digest.as_bytes(),
        }],
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let plan_digest = format!(
        "sha256:{}",
        fullmag_session::canonical_json_sha256(&serde_json::json!({
            "schema_version": "fullmag.accepted-state-plan.v1",
            "problem": &accepted_step.problem,
            "execution_plan": &accepted_step.execution_plan,
            "requested_execution": &accepted_step.resolved_input.requested_execution,
        }))
    );
    let accepted_state_ref = AcceptedStateRef {
        id: AcceptedStateId {
            run_id: accepted_step.claim.run_id.as_str().to_owned(),
            stage_id: Some(accepted_step.step_id.clone()),
            accepted_step: clock.accepted_step,
            clock_digest: digests.clock_digest.clone(),
            state_digest: digests.state_digest.clone(),
            domain_digest: accepted_step
                .resolved_input
                .preparation
                .plan_fingerprint
                .clone(),
            plan_digest,
        },
        generation: AcceptedStateGeneration {
            runtime_epoch: accepted_step.claim.ownership_epoch.value(),
            accepted_revision: clock.accepted_step,
        },
    };
    accepted_state_ref
        .validate()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    Ok(HysteresisAcceptedStateSnapshotV1 {
        schema_version: HYSTERESIS_ACCEPTED_STATE_SNAPSHOT_SCHEMA.to_owned(),
        realization: realization.to_owned(),
        clock,
        magnetization_digest,
        clock_digest: digests.clock_digest,
        state_digest: digests.state_digest,
        accepted_state_ref,
    })
}

fn ensure_terminal_magnetization_file(
    attempt_output_dir: &Path,
    execution_plan: &fullmag_ir::ExecutionPlanIR,
    realization: &str,
    clock: ObservationClock,
    magnetization: &[[f64; 3]],
) -> Result<()> {
    let final_path = attempt_output_dir.join(RUNNER_FINAL_STATE_FILE);
    if final_path.is_file() {
        return Ok(());
    }
    let layout = fullmag_runner::study_magnetization_layout_for_plan(execution_plan)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("build magnetization layout for accepted hysteresis terminal state")?;
    let backend = layout
        .get("backend")
        .and_then(serde_json::Value::as_str)
        .context("hysteresis terminal magnetization layout missing backend")?
        .to_owned();
    let layout_sha256 = fullmag_application::study_state_layout_sha256(&layout)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let payload = serde_json::json!({
        "observable": "m",
        "unit": "1",
        "step": clock.accepted_step,
        "time": clock.time_seconds,
        "solver_dt": clock.dt_seconds.unwrap_or(0.0),
        "layout": layout,
        "provenance": {
            "source": "accepted_hysteresis_worker",
            "realization": realization,
        },
        "state_identity": {
            "schema_version": fullmag_application::MAGNETIZATION_STATE_IDENTITY_SCHEMA,
            "backend": backend,
            "layout_sha256": layout_sha256,
            "sample_count": magnetization.len(),
        },
        "values": magnetization,
    });
    let bytes = serde_json::to_vec(&payload)
        .context("serialize accepted hysteresis terminal m_final.json")?;
    write_live_file_atomically(attempt_output_dir, RUNNER_FINAL_STATE_FILE, &bytes)
        .context("write accepted hysteresis terminal m_final.json")
}

fn read_hysteresis_accepted_state_ref(attempt_output_dir: &Path) -> Result<Option<AcceptedStateRef>> {
    let path = attempt_output_dir.join(HYSTERESIS_ACCEPTED_STATE_SNAPSHOT_FILE);
    match fs::symlink_metadata(&path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("inspect hysteresis state snapshot `{}`", path.display()))
        }
    }
    let bytes =
        read_explicit_runner_artifact(attempt_output_dir, HYSTERESIS_ACCEPTED_STATE_SNAPSHOT_FILE, 64 * 1024)?;
    let snapshot: HysteresisAcceptedStateSnapshotV1 =
        serde_json::from_slice(&bytes).context("decode hysteresis accepted state snapshot")?;
    if snapshot.schema_version != HYSTERESIS_ACCEPTED_STATE_SNAPSHOT_SCHEMA {
        bail!("hysteresis accepted state snapshot has invalid schema_version");
    }
    snapshot
        .accepted_state_ref
        .validate()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    Ok(Some(snapshot.accepted_state_ref))
}

fn recover_accepted_hysteresis_worker_attempt(
    store: &SessionStore,
    accepted_step: &AcceptedWorkerStep,
    identity: &WorkerExecutionReceiptIdentity,
    declared_outputs: &[StudyOutputPort],
    existing_path: PathBuf,
) -> Result<AcceptedRunnerExecution> {
    let current_claim = retry_worker_claim_store_busy(
        store,
        accepted_step.claim.run_id.as_str(),
        accepted_step.claim.task_id.as_str(),
        || {
            fullmag_runtime_control::load_current_task_claim(
                store,
                &accepted_step.claim.run_id,
                accepted_step.claim.task_id.as_str(),
            )
        },
    )
    .context("reconcile accepted hysteresis worker receipt under the current claim")?;
    if !accepted_step.claim.is_same_or_renewed_by(&current_claim) {
        bail!("accepted hysteresis worker receipt belongs to a stale task claim");
    }
    refuse_known_prelaunch_failure(&existing_path, identity)?;
    let expected_accepted_state_ref = read_hysteresis_accepted_state_ref(&existing_path)?;
    recover_completed_worker_execution(
        store,
        &existing_path,
        identity,
        declared_outputs,
        accepted_step.claim.lease.budget.storage_bytes,
        expected_accepted_state_ref.as_ref(),
        None,
    )
    .context("recover completed accepted hysteresis worker attempt without rerunning solver")
}

pub(crate) fn execute(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    start: &fullmag_application::WorkerCommandEnvelope,
    accepted_step: &AcceptedWorkerStep,
    study_step: &fullmag_authoring::StudyStep,
    case_id: &str,
    interrupt_requested: Option<&AtomicBool>,
) -> Result<AcceptedRunnerExecution> {
    let specification = &accepted.run.specification;
    let request = &accepted_step.resolved_input.requested_execution;
    let is_fem = request.backend == "fem";
    let is_fdm = request.backend == "fdm";
    if !is_fem && !is_fdm {
        bail!(
            "accepted hysteresis worker supports only FDM and FEM backends, got `{}`",
            request.backend
        );
    }

    validate_accepted_worker_parameters(
        &specification.parameters,
        &accepted_step.step_id,
        is_fem,
        is_fem,
    )?;

    let lease_matches_request = matches!(
        (
            request.device.as_str(),
            &accepted_step.claim.lease.kind,
            accepted_step.claim.lease.budget.gpu_memory_bytes,
        ),
        ("cpu", fullmag_application::ResourceKind::Cpu, 0)
            | ("gpu", fullmag_application::ResourceKind::Gpu, 1..)
    );
    if !lease_matches_request {
        bail!(
            "accepted hysteresis {} {} execution requires a matching {} resource lease",
            request.backend.to_uppercase(),
            request.device,
            request.device.to_uppercase()
        );
    }

    let resolved_device = if is_fem {
        let runtime = resolve_accepted_fem_runtime(store, accepted_step)
            .context("resolve accepted FEM hysteresis CPU/GPU runtime from lease")?;
        let preparation = accepted
            .read_task_preparation_receipt(store, accepted_step.claim.task_id.as_str())
            .context("load accepted FEM hysteresis preparation receipt")?;
        let preparation_binding = PreparationBinding::from_receipt(&preparation)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        if preparation_binding != accepted_step.resolved_input.preparation {
            bail!("accepted FEM hysteresis preparation differs from the durable worker input");
        }
        if !matches!(
            &accepted_step.execution_plan.backend_plan,
            fullmag_ir::BackendPlanIR::Fem(_)
        ) {
            bail!("accepted FEM hysteresis worker requires an FEM execution plan");
        }
        runtime.resolved_device
    } else {
        let single_grid = match &accepted_step.execution_plan.backend_plan {
            fullmag_ir::BackendPlanIR::Fdm(plan) => Some(plan),
            fullmag_ir::BackendPlanIR::FdmMultilayer(_) => None,
            _ => bail!("accepted FDM hysteresis worker requires an FDM execution plan"),
        };
        accepted_fdm_execution_precision(
            request,
            accepted_step.problem.backend_policy.execution_precision,
            single_grid,
            accepted_step.resolved_input.frozen_stage_context.is_some(),
            request.mode == "extended"
                && !single_grid.is_some_and(|plan| plan.slonczewski_time_expression.is_some())
                && has_inactive_time_dependent_slonczewski(
                    &accepted_step.problem,
                    &accepted_step.execution_plan,
                ),
        )?;
        if let fullmag_ir::BackendPlanIR::FdmMultilayer(plan) =
            &accepted_step.execution_plan.backend_plan
        {
            fullmag_runner::validate_accepted_fdm_multilayer_execution_lane(
                plan,
                request.device.as_str(),
            )
            .map_err(|error| anyhow::anyhow!(error.to_string()))
            .context("validate accepted FDM multilayer hysteresis lane")?;
        }
        if let Ok(value) = std::env::var("FULLMAG_FDM_EXECUTION") {
            let normalized = value.replace("cuda", "gpu");
            if normalized != request.device {
                bail!(
                    "FULLMAG_FDM_EXECUTION overrides the accepted {} hysteresis device request",
                    request.device
                );
            }
        }
        request.device.clone()
    };

    let execution_plan = materialize_resolved_study_inputs(store, accepted_step)
        .context("materialize accepted CAS inputs for hysteresis runner")?;
    let stage_mesh = StageFemMeshAsset::build_from_backend_plan(&execution_plan.backend_plan);
    let receipt_identity = worker_execution_receipt_identity(start, accepted_step, case_id)?;

    match existing_private_attempt_output_dir(store, &accepted_step.claim) {
        Ok(existing_path) => {
            return recover_accepted_hysteresis_worker_attempt(
                store,
                accepted_step,
                &receipt_identity,
                &study_step.outputs,
                existing_path,
            );
        }
        Err(error) if is_not_found_error(&error) => {}
        Err(error) => return Err(error).context("inspect existing accepted hysteresis attempt"),
    }

    let mut problem = accepted_step.problem.clone();
    problem.problem_meta.runtime_metadata.insert(
        "performance_execution_identity".into(),
        serde_json::json!({
            "run_id": accepted_step.claim.run_id.as_str(),
            "task_id": accepted_step.claim.task_id.as_str(),
            "step_id": accepted_step.step_id,
            "attempt_id": accepted_step.claim.attempt_id.as_str(),
            "ownership_epoch": accepted_step.claim.ownership_epoch.value(),
        }),
    );
    problem.problem_meta.runtime_metadata.insert(
        "runtime_device_override".into(),
        serde_json::json!({
            "device": resolved_device.clone(),
            "source": "managed_launcher",
        }),
    );
    crate::accepted_project_storage::AcceptedProjectStorage::preflight(
        &problem,
        store,
        &accepted_step.claim,
        &accepted_step.step_id,
    )?;

    let attempt_output_dir = match retry_store_writer_busy(|| {
        create_private_attempt_output_dir(store, &accepted_step.claim)
    }) {
        Ok(path) => {
            write_immutable_attempt_receipt(
                &path,
                WORKER_EXECUTION_STARTED_RECEIPT,
                &WorkerExecutionStartedReceipt {
                    identity: receipt_identity.clone(),
                },
            )
            .context("persist hysteresis worker start receipt before solver launch")?;
            path
        }
        Err(reservation_error) => {
            let Ok(existing_path) =
                existing_private_attempt_output_dir(store, &accepted_step.claim)
            else {
                return Err(reservation_error)
                    .context("reserve output directory for accepted hysteresis worker attempt");
            };
            return recover_accepted_hysteresis_worker_attempt(
                store,
                accepted_step,
                &receipt_identity,
                &study_step.outputs,
                existing_path,
            );
        }
    };

    let mut storage = prepare_accepted_project_storage(
        &problem,
        store,
        accepted,
        accepted_step,
        &receipt_identity,
        &attempt_output_dir,
    )?;
    if let Some(storage) = &storage {
        problem.problem_meta.runtime_metadata.insert(
            "resolved_output_storage".into(),
            serde_json::to_value(storage.resolved())?,
        );
    }

    let storage_attempt_dir = attempt_output_dir.clone();
    let realization = format!("{}_{}", request.backend, resolved_device);
    let mut live_observation = AcceptedLiveObservationWriter::new(
        &attempt_output_dir,
        accepted_step,
        &execution_plan,
        realization.clone(),
    );

    let hysteresis_stage_id = accepted
        .authored_stage_ids
        .get(&accepted_step.step_id)
        .cloned()
        .unwrap_or_else(|| accepted_step.step_id.clone());

    let execution: Result<AcceptedRunnerExecution> = (|| {
        let _disable_restart_auto = DisableSupervisorRestartAutoGuard::activate();
        let display_selection = fullmag_runner::DisplaySelectionState::default;
        let field_every_n = live_observation.field_cadence().every_n();
        let runner_result = fullmag_runner::run_planned_problem_with_live_preview_interruptible_with_initial_snapshot_and_hysteresis_stage_id_and_fem_mesh_identity_and_autosave_root(
            &problem,
            &execution_plan,
            stage_mesh.as_ref().map(|asset| &asset.identity),
            0.0,
            &attempt_output_dir,
            storage
                .as_ref()
                .map(|value| value.data_root())
                .unwrap_or(&attempt_output_dir),
            field_every_n,
            &display_selection,
            interrupt_requested,
            false,
            Some(hysteresis_stage_id.as_str()),
            |update| {
                live_observation.observe(&update);
                StepAction::Continue
            },
        );
        let result = runner_result
            .map_err(|error| anyhow::anyhow!(error.to_string()))
            .with_context(|| {
                format!(
                    "execute accepted {} {} hysteresis runner plan",
                    request.backend.to_uppercase(),
                    resolved_device
                )
            })?;
        if result.status == RunStatus::Cancelled {
            return Ok(AcceptedRunnerExecution {
                terminal_publication: None,
                status: result.status,
                completed_step_count: result.steps.len(),
                outputs: Vec::new(),
                attempt_output_dir,
                recovered_from_receipt: false,
                accepted_state_ref: None,
                observation_source: None,
                terminal_stats: None,
                completion: None,
            });
        }
        if result.status != RunStatus::Completed {
            bail!(
                "accepted {} {} hysteresis runner did not complete successfully",
                request.backend.to_uppercase(),
                resolved_device
            );
        }

        let last_stats = result.steps.last().cloned();
        let accepted_step_num = last_stats
            .as_ref()
            .map(|stats| stats.step)
            .unwrap_or_else(|| u64::try_from(result.steps.len().max(1)).unwrap_or(1));
        let time_seconds = last_stats
            .as_ref()
            .map(|stats| stats.time)
            .filter(|time| time.is_finite() && *time >= 0.0)
            .unwrap_or(0.0);
        let dt_seconds = last_stats
            .as_ref()
            .map(|stats| stats.dt)
            .filter(|dt| dt.is_finite() && *dt > 0.0);
        let clock = ObservationClock {
            accepted_step: accepted_step_num,
            time_seconds,
            dt_seconds,
        };

        ensure_terminal_magnetization_file(
            &attempt_output_dir,
            &execution_plan,
            &realization,
            clock,
            &result.final_magnetization,
        )?;
        let snapshot = build_hysteresis_accepted_state_snapshot(
            accepted_step,
            &realization,
            clock,
            &result.final_magnetization,
        )?;
        let snapshot_bytes = serde_json::to_vec_pretty(&snapshot)
            .context("serialize hysteresis accepted state snapshot")?;
        write_live_file_atomically(
            &attempt_output_dir,
            HYSTERESIS_ACCEPTED_STATE_SNAPSHOT_FILE,
            &snapshot_bytes,
        )
        .context("persist hysteresis accepted state snapshot")?;

        let accepted_state_ref = Some(snapshot.accepted_state_ref);
        let outputs = collect_runner_study_outputs(
            &study_step.outputs,
            case_id,
            &result,
            &attempt_output_dir,
            accepted_step.claim.lease.budget.storage_bytes,
        )
        .context("collect typed outputs from accepted hysteresis attempt")?;

        let terminal_stats = last_stats.filter(|stats| {
            accepted_state_ref.as_ref().is_some_and(|reference| {
                terminal_stats_is_recordable(stats, reference, &accepted_step.claim)
            })
        });
        let completion = result.completion.filter(|_| accepted_state_ref.is_some());

        if let Some(storage) = &mut storage {
            storage.finish(true, &attempt_output_dir)?;
        }
        if accepted.run.specification.parameters.get("live_workspace").is_some() {
            if let Err(error) = scalar_history::prepare_scalar_history(
                store,
                &attempt_output_dir,
                accepted_step,
                &receipt_identity,
                &outputs,
            ) {
                tracing::warn!(
                    task = %accepted_step.claim.task_id.as_str(),
                    error = %error,
                    "hysteresis scalar history could not be archived"
                );
            }
        }

        persist_completed_worker_execution(
            store,
            &attempt_output_dir,
            &receipt_identity,
            &study_step.outputs,
            result.status,
            result.steps.len(),
            &outputs,
            accepted_state_ref.as_ref(),
            None,
            terminal_stats.as_ref(),
            completion.as_ref(),
        )
        .context("persist immutable completed hysteresis worker output receipt")?;

        Ok(AcceptedRunnerExecution {
            terminal_publication: None,
            status: result.status,
            completed_step_count: result.steps.len(),
            outputs,
            attempt_output_dir,
            recovered_from_receipt: false,
            accepted_state_ref,
            observation_source: None,
            terminal_stats,
            completion,
        })
    })();

    let storage_result = if let Some(storage) = &mut storage {
        let success = execution
            .as_ref()
            .is_ok_and(|result| result.status == RunStatus::Completed);
        match &execution {
            Ok(result) if result.status == RunStatus::Cancelled => {
                storage.note_outcome("cancelled", None)
            }
            Err(error) => storage.note_outcome("failed", Some(format!("{error:#}"))),
            _ => {}
        }
        storage.finish(success, &storage_attempt_dir)
    } else {
        Ok(())
    };
    live_observation.finish();
    storage_result?;
    execution
}

#[cfg(test)]
mod tests {
    use super::DisableSupervisorRestartAutoGuard;
    use fullmag_runner::hysteresis_supervisor::{
        restart_auto_allowed_by_environment, HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO_ENV,
    };
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn disable_supervisor_restart_auto_guard_disables_and_restores_env() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let original = std::env::var_os(HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO_ENV);

        // Case 1: unset -> disabled while active -> unset after drop.
        std::env::remove_var(HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO_ENV);
        assert!(
            restart_auto_allowed_by_environment(),
            "restart_auto should be allowed when env var is unset"
        );
        {
            let _guard = DisableSupervisorRestartAutoGuard::activate();
            assert_eq!(
                std::env::var(HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO_ENV).as_deref(),
                Ok("1")
            );
            assert!(
                !restart_auto_allowed_by_environment(),
                "accepted hysteresis worker guard must disable restart_auto during execution"
            );
        }
        assert!(
            std::env::var_os(HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO_ENV).is_none(),
            "guard drop must restore unset state cleanly"
        );
        assert!(restart_auto_allowed_by_environment());

        // Case 2: pre-existing value -> overridden to 1 while active -> restored on drop.
        std::env::set_var(HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO_ENV, "0");
        assert!(restart_auto_allowed_by_environment());
        {
            let _guard = DisableSupervisorRestartAutoGuard::activate();
            assert!(!restart_auto_allowed_by_environment());
        }
        assert_eq!(
            std::env::var(HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO_ENV).as_deref(),
            Ok("0"),
            "guard drop must restore prior env value"
        );

        match original {
            Some(val) => std::env::set_var(HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO_ENV, val),
            None => std::env::remove_var(HYSTERESIS_SUPERVISOR_DISABLE_RESTART_AUTO_ENV),
        }
    }
}
