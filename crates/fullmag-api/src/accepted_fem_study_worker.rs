//! Accepted FEM CPU/GPU execution adapter.
//!
//! The process lifecycle remains owned by the existing accepted worker and
//! supervisor. This module owns only the FEM-specific admission, native
//! runner call and final-state proof; it has no scheduler or fallback path.

use anyhow::{bail, Context, Result};
use fullmag_application::{
    DecodedStudyArtifact, PreparationBinding, FEM_RELAX_STAGE_HANDOFF_PORT_ID,
};
use fullmag_authoring::{StudyAcceptancePolicy, StudyOutputPort, StudyPortDataKind};
use fullmag_ir::{
    BackendPlanIR, BackendTarget, ExecutionMode, ExecutionPrecision, RelaxationAlgorithmIR,
    StudyIR,
};
use fullmag_runner::{RunStatus, StageFemMeshAsset, StepAction};
use fullmag_runtime_control::{AcceptedStudySnapshot, AcceptedWorkerStep, StudyOutputPayload};
use fullmag_session::SessionStore;
use serde::Serialize;
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::accepted_fem_state::{AcceptedFemStaticProbe, FemCpuAcceptedStateSnapshotV1};
use crate::accepted_fem_gpu_state::FemGpuAcceptedStateSnapshotV1;

/// Result returned before the common worker publishes typed outputs and emits
/// its terminal completion event.
pub(crate) struct AcceptedFemExecution {
    pub(crate) status: RunStatus,
    pub(crate) completed_step_count: usize,
    pub(crate) outputs: Vec<StudyOutputPayload>,
    pub(crate) attempt_output_dir: std::path::PathBuf,
    pub(crate) accepted_state_ref: fullmag_quantities::AcceptedStateRef,
    pub(crate) terminal_stats: Option<fullmag_runner::StepStats>,
    pub(crate) completion: Option<fullmag_ir::StageCompletionIR>,
}

/// The solver may acknowledge an interrupt after producing a prefix of steps.
/// Keep that terminal outcome typed so the common worker can run its Stop and
/// completion fencing without treating cancellation as an execution error.
pub(crate) enum AcceptedFemExecutionOutcome {
    Completed(AcceptedFemExecution),
    Cancelled {
        completed_step_count: usize,
        attempt_output_dir: PathBuf,
    },
}

/// Immutable FEM execution input prepared before an attempt directory or
/// started receipt is created. Once the common worker has crossed that durable
/// boundary, the solver consumes this value instead of rereading accepted
/// preparation or mutable process inputs.
pub(crate) struct AcceptedFemPreparedExecution {
    pub(crate) case_id: String,
    pub(crate) problem: fullmag_ir::ProblemIR,
    pub(crate) execution_plan: fullmag_ir::ExecutionPlanIR,
    pub(crate) stage_mesh: StageFemMeshAsset,
    pub(crate) until_seconds: f64,
    pub(crate) output_ports: Vec<StudyOutputPort>,
    pub(crate) preparation_plan_fingerprint: String,
    pub(crate) plan_digest: String,
    pub(crate) resolved_device: String,
    pub(crate) gpu_uuid: Option<String>,
    pub(crate) cuda_trace: Option<crate::accepted_solver_profile::cuda_trace::Config>,
    pub(crate) output_storage_budget: u64,
}

/// Resolve and validate every deterministic accepted FEM admission input
/// without creating files or invoking the solver.
pub(crate) fn prepare_accepted_fem_execution(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    accepted_step: &AcceptedWorkerStep,
    study_step: &fullmag_authoring::StudyStep,
    case_id: &str,
    runtime: &crate::accepted_study_worker::AcceptedFemRuntime,
) -> Result<AcceptedFemPreparedExecution> {
    fullmag_session::repository_path::validate_store_id(case_id)
        .context("accepted FEM CPU case id is invalid")?;
    validate_fem_request(accepted_step, runtime)?;
    if !matches!(&study_step.acceptance, StudyAcceptancePolicy::Any) {
        bail!("accepted FEM producer has no evaluator for the study acceptance policy");
    }
    validate_declared_outputs(&study_step.outputs)?;
    let produces_relax_handoff = study_step.outputs.iter().any(is_relax_handoff_output);

    // Receipts are keyed by the durable task id, not the study step id.
    let preparation = accepted
        .read_task_preparation_receipt(store, accepted_step.claim.task_id.as_str())
        .context("load exact accepted FEM preparation receipt")?;
    let preparation_binding = PreparationBinding::from_receipt(&preparation)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("derive accepted FEM preparation binding")?;
    if preparation_binding != accepted_step.resolved_input.preparation {
        bail!("accepted FEM CPU preparation differs from the durable worker input");
    }
    let BackendPlanIR::Fem(fem) = &accepted_step.execution_plan.backend_plan else {
        bail!("missing FEM preparation plan");
    };
    validate_fem_preparation(&preparation, fem)?;

    let execution_plan = match crate::accepted_relax_equilibrium::materialize_fmr_map_handoff(store, accepted_step)? {
        Some(plan) => plan,
        None => crate::accepted_study_worker::materialize_resolved_study_inputs(store, accepted_step)
            .context("materialize accepted FEM CAS inputs for the runner")?,
    };
    if accepted.run.specification.parameters.get(crate::accepted_solver_profile::PARAMETER).is_some() {
        crate::accepted_solver_profile::validate_fem_profile_plan(&accepted_step.problem, &execution_plan)
            .context("validate the actual preparation-resolved profiling plan before native dispatch")?;
    }
    let cuda_trace = crate::accepted_solver_profile::cuda_trace::config(&accepted.run.specification.parameters)?;
    let output_storage_budget = crate::accepted_solver_profile::cuda_trace::output_storage_budget(
        cuda_trace.as_ref(), accepted_step.claim.lease.budget.storage_bytes)?;
    if cuda_trace.is_some() {
        crate::accepted_solver_profile::cuda_trace::validate_plan(&accepted_step.problem, &execution_plan)?;
        if accepted_step.resolved_input.requested_execution.device != "gpu"
            || runtime.resolved_device != "gpu" || runtime.gpu_uuid.as_deref().is_none_or(str::is_empty) {
            bail!("CUDA trace requires the exact accepted GPU allocation without fallback");
        }
        if !fullmag_runner::fem_cuda_trace_available() {
            bail!("requested CUDA trace is unavailable in the compiled native runtime");
        }
    }
    let mut problem = accepted_step.problem.clone();
    problem.problem_meta.runtime_metadata.insert("performance_execution_identity".into(),
        serde_json::json!({
            "run_id": accepted_step.claim.run_id.as_str(),
            "task_id": accepted_step.claim.task_id.as_str(),
            "step_id": accepted_step.step_id,
            "attempt_id": accepted_step.claim.attempt_id.as_str(),
            "ownership_epoch": accepted_step.claim.ownership_epoch.value(),
        }));
    problem.problem_meta.runtime_metadata.insert(
        "runtime_device_override".into(),
        serde_json::json!({
            "device": runtime.resolved_device.clone(),
            "source": "managed_launcher"
        }),
    );
    if produces_relax_handoff {
        for (key, value) in [
            ("producer_run_id", accepted_step.claim.run_id.as_str()),
            ("producer_stage_id", accepted_step.step_id.as_str()),
            ("producer_stage_kind", "relaxation"),
        ] {
            if problem
                .problem_meta
                .runtime_metadata
                .get(key)
                .is_some_and(|existing| existing.as_str() != Some(value))
            {
                bail!("FEM Relax producer metadata differs from the accepted worker identity");
            }
            problem
                .problem_meta
                .runtime_metadata
                .insert(key.into(), serde_json::json!(value));
        }
    }
    validate_native_fem_preflight(&problem, &execution_plan, runtime, produces_relax_handoff)?;
    let stage_mesh = StageFemMeshAsset::build_from_backend_plan(&execution_plan.backend_plan)
        .context("accepted FEM plan has no stage mesh identity")?;
    let until_seconds = crate::accepted_study_worker::accepted_runner_horizon(accepted_step)
        .context("accepted FEM step runner horizon")?;

    Ok(AcceptedFemPreparedExecution {
        case_id: case_id.to_owned(),
        problem,
        execution_plan,
        stage_mesh,
        until_seconds,
        output_ports: study_step.outputs.clone(),
        preparation_plan_fingerprint: preparation.plan_fingerprint,
        plan_digest: accepted_plan_digest(accepted_step),
        resolved_device: runtime.resolved_device.clone(),
        gpu_uuid: runtime.gpu_uuid.clone(),
        cuda_trace,
        output_storage_budget,
    })
}

/// Execute one already prepared accepted FEM attempt.
///
/// The caller must have consumed/reconciled the durable Start and started the
/// common heartbeat/Stop control loop. The common worker owns the private
/// attempt directory and its immutable started receipt. This adapter must not
/// be replayed after an ambiguous solver side effect; the common receipt
/// recovery owns that decision.
pub(crate) fn execute_accepted_fem_attempt(
    accepted_step: &AcceptedWorkerStep,
    prepared: &AcceptedFemPreparedExecution,
    attempt_output_dir: &Path,
    recovery: fullmag_runner::solver_recovery::StepRecovery,
    autosave_root: &Path,
    interrupt_requested: Option<&AtomicBool>,
    profile: &mut crate::accepted_solver_profile::step_profile::Capture,
    start_cuda_trace: impl FnOnce() -> Result<Option<crate::accepted_solver_profile::cuda_capture::Capture>>,
) -> Result<AcceptedFemExecutionOutcome> {
    let display_selection = fullmag_runner::DisplaySelectionState::default;
    let mut live_observation = crate::accepted_study_worker::AcceptedLiveObservationWriter::new(
        attempt_output_dir,
        accepted_step,
        &prepared.execution_plan,
        format!("fem_{}", prepared.resolved_device),
    );
    let field_cadence = live_observation.field_cadence();
    let mut cuda_trace = start_cuda_trace()?;
    let runner_result = fullmag_runner::run_with_accepted_step_recovery(
        &prepared.problem,
        &prepared.execution_plan,
        Some(&prepared.stage_mesh.identity),
        prepared.until_seconds,
        attempt_output_dir,
        autosave_root,
        field_cadence,
        &display_selection,
        interrupt_requested,
        recovery,
        |update| {
            profile.observe(&update.stats);
            live_observation.observe(&update);
            StepAction::Continue
        },
    );
    if let Some(capture) = &mut cuda_trace {
        let outcome = match &runner_result {
            Ok(result) if result.status == RunStatus::Completed => "completed",
            Ok(result) if result.status == RunStatus::Cancelled => "cancelled",
            _ => "failed",
        };
        if let Err(error) = capture.finish(outcome) {
            eprintln!("accepted FEM CUDA trace persistence failed: {error:#}");
        }
    }
    // Scalar and mapped live fields share the bounded sidecar; final state is
    // still committed only through the durable output path.
    live_observation.finish();
    profile.finish(runner_result.as_ref().ok().and_then(|result| result.steps.last()));
    let result = runner_result
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .with_context(|| format!("execute accepted native FEM {} runner plan", prepared.resolved_device))?;
    if result.status == RunStatus::Cancelled {
        return Ok(AcceptedFemExecutionOutcome::Cancelled {
            completed_step_count: result.steps.len(),
            attempt_output_dir: attempt_output_dir.to_path_buf(),
        });
    }
    if result.status != RunStatus::Completed {
        bail!("accepted FEM {} runner did not complete successfully", prepared.resolved_device);
    }
    let terminal_stats = result.steps.last().cloned();
    let probe = verified_static_probe(accepted_step, attempt_output_dir)?;
    if let Some(request) = &probe {
        let [row] = result.steps.as_slice() else {
            bail!("accepted FEM static probe requires exactly one initial observation");
        };
        if row.step != 0
            || !row.is_physical_observation()
            || row.time.to_bits() != request.start_time_s.to_bits()
            || row.dt.to_bits() != 0
        {
            bail!("accepted FEM static observation differs from its stage origin");
        }
    }

    // The shared output collector performs the metadata-size preflight before
    // allocating each explicit artifact. Reuse its owned state bytes instead
    // of reading m_final.json a second time.
    let state_and_scalar_ports: Vec<_> = prepared
        .output_ports
        .iter()
        .filter(|port| !is_relax_handoff_output(port))
        .cloned()
        .collect();
    let mut outputs = crate::accepted_study_worker::collect_runner_study_outputs(
        &state_and_scalar_ports,
        &prepared.case_id,
        &result,
        attempt_output_dir,
        prepared.output_storage_budget,
    )
    .context("collect bounded typed outputs from accepted FEM attempt")?;
    if prepared.output_ports.iter().any(is_relax_handoff_output) {
        let published_bytes = outputs.iter().try_fold(0_u64, |total, output| {
            total
                .checked_add(u64::try_from(output.bytes.len())?)
                .context("accepted FEM output storage accounting overflow")
        })?;
        let remaining_bytes = prepared
            .output_storage_budget
            .checked_sub(published_bytes)
            .context("state and scalar outputs exceed the accepted FEM storage budget")?;
        outputs.push(
            crate::accepted_relax_equilibrium::collect_handoff(
                accepted_step,
                prepared,
                &result,
                attempt_output_dir,
                remaining_bytes,
            )
            .context("collect exact native FEM Relax equilibrium for the modal stage")?,
        );
    }
    let state_output = outputs
        .iter()
        .find(|output| output.port_id == "final_state")
        .context("accepted FEM output has no final_state state artifact")?;
    let decoded = fullmag_application::decode_study_artifact_bytes(
        "state",
        &state_output.codec_id,
        &state_output.codec_version,
        &state_output.bytes,
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
    .context("decode accepted FEM final state")?;
    let DecodedStudyArtifact::MagnetizationState(state) = decoded else {
        bail!("accepted FEM state output decoded to a non-magnetization artifact");
    };
    let accepted_state_ref = if prepared.resolved_device == "gpu" {
        let algorithm = match &prepared.problem.study {
            StudyIR::Relaxation { algorithm, .. } => *algorithm,
            _ => RelaxationAlgorithmIR::LlgOverdamped,
        };
        validate_projected_gradient_bb_receipt(algorithm, &state.provenance)?;
        let gpu_uuid = prepared
            .gpu_uuid
            .as_deref()
            .context("accepted FEM GPU execution has no authoritative device UUID")?;
        let snapshot = FemGpuAcceptedStateSnapshotV1::from_magnetization_state(
            &state, gpu_uuid, probe.as_ref(),
        )
            .map_err(anyhow::Error::msg)
            .context("construct accepted FEM GPU state identity")?;
        let accepted_state_ref = snapshot
            .to_accepted_state_ref(
                accepted_step.claim.run_id.as_str(),
                &accepted_step.step_id,
                accepted_step.claim.ownership_epoch.value(),
                &prepared.preparation_plan_fingerprint,
                &prepared.plan_digest,
            )
            .map_err(anyhow::Error::msg)
            .context("bind accepted FEM GPU state to run/step/plan")?;
        persist_accepted_state_snapshot(
            &attempt_output_dir,
            crate::accepted_fem_gpu_state::FEM_GPU_ACCEPTED_STATE_SNAPSHOT_FILE,
            "accepted FEM GPU",
            &snapshot,
        )?;
        accepted_state_ref
    } else {
        let snapshot = cpu_endpoint_snapshot(
            &state, probe.as_ref(), &prepared.problem.study,
            &prepared.execution_plan.backend_plan, result.completion.as_ref(),
        ).context("construct accepted FEM CPU state identity")?;
        let accepted_state_ref = snapshot
            .to_accepted_state_ref(
                accepted_step.claim.run_id.as_str(),
                &accepted_step.step_id,
                accepted_step.claim.ownership_epoch.value(),
                &prepared.preparation_plan_fingerprint,
                &prepared.plan_digest,
            )
            .map_err(anyhow::Error::msg)
            .context("bind accepted FEM CPU state to run/step/plan")?;
        persist_accepted_state_snapshot(
            &attempt_output_dir,
            crate::accepted_fem_state::FEM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE,
            "accepted FEM CPU",
            &snapshot,
        )?;
        accepted_state_ref
    };

    Ok(AcceptedFemExecutionOutcome::Completed(
        AcceptedFemExecution {
            status: result.status,
            completed_step_count: result.steps.len(),
            outputs,
            attempt_output_dir: attempt_output_dir.to_path_buf(),
            accepted_state_ref,
            terminal_stats,
            completion: result.completion,
        },
    ))
}

pub(crate) fn cpu_endpoint_snapshot(
    state: &fullmag_application::MagnetizationStateArtifact,
    probe: Option<&AcceptedFemStaticProbe>,
    study: &StudyIR,
    backend: &BackendPlanIR,
    completion: Option<&fullmag_ir::StageCompletionIR>,
) -> Result<FemCpuAcceptedStateSnapshotV1> {
    if let BackendPlanIR::Fem(plan) = backend {
        if state.layout.get("fe_order").and_then(serde_json::Value::as_u64) != Some(u64::from(plan.fe_order)) {
            bail!("accepted FEM endpoint differs from the planned magnetization order");
        }
        if plan.is_p2_magnetization() {
            let space = fullmag_runner::p2_magnetization_space(&plan.mesh)?;
            space.validate_state(&state.values)?;
            let expected = if plan.is_lagrange_consistent() {
                space.lagrange_layout_metadata()
            } else {
                space.layout_metadata()
            };
            if state.layout.get("p2_magnetization") != Some(&expected) {
                bail!("accepted P2 field differs in formulation, MFEM edge map or magnetic support");
            }
        }
    }
    // A native direct minimizer can confirm the unchanged initial state.
    // The presence of an optional modal output does not determine the clock.
    if state.step == 0 && probe.is_none() && matches!(study, StudyIR::Relaxation { .. }) {
        let BackendPlanIR::Fem(plan) = backend else {
            bail!("stationary Relax requires a FEM plan");
        };
        if plan.relaxation != study.relaxation() {
            bail!("stationary Relax differs from the accepted minimizer or stop criteria");
        }
        return FemCpuAcceptedStateSnapshotV1::from_stationary_relax(
            state, plan, completion.context("stationary Relax has no completion receipt")?,
        ).map_err(anyhow::Error::msg);
    }
    FemCpuAcceptedStateSnapshotV1::from_magnetization_state(state, probe).map_err(anyhow::Error::msg)
}

/// Both publication and recovery use the claim's immutable inputs. A file in
/// an attempt directory cannot identify an ordinary run as a static probe.
fn verified_static_probe(
    accepted_step: &AcceptedWorkerStep,
    attempt_output_dir: &Path,
) -> Result<Option<AcceptedFemStaticProbe>> {
    let BackendPlanIR::Fem(plan) = &accepted_step.execution_plan.backend_plan else {
        bail!("accepted FEM state requires a time-domain FEM plan");
    };
    let probe = AcceptedFemStaticProbe::from_plan(
        &accepted_step.problem, plan, accepted_step.until_seconds,
    ).map_err(anyhow::Error::msg)?;
    if let Some(request) = &probe {
        let sample = crate::accepted_study_worker::read_explicit_runner_artifact(
            attempt_output_dir,
            "observations/static_field_probe.v1.json",
            accepted_step.claim.lease.budget.storage_bytes.min(4096),
        ).context("read bounded accepted FEM static observation")?;
        request.validate_sample(&sample).map_err(anyhow::Error::msg)?;
    }
    Ok(probe)
}

/// Recover the exact FEM accepted-state reference from the immutable snapshot
/// in a previously started attempt. The common worker calls this before any
/// second solver side effect when the started directory already exists.
pub(crate) fn accepted_state_ref_from_attempt_snapshot(
    attempt_output_dir: &Path,
    accepted_step: &AcceptedWorkerStep,
    runtime: &crate::accepted_study_worker::AcceptedFemRuntime,
    store: &SessionStore,
    completion: Option<&fullmag_ir::StageCompletionIR>,
) -> Result<fullmag_quantities::AcceptedStateRef> {
    let snapshot_file = match runtime.resolved_device.as_str() {
        "cpu" => crate::accepted_fem_state::FEM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE,
        "gpu" => crate::accepted_fem_gpu_state::FEM_GPU_ACCEPTED_STATE_SNAPSHOT_FILE,
        other => bail!("accepted FEM recovery has unsupported resolved device `{other}`"),
    };
    let bytes = crate::accepted_study_worker::read_explicit_runner_artifact(
        attempt_output_dir,
        snapshot_file,
        64 * 1024,
    )
    .context("read bounded accepted FEM state snapshot for recovery")?;
    let probe = verified_static_probe(accepted_step, attempt_output_dir)?;
    let read_final_state = || -> Result<fullmag_application::MagnetizationStateArtifact> {
        let final_state_bytes = crate::accepted_study_worker::read_explicit_runner_artifact(
            attempt_output_dir,
            crate::accepted_study_worker::RUNNER_FINAL_STATE_FILE,
            accepted_step.claim.lease.budget.storage_bytes,
        )
        .context("read accepted FEM final state for recovery")?;
        let decoded = fullmag_application::decode_study_artifact_bytes(
            "state",
            fullmag_application::STUDY_MAGNETIZATION_CODEC_ID,
            fullmag_application::STUDY_MAGNETIZATION_CODEC_VERSION,
            &final_state_bytes,
        )
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("decode accepted FEM final state for recovery")?;
        let DecodedStudyArtifact::MagnetizationState(state) = decoded else {
            bail!("accepted FEM recovery final state is not a magnetization artifact");
        };
        Ok(state)
    };

    if runtime.resolved_device == "gpu" {
        let snapshot: FemGpuAcceptedStateSnapshotV1 = serde_json::from_slice(&bytes)
            .context("decode accepted FEM GPU state snapshot for recovery")?;
        snapshot
            .validate()
            .map_err(anyhow::Error::msg)
            .context("validate accepted FEM GPU state snapshot for recovery")?;
        let gpu_uuid = runtime
            .gpu_uuid
            .as_deref()
            .context("accepted FEM GPU recovery has no authoritative device UUID")?;
        if snapshot.gpu_uuid != gpu_uuid {
            bail!("accepted FEM GPU state snapshot UUID differs from the authoritative lease");
        }
        let state = read_final_state()?;
        let algorithm = match &accepted_step.problem.study {
            StudyIR::Relaxation { algorithm, .. } => *algorithm,
            _ => RelaxationAlgorithmIR::LlgOverdamped,
        };
        validate_projected_gradient_bb_receipt(algorithm, &state.provenance)?;
        let rebuilt = FemGpuAcceptedStateSnapshotV1::from_magnetization_state(
            &state, gpu_uuid, probe.as_ref(),
        )
            .map_err(anyhow::Error::msg)
            .context("rebuild accepted FEM GPU state identity during recovery")?;
        if rebuilt != snapshot {
            bail!("accepted FEM GPU state sidecar differs from the immutable final state receipt");
        }
        rebuilt
            .to_accepted_state_ref(
                accepted_step.claim.run_id.as_str(),
                &accepted_step.step_id,
                accepted_step.claim.ownership_epoch.value(),
                &accepted_step.resolved_input.preparation.plan_fingerprint,
                &accepted_plan_digest(accepted_step),
            )
            .map_err(anyhow::Error::msg)
            .context("bind recovered accepted FEM GPU state to the current claim")
    } else {
        let snapshot: FemCpuAcceptedStateSnapshotV1 = serde_json::from_slice(&bytes)
            .context("decode accepted FEM CPU state snapshot for recovery")?;
        snapshot
            .validate()
            .map_err(anyhow::Error::msg)
            .context("validate accepted FEM CPU state snapshot for recovery")?;
        if probe.is_some() || snapshot.clock.accepted_step == 0 {
            let state = read_final_state()?;
            // Resolve the same immutable predecessor and overlay used for
            // dispatch, without trusting the m_initial file of this attempt.
            let resolved;
            let plan = if probe.is_none() && state.step == 0 {
                resolved = match crate::accepted_relax_equilibrium::materialize_fmr_map_handoff(store, accepted_step)? {
                    Some(plan) => plan,
                    None => crate::accepted_study_worker::materialize_resolved_study_inputs(store, accepted_step)
                        .context("resolve stationary Relax input during recovery")?,
                };
                &resolved
            } else {
                &accepted_step.execution_plan
            };
            let rebuilt = cpu_endpoint_snapshot(
                &state, probe.as_ref(), &accepted_step.problem.study, &plan.backend_plan, completion,
            ).context("rebuild accepted FEM CPU endpoint during recovery")?;
            if rebuilt != snapshot {
                bail!("accepted FEM CPU snapshot differs from the immutable final state receipt");
            }
        }
        snapshot
            .to_accepted_state_ref(
                accepted_step.claim.run_id.as_str(),
                &accepted_step.step_id,
                accepted_step.claim.ownership_epoch.value(),
                &accepted_step.resolved_input.preparation.plan_fingerprint,
                &accepted_plan_digest(accepted_step),
            )
            .map_err(anyhow::Error::msg)
            .context("bind recovered accepted FEM CPU state to the current claim")
    }
}

fn validate_fem_request(
    accepted_step: &AcceptedWorkerStep,
    runtime: &crate::accepted_study_worker::AcceptedFemRuntime,
) -> Result<()> {
    let request = &accepted_step.resolved_input.requested_execution;
    if request.backend != "fem" || request.precision != "double" || request.mode != "strict" {
        bail!("accepted FEM producer requires fem/<device>/double/strict request");
    }
    if request.device != "auto" && request.device != runtime.resolved_device {
        bail!(
            "accepted FEM request device `{}` differs from resolved `{}`",
            request.device,
            runtime.resolved_device
        );
    }
    match runtime.resolved_device.as_str() {
        "cpu" if runtime.gpu_uuid.is_some() => {
            bail!("accepted FEM CPU runtime unexpectedly carries a GPU UUID")
        }
        "gpu" if runtime.gpu_uuid.is_none() => {
            bail!("accepted FEM GPU runtime has no authoritative device UUID")
        }
        "cpu" | "gpu" => {}
        other => bail!("accepted FEM runtime has unsupported device `{other}`"),
    }
    if accepted_step.problem.backend_policy.requested_backend != BackendTarget::Fem
        || accepted_step.problem.backend_policy.execution_precision != ExecutionPrecision::Double
        || accepted_step.problem.validation_profile.execution_mode != ExecutionMode::Strict
        || accepted_step.execution_plan.common.requested_backend != BackendTarget::Fem
        || accepted_step.execution_plan.common.resolved_backend != BackendTarget::Fem
        || accepted_step.execution_plan.common.execution_mode != ExecutionMode::Strict
    {
        bail!("accepted FEM problem or plan is outside the strict FEM lane");
    }
    let BackendPlanIR::Fem(fem_plan) = &accepted_step.execution_plan.backend_plan else {
        bail!("accepted FEM producer requires a time-domain FEM plan");
    };
    if fem_plan.fe_order != 1 && !(fem_plan.is_p2_magnetization() && runtime.resolved_device == "cpu") {
        bail!("accepted FEM magnetization requires P1 or a supported CPU H1/P2 request");
    }
    if accepted_step.problem.static_field_probe().map_err(anyhow::Error::msg)?
        != fem_plan.time_stage.static_field_probe
    {
        bail!("accepted FEM probe differs between problem and execution plan");
    }
    if runtime.resolved_device == "gpu" {
        validate_gpu_study_scope(&accepted_step.problem)?;
    }
    if let Ok(value) = std::env::var("FULLMAG_FEM_EXECUTION") {
        let normalized = value.trim().to_ascii_lowercase();
        let expected = if runtime.resolved_device == "gpu" {
            ["gpu", "cuda", "all_in_gpu"]
        } else {
            ["cpu", "", ""]
        };
        if !normalized.is_empty()
            && !expected
                .iter()
                .any(|candidate| *candidate == normalized.as_str())
        {
            bail!("FULLMAG_FEM_EXECUTION overrides the accepted FEM request");
        }
    }
    if runtime.resolved_device == "cpu" {
        for variable in ["FULLMAG_FEM_ALL_IN_GPU", "FULLMAG_FEM_REQUIRE_GPU"] {
            if std::env::var(variable).is_ok_and(|value| is_truthy(&value)) {
                bail!("{variable} cannot force GPU execution for an accepted FEM CPU task");
            }
        }
    }
    Ok(())
}

fn validate_gpu_study_scope(problem: &fullmag_ir::ProblemIR) -> Result<()> {
    match &problem.study {
        StudyIR::TimeEvolution { .. } => Ok(()),
        StudyIR::Relaxation { algorithm, .. }
            if accepted_gpu_relaxation_algorithm(*algorithm) => Ok(()),
        StudyIR::Relaxation { algorithm, .. } => bail!(
            "accepted FEM GPU does not have a native execution receipt for relaxation algorithm {algorithm:?}"
        ),
        _ => bail!(
            "accepted FEM GPU requires TimeEvolution, LLG-overdamped Relaxation, or ProjectedGradientBb scope"
        ),
    }
}

fn accepted_gpu_relaxation_algorithm(algorithm: RelaxationAlgorithmIR) -> bool {
    matches!(
        algorithm,
        RelaxationAlgorithmIR::LlgOverdamped | RelaxationAlgorithmIR::ProjectedGradientBb
    )
}

/// Bind the newly accepted FEM GPU PG-BB scope to the runner's typed native
/// receipt and direct-minimizer realization.  The state snapshot constructor
/// remains the authority for the complete strict device receipt; this check
/// adds the algorithm-specific identity that the generic receipt cannot carry.
fn validate_projected_gradient_bb_receipt(
    algorithm: RelaxationAlgorithmIR,
    provenance: &serde_json::Value,
) -> Result<()> {
    if algorithm != RelaxationAlgorithmIR::ProjectedGradientBb {
        return Ok(());
    }

    for (key, expected) in [
        ("execution_engine", "fem_native_gpu"),
        ("execution_mode", "strict"),
        ("requested_energy_minimizer", "projected_gradient_bb"),
        ("resolved_energy_minimizer", "projected_gradient_bb"),
        ("energy_minimizer_realization", "native_cuda_pgbb"),
    ] {
        if provenance.get(key).and_then(serde_json::Value::as_str) != Some(expected) {
            bail!(
                "accepted FEM GPU ProjectedGradientBb receipt has {key} other than `{expected}`"
            );
        }
    }
    if provenance
        .get("resolved_fallback")
        .is_some_and(|fallback| !fallback.is_null())
        || provenance
            .get("lossy_fallback_used")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    {
        bail!("accepted FEM GPU ProjectedGradientBb receipt records a fallback");
    }

    let receipt: fullmag_runner::FemGpuMinimizerExecutionReceipt = serde_json::from_value(
        provenance
            .get("fem_gpu_minimizer_execution_receipt")
            .cloned()
            .context("accepted FEM GPU ProjectedGradientBb receipt is missing")?,
    )
    .context("decode accepted FEM GPU ProjectedGradientBb receipt")?;
    if receipt.algorithm != "projected_gradient_bb"
        || receipt.accounting.requested != "strict_device"
        || receipt.accounting.resolved != "device_resident"
        || receipt.accounting.executed != "cuda_fem"
        || receipt.accounting.precision != "double"
        || receipt.accounting.device_ordinal != 0
        || receipt.accounting.accepted_step_count == 0
    {
        bail!(
            "accepted FEM GPU ProjectedGradientBb receipt is not the strict double CUDA realization"
        );
    }
    receipt
        .validate_strict_device()
        .map_err(|error| anyhow::anyhow!("native FEM GPU receipt rejected: {error}"))?;
    Ok(())
}

fn validate_native_fem_preflight(
    problem: &fullmag_ir::ProblemIR,
    execution_plan: &fullmag_ir::ExecutionPlanIR,
    accepted_runtime: &crate::accepted_study_worker::AcceptedFemRuntime,
    produces_relax_handoff: bool,
) -> Result<()> {
    let runtime = fullmag_runner::resolve_session_runtime_for_plan_and_preview(
        problem,
        execution_plan,
        u64::MAX,
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
    .context("resolve accepted FEM native runtime before the solver")?;
    let expected_engine = if accepted_runtime.resolved_device == "gpu" {
        "fem_native_gpu"
    } else {
        "fem_cpu_native"
    };
    if runtime.resolved_backend != "fem"
        || runtime.resolved_device != accepted_runtime.resolved_device
        || runtime.resolved_precision != "double"
        || runtime.resolved_engine_id.as_deref() != Some(expected_engine)
    {
        bail!(
            "accepted FEM preflight resolved to an unexpected runtime: backend={}, device={}, precision={}, engine={:?}",
            runtime.resolved_backend,
            runtime.resolved_device,
            runtime.resolved_precision,
            runtime.resolved_engine_id
        );
    }
    if runtime.resolved_fallback.is_some() {
        bail!("accepted FEM preflight rejected a resolved fallback before the solver");
    }

    let BackendPlanIR::Fem(fem_plan) = &execution_plan.backend_plan else {
        bail!("accepted FEM preflight requires a time-domain FEM plan");
    };
    if produces_relax_handoff {
        if !matches!(accepted_runtime.resolved_device.as_str(), "cpu" | "gpu")
            || !matches!(&problem.study, StudyIR::Relaxation { .. })
            || fem_plan.relaxation.is_none()
        {
            bail!("accepted equilibrium handoff requires a native FEM CPU/GPU Relax stage");
        }
        fullmag_runner::validate_fem_relaxation_producer_source_scope(fem_plan)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        fullmag_runner::accepted_fem_static_pbc_lane(fem_plan)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    } else if !fem_plan.mesh.periodic_node_pairs.is_empty() {
        // Non-handoff static PBC (Relax or TimeEvolution) requires a qualified native
        // FemStaticPbcLane; certified Relax-to-Eigen handoff additionally requires the
        // runner-emitted FemStaticPbcLane attestation verified in accepted_relax_equilibrium.
        if fullmag_runner::accepted_fem_static_pbc_lane(fem_plan)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?
            .is_none()
        {
            bail!(
                "accepted FEM preflight rejects static PBC without a native FemStaticPbcLane attestation"
            );
        }
    }
    Ok(())
}

fn validate_fem_preparation(
    preparation: &fullmag_application::PreparationReceipt,
    plan: &fullmag_ir::FemPlanIR,
) -> Result<()> {
    if preparation.plan.requested_backend != BackendTarget::Fem
        || preparation.plan.resolved_backend != BackendTarget::Fem
    {
        bail!("accepted FEM CPU receipt has a non-FEM preparation plan");
    }
    let mut spaces = preparation.certificates.iter().filter_map(|c| c.space.as_ref());
    let space = spaces.next().context("missing FEM space preparation")?;
    if spaces.next().is_some() || space.fe_family.as_deref() != Some("H1")
        || space.fe_order != Some(plan.fe_order)
        || !space.local_dof_count.is_some_and(|n| n > 0)
        || !space.true_dof_count.is_some_and(|n| n > 0)
    {
        bail!("accepted FEM receipt must identify exactly one matching H1 space");
    }
    if plan.is_p2_magnetization() {
        let n = u64::try_from(plan.mesh.p2_tet4_dof_count().map_err(anyhow::Error::msg)?)?;
        if space.local_dof_count != Some(n) || space.true_dof_count != Some(n) {
            bail!("P2 preparation is missing vertex or edge coefficients");
        }
    }
    Ok(())
}

fn is_relax_handoff_output(port: &StudyOutputPort) -> bool {
    port.data_kind == StudyPortDataKind::Artifact && port.port_id == FEM_RELAX_STAGE_HANDOFF_PORT_ID
}

pub(crate) fn validate_declared_outputs(outputs: &[StudyOutputPort]) -> Result<()> {
    let mut seen = BTreeSet::new();
    let mut final_state = false;
    for output in outputs {
        if !seen.insert(output.port_id.as_str()) {
            bail!("accepted FEM CPU study declares duplicate output port");
        }
        match output.data_kind {
            StudyPortDataKind::State if output.port_id == "final_state" => {
                final_state = true;
            }
            StudyPortDataKind::State
                if fullmag_session::repository_path::validate_store_id(&output.port_id).is_ok() =>
            {
                // Aliased post-stage SaveState checkpoint port (e.g. MuMax3 `add_save_state`).
            }
            StudyPortDataKind::Scalar if output.port_id == "total_energy" => {}
            StudyPortDataKind::Artifact if is_relax_handoff_output(output) => {}
            _ => bail!(
                "accepted FEM CPU study output `{}` is outside its state, energy and Relax handoff contract",
                output.port_id
            ),
        }
    }
    if !final_state {
        bail!("accepted FEM CPU study must declare final_state as its State output");
    }
    Ok(())
}

fn accepted_plan_digest(accepted_step: &AcceptedWorkerStep) -> String {
    if accepted_step
        .resolved_input
        .plan_fingerprint
        .starts_with("sha256:")
    {
        accepted_step.resolved_input.plan_fingerprint.clone()
    } else {
        format!("sha256:{}", accepted_step.resolved_input.plan_fingerprint)
    }
}

fn is_truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on" | "y"
    )
}

#[cfg(test)]
mod source_contract_tests {
    use super::{
        accepted_gpu_relaxation_algorithm, validate_projected_gradient_bb_receipt,
    };
    use fullmag_ir::RelaxationAlgorithmIR;
    use serde_json::json;

    #[test]
    fn accepted_gpu_scope_admits_pgbb_and_rejects_unqualified_direct_minimizers() {
        assert!(accepted_gpu_relaxation_algorithm(
            RelaxationAlgorithmIR::ProjectedGradientBb
        ));
        assert!(accepted_gpu_relaxation_algorithm(
            RelaxationAlgorithmIR::LlgOverdamped
        ));
        assert!(!accepted_gpu_relaxation_algorithm(
            RelaxationAlgorithmIR::NonlinearCg
        ));
        assert!(!accepted_gpu_relaxation_algorithm(
            RelaxationAlgorithmIR::TangentPlaneImplicit
        ));
        assert!(!accepted_gpu_relaxation_algorithm(
            RelaxationAlgorithmIR::TangentNewton
        ));
    }

    #[test]
    fn projected_gradient_bb_requires_the_typed_native_cuda_receipt() {
        let provenance = json!({
            "execution_engine": "fem_native_gpu",
            "execution_mode": "strict",
            "requested_energy_minimizer": "projected_gradient_bb",
            "resolved_energy_minimizer": "projected_gradient_bb",
            "energy_minimizer_realization": "native_cuda_pgbb",
            "fem_gpu_minimizer_execution_receipt": {
                "schema_version": "fullmag.fem.gpu.minimizer-execution-receipt.v1",
                "algorithm": "projected_gradient_bb",
                "accounting": {
                "requested": "strict_device",
                "resolved": "device_resident",
                "executed": "cuda_fem",
                "execution_class": "device_resident",
                "device_ordinal": 0,
                "precision": "double",
                "integrator": "not_used",
                "required_operator_mask": 1823,
                "resolved_device_operator_mask": 1823,
                "resolved_host_operator_mask": 0,
                "resolved_unknown_operator_mask": 0,
                "executed_device_operator_mask": 1823,
                "executed_host_operator_mask": 0,
                "executed_unknown_operator_mask": 0,
                "fallback_count": 0,
                "accepted_step_count": 1,
                "rejected_attempt_count": 0,
                "failed_attempt_count": 0,
                "hot_loop_compute_h2d_bytes": 0,
                "hot_loop_compute_d2h_bytes": 0,
                "hot_loop_compute_host_sync_count": 0,
                "accounting_valid": true
                }
            }
        });
        assert!(validate_projected_gradient_bb_receipt(
            RelaxationAlgorithmIR::ProjectedGradientBb,
            &provenance
        )
        .is_ok());
        let mut wrong_realization = provenance.clone();
        wrong_realization["energy_minimizer_realization"] = json!("native_mfem_pgbb");
        assert!(validate_projected_gradient_bb_receipt(
            RelaxationAlgorithmIR::ProjectedGradientBb,
            &wrong_realization
        )
        .is_err());
    }

    #[test]
    fn common_worker_retains_stop_completion_and_recovery_fences() {
        let source = include_str!("accepted_study_worker.rs");
        for needle in [
            "finish_worker_control",
            "publish_worker_stopped",
            "CoordinatorPhase::Stopping",
            "WorkerEvent::Completing",
            "recover_completed_worker_execution",
            "WORKER_EXECUTION_STARTED_RECEIPT",
            "WORKER_EXECUTION_COMPLETED_RECEIPT",
        ] {
            assert!(source.contains(needle), "missing lifecycle fence: {needle}");
        }
    }

    #[test]
    fn cancellation_is_structured_before_common_stop_handling() {
        let source = include_str!("accepted_fem_study_worker.rs")
            .split_once("#[cfg(test)]")
            .expect("source contracts follow the production execution adapter")
            .0;
        assert!(source.contains("AcceptedFemExecutionOutcome::Cancelled"));
        assert!(source.contains("FemStaticPbcLane attestation"));
        assert!(source.contains("fullmag_runner::accepted_fem_static_pbc_lane(fem_plan)"));
        assert!(!source.contains("runner was cancelled before final-state publication"));
    }

    #[test]
    fn fem_outputs_keep_the_fixture_public_port_names() {
        let source = include_str!("accepted_fem_study_worker.rs");
        assert!(source.contains("StudyPortDataKind::State if output.port_id == \"final_state\""));
        assert!(source.contains("StudyPortDataKind::Scalar if output.port_id == \"total_energy\""));
    }

    #[test]
    fn validate_declared_outputs_accepts_aliased_save_state_ports_and_rejects_invalid_store_ids() {
        use super::validate_declared_outputs;
        use fullmag_authoring::{StudyOutputPort, StudyPortDataKind};

        let port = |port_id: &str, data_kind: StudyPortDataKind| StudyOutputPort {
            port_id: port_id.to_string(),
            data_kind,
        };
        assert!(validate_declared_outputs(&[
            port("final_state", StudyPortDataKind::State),
            port("m_final", StudyPortDataKind::State),
        ])
        .is_ok());
        assert!(validate_declared_outputs(&[
            port("final_state", StudyPortDataKind::State),
            port("m_final", StudyPortDataKind::State),
            port("total_energy", StudyPortDataKind::Scalar),
        ])
        .is_ok());
        // Missing final_state -> error.
        assert!(validate_declared_outputs(&[port("m_final", StudyPortDataKind::State)]).is_err());
        // Duplicate aliased SaveState port -> error.
        assert!(validate_declared_outputs(&[
            port("final_state", StudyPortDataKind::State),
            port("m_final", StudyPortDataKind::State),
            port("m_final", StudyPortDataKind::State),
        ])
        .is_err());
        // Path-like non-store-id port -> error.
        assert!(validate_declared_outputs(&[
            port("final_state", StudyPortDataKind::State),
            port("states/m0.ovf", StudyPortDataKind::State),
        ])
        .is_err());
    }

    #[test]
    fn fem_outputs_admit_only_the_declared_equilibrium_artifact_port() {
        use super::{validate_declared_outputs, FEM_RELAX_STAGE_HANDOFF_PORT_ID};
        use fullmag_authoring::{StudyOutputPort, StudyPortDataKind};

        let state = StudyOutputPort {
            port_id: "final_state".into(),
            data_kind: StudyPortDataKind::State,
        };
        let handoff = StudyOutputPort {
            port_id: FEM_RELAX_STAGE_HANDOFF_PORT_ID.into(),
            data_kind: StudyPortDataKind::Artifact,
        };
        assert!(validate_declared_outputs(&[state.clone(), handoff.clone()]).is_ok());
        assert!(validate_declared_outputs(&[handoff]).is_err());
        assert!(validate_declared_outputs(&[
            state,
            StudyOutputPort {
                port_id: "artifact".into(),
                data_kind: StudyPortDataKind::Artifact,
            },
        ]).is_err());
    }

    #[test]
    fn deterministic_fem_preflight_precedes_attempt_receipt() {
        let worker = include_str!("accepted_study_worker.rs");
        let fem_start = worker
            .find("fn execute_accepted_fem_worker_start")
            .expect("FEM lifecycle adapter is wired");
        let fem_source = &worker[fem_start..];
        let prepare = fem_source
            .find("prepare_accepted_fem_execution")
            .expect("FEM preparation is explicit");
        let reserve = fem_source
            .find("create_private_attempt_output_dir")
            .expect("FEM lifecycle reserves an attempt directory");
        let started = fem_source
            .find("WORKER_EXECUTION_STARTED_RECEIPT")
            .expect("FEM lifecycle persists a started receipt");
        assert!(prepare < reserve);
        assert!(prepare < started);

        let adapter = include_str!("accepted_fem_study_worker.rs");
        let execute_start = adapter
            .find("pub(crate) fn execute_accepted_fem_attempt")
            .expect("prepared FEM execution entrypoint is present");
        let execute_end = adapter
            .find("pub(crate) fn accepted_state_ref_from_attempt_snapshot")
            .expect("FEM recovery entrypoint is present");
        let execute_source = &adapter[execute_start..execute_end];
        assert!(!execute_source.contains("read_task_preparation_receipt"));
        assert!(!execute_source.contains("materialize_resolved_study_inputs"));
        assert!(!execute_source.contains("resolve_session_runtime_for_plan_and_preview"));
    }

    #[test]
    fn shared_api_and_worker_test_roots_register_the_fem_modules() {
        for source in [
            include_str!("main.rs"),
            include_str!("test_roots/accepted_worker.rs"),
        ] {
            assert!(source.contains("mod accepted_fem_state;"));
            assert!(source.contains("mod accepted_fem_gpu_state;"));
            assert!(source.contains("mod accepted_fem_study_worker;"));
        }
    }

    #[test]
    fn gpu_recovery_rebuilds_against_the_immutable_final_state() {
        let source = include_str!("accepted_fem_study_worker.rs");
        for needle in [
            "RUNNER_FINAL_STATE_FILE",
            "read_explicit_runner_artifact",
            "FemGpuAcceptedStateSnapshotV1::from_magnetization_state",
            "validate_projected_gradient_bb_receipt",
            "rebuilt != snapshot",
            "authoritative device UUID",
        ] {
            assert!(source.contains(needle), "missing GPU recovery fence: {needle}");
        }
    }

    #[test]
    fn gpu_execution_preserves_authored_selection_and_records_managed_override() {
        let source = include_str!("accepted_fem_study_worker.rs");
        assert!(source.contains("runtime_device_override"));
        assert!(source.contains("\"source\": \"managed_launcher\""));
        assert!(source.contains("validate_gpu_study_scope"));
        assert!(!source
            .split_once("#[cfg(test)]")
            .expect("source tests follow the adapter")
            .0
            .contains("runtime_selection"));
    }
}

fn persist_accepted_state_snapshot<T: Serialize>(
    attempt_output_dir: &Path,
    snapshot_file: &str,
    label: &str,
    snapshot: &T,
) -> Result<()> {
    let solver_dir = attempt_output_dir.join("solver");
    match fs::symlink_metadata(&solver_dir) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => bail!("accepted FEM solver receipt directory is not a real directory"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&solver_dir)
                .context("create accepted FEM solver receipt directory")?;
        }
        Err(error) => {
            return Err(error).context("inspect accepted FEM solver receipt directory");
        }
    }
    let path = attempt_output_dir.join(snapshot_file);
    let bytes = serde_json::to_vec_pretty(snapshot)
        .with_context(|| format!("serialize {label} state snapshot"))?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .with_context(|| {
            format!(
                "create {label} state snapshot `{}`",
                path.display()
            )
        })?;
    file.write_all(&bytes)
        .with_context(|| format!("write {label} state snapshot `{}`", path.display()))?;
    file.sync_all()
        .with_context(|| format!("sync {label} state snapshot `{}`", path.display()))?;
    drop(file);
    #[cfg(unix)]
    fs::File::open(&solver_dir)
        .context("open accepted FEM solver receipt directory")?
        .sync_all()
        .context("sync accepted FEM solver receipt directory")?;
    Ok(())
}
