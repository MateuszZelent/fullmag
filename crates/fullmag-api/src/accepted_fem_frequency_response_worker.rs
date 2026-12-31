//! Accepted FEM driven response. Harmonic outputs are analysis artifacts,
//! never a new accepted magnetization state.

use anyhow::{bail, Context, Result};
use fullmag_application::{
    decode_frequency_response_index_bundle, decode_frequency_response_point_bundle,
    encode_frequency_response_index_bundle, encode_frequency_response_point_bundle,
    validate_frequency_response_sweep_bundles, FrequencyResponseBundleIdentity,
    FrequencyResponseBundleManifest, FrequencyResponsePayloadReference,
    FrequencyResponsePointMetadata, FrequencyResponsePointReference, PreparationBinding,
    FREQUENCY_RESPONSE_BUNDLE_MAX_BYTES, FREQUENCY_RESPONSE_CODEC_VERSION,
    FREQUENCY_RESPONSE_INDEX_CODEC_ID, FREQUENCY_RESPONSE_POINT_CODEC_ID,
};
use fullmag_authoring::{StudyOutputPort, StudyPortDataKind};
use fullmag_ir::{BackendPlanIR, BackendTarget, ExecutionMode, ExecutionPrecision};
use fullmag_runner::{
    AcceptedFrequencyResponseArtifactLimits, ArtifactFileBytes, RunStatus, RuntimeEngineId,
    StageFemMeshAsset,
};
use fullmag_runtime_control::{AcceptedStudySnapshot, AcceptedWorkerStep, StudyOutputPayload};
use fullmag_session::SessionStore;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Frozen before the durable started receipt. The common worker owns lifecycle
/// fencing, storage reservation and recovery; this adapter owns no scheduler.
pub(crate) struct PreparedFrequencyResponse {
    pub(crate) case_id: String,
    pub(crate) resolved_device: String,
    pub(crate) lease_gpu_uuid: Option<String>,
    pub(crate) problem: fullmag_ir::ProblemIR,
    pub(crate) execution_plan: fullmag_ir::ExecutionPlanIR,
    pub(crate) stage_mesh: StageFemMeshAsset,
    pub(crate) bundle_identity: FrequencyResponseBundleIdentity,
    pub(crate) artifact_identity: fullmag_runner::eigen::FrequencyDomainArtifactIdentity,
    pub(crate) output_storage_budget: u64,
    pub(crate) required_free_storage_bytes: u64,
    pub(crate) memory_budget: u64,
    pub(crate) artifact_limits: AcceptedFrequencyResponseArtifactLimits,
}

impl PreparedFrequencyResponse {
    pub(crate) fn frequency_plan(&self) -> &fullmag_ir::FemFrequencyResponsePlanIR {
        let BackendPlanIR::FemFrequencyResponse(plan) = &self.execution_plan.backend_plan else {
            unreachable!("prepared driven response retains its plan variant")
        };
        plan
    }
}

pub(crate) enum FrequencyResponseOutcome {
    Completed {
        outputs: Vec<StudyOutputPayload>,
        completed_frequency_count: usize,
    },
    Cancelled {
        completed_frequency_count: usize,
    },
}

pub(crate) fn validate_requested_execution(
    request: &fullmag_application::RequestedExecution,
) -> Result<()> {
    if !matches!(request.backend.as_str(), "fem" | "auto")
        || !matches!(request.device.as_str(), "cpu" | "gpu" | "auto")
        || request.precision != "double"
        || request.mode != "strict"
    {
        bail!(
            "accepted driven response requires (fem|auto)/(cpu|gpu|auto)/double/strict request, got {}/{}/{}/{}",
            request.backend,
            request.device,
            request.precision,
            request.mode,
        );
    }
    Ok(())
}

fn validate_request(
    request: &fullmag_application::RequestedExecution,
    resolved_device: &str,
    gpu_uuid: Option<&str>,
) -> Result<()> {
    validate_requested_execution(request)?;
    match resolved_device {
        "cpu" => {
            if request.device == "gpu" {
                bail!("accepted driven response forbids silent CPU fallback when GPU was explicitly requested");
            }
            if gpu_uuid.is_some() {
                bail!("accepted driven response CPU runtime cannot hold a GPU lease");
            }
        }
        "gpu" => {
            if request.device == "cpu" {
                bail!("accepted driven response CPU request cannot run on a GPU lease");
            }
            if !gpu_uuid.is_some_and(|uuid| !uuid.trim().is_empty()) {
                bail!("accepted driven response GPU runtime requires an authoritative GPU lease UUID");
            }
        }
        other => bail!("accepted driven response resolved unsupported device `{other}`"),
    }
    Ok(())
}

fn validate_terminal_frequency_count(
    completed: u64,
    expected: usize,
    cancelled: bool,
) -> Result<usize> {
    let completed = usize::try_from(completed).context("native frequency count overflow")?;
    if completed > expected || (!cancelled && completed != expected) {
        bail!("native driven response did not complete the exact declared frequency grid");
    }
    Ok(completed)
}

pub(crate) fn requires_relaxation_proof(
    problem: &fullmag_ir::ProblemIR,
    equilibrium: &fullmag_ir::EquilibriumSourceIR,
) -> bool {
    use fullmag_ir::{EquilibriumSourceIR::RelaxedInitialState, StudyIR};
    matches!(equilibrium, RelaxedInitialState)
        || matches!(&problem.study, StudyIR::FrequencyResponse { equilibrium: RelaxedInitialState, .. })
        || problem.problem_meta.runtime_metadata.get("frequency_response_equilibrium_request")
            .and_then(serde_json::Value::as_str) == Some("relaxed_initial_state")
}

pub(crate) fn relaxed_source_step(
    ports: &[fullmag_authoring::StudyInputPort],
    has_overlay: bool,
) -> Result<&str> {
    use fullmag_authoring::{StudyInputPort, StudyInputSource};
    if has_overlay {
        bail!("equilibrium_source='relax' forbids a magnetization overlay");
    }
    match ports {
        [StudyInputPort {
            required: true,
            port_id,
            data_kind: StudyPortDataKind::State,
            source: StudyInputSource::StepOutput { step_id, port, case_id },
        }] if port_id == "initial_state" && port == "final_state" && case_id == "default" => Ok(step_id),
        _ => bail!("equilibrium_source='relax' requires one mandatory StepOutput from Relax final_state/default"),
    }
}

fn matching_relaxation_plan(
    fem: &fullmag_ir::FemPlanIR,
    rf: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> bool {
    use fullmag_ir::{EquilibriumSourceIR, RelaxationAlgorithmIR};
    if !matches!(rf.fe_order, 1 | 2) || fem.fe_order != rf.fe_order || fem.mechanics.is_some() {
        return false;
    }
    let Some(control) = fem.relaxation.as_ref() else { return false; };
    if rf.is_lagrange_consistent() || control.algorithm == RelaxationAlgorithmIR::TangentNewton {
        return rf.is_lagrange_consistent() && fem.is_lagrange_consistent()
            && rf.equilibrium == EquilibriumSourceIR::RelaxedInitialState;
    }
    // Older explicit linear P1 graphs retain the typed request. Validate
    // their producer and completion without narrowing the relaxation method.
    control.algorithm == RelaxationAlgorithmIR::ProjectedGradientBb
        || (rf.fe_order == 1 && rf.mesh.quadratic_geometry.is_none()
            && rf.equilibrium == EquilibriumSourceIR::RelaxedInitialState)
}

fn check_relaxation_dependency(
    accepted: &AcceptedStudySnapshot,
    step: &AcceptedWorkerStep,
    target: &fullmag_authoring::StudyStep,
    predecessor: &str,
) -> Result<()> {
    use fullmag_authoring::{StudyPrimitiveStageKind, StudyStepKind};

    if accepted.run.specification.run_id != step.claim.run_id
        || target.inputs != step.study_inputs
        || !target.completion_dependencies.iter().any(|id| id == predecessor)
    {
        bail!("equilibrium_source='relax' requires a completion dependency in the accepted run");
    }
    let source = accepted.lowered.steps.iter().find(|candidate| candidate.step_id == predecessor)
        .context("relaxation predecessor is absent from the accepted study")?;
    let plan = source.execution_plan.as_ref().context("missing accepted relaxation plan")?;
    let (BackendPlanIR::Fem(fem), BackendPlanIR::FemFrequencyResponse(rf)) =
        (&plan.backend_plan, &step.execution_plan.backend_plan)
    else {
        bail!("equilibrium_source='relax' requires a FEM relaxation and FEM driven response");
    };
    if !source.enabled
        || !matches!(&source.status, fullmag_plan::StudyStepLoweringStatus::Planned)
        || !matches!(&source.kind, StudyStepKind::Primitive { stage_kind: StudyPrimitiveStageKind::Relax })
        || !source.outputs.iter().any(|p| p.port_id == "final_state" && p.data_kind == StudyPortDataKind::State)
        || plan.common.resolved_backend != BackendTarget::Fem
        || !matching_relaxation_plan(fem, rf)
        || rf.mechanical_plan.is_some()
        || !rf.supports_accepted_equilibrium()
    {
        bail!("equilibrium_source='relax' requires matching FEM order and formulation (tangent_newton for consistent P2, PG-BB for mapped or converted Bernstein states)");
    }
    Ok(())
}

// The state bytes and the exact P1/P2 layout were already checked by the
// shared materializer. Read only the pinned manifest and completion metadata.
fn verify_relaxed_final_state(
    store: &SessionStore,
    task: &fullmag_session::FmsTaskCatalogEntry,
    catalog: &fullmag_session::FmsArtifactCatalog,
    step_id: &str,
    input: &fullmag_runtime_control::AcceptedWorkerStateInputProvenance,
    equilibrium_sha256: &str,
) -> Result<()> {
    use fullmag_session::{FmsArtifactStatus, FmsTaskLifecycle};

    if task.lifecycle != FmsTaskLifecycle::Succeeded
        || task.task_id != fullmag_session::task_id_for_study_step(&catalog.run_id, step_id)?
    {
        bail!("equilibrium_source='relax' requires a successful predecessor in this run");
    }
    // Both digests cover every component as little-endian f64, before magnetic compaction.
    if input.values_sha256 != equilibrium_sha256 {
        bail!("the driven equilibrium coefficients differ from Relax final_state");
    }
    let artifact = &input.artifact;
    let published = catalog.entries.iter().filter(|entry| {
        (entry.artifact_id == artifact.artifact_id || entry.artifact_type == "study_output_manifest")
            && entry.task_id == task.task_id
            && Some(entry.attempt_id.as_str()) == task.attempt_id.as_deref()
            && Some(entry.ownership_epoch) == task.ownership_epoch
            && entry.status == FmsArtifactStatus::Published
            && task.artifact_ids.contains(&entry.artifact_id)
    });
    if !published.clone().any(|entry| {
        entry.artifact_id == artifact.artifact_id
            && entry.artifact_type == "state" && artifact.data_kind == "state"
            && entry.content_sha256 == artifact.object_ref
            && entry.object_ref.as_deref() == Some(artifact.object_ref.as_str())
            && entry.study_output.as_ref().is_some_and(|output| {
                output.step_id == step_id && output.port_id == "final_state" && output.case_id == "default"
            })
    }) {
        bail!("the accepted Relax attempt does not pin the consumed final_state");
    }
    let mut manifests = published.filter(|entry| entry.artifact_type == "study_output_manifest");
    let pin = manifests.next().context("missing Relax output manifest")?;
    if manifests.next().is_some() || pin.object_ref.as_deref() != Some(pin.content_sha256.as_str()) {
        bail!("ambiguous or unpinned Relax output manifest");
    }
    let bytes = store.cas().get_bounded(
        &pin.content_sha256, fullmag_session::MAX_TERMINAL_CATALOG_METADATA_BYTES,
    )?.context("Relax output manifest is missing from CAS")?;
    let manifest = fullmag_runtime_control::read_study_output_manifest_projection(&bytes)?;
    if manifest.run_id != catalog.run_id || manifest.task_id != task.task_id
        || manifest.step_id != step_id || manifest.attempt_id != pin.attempt_id
        || manifest.ownership_epoch != pin.ownership_epoch
        || !manifest.outputs.iter().any(|out| {
            out.port_id == "final_state" && out.case_id == "default"
                && out.artifact_id == artifact.artifact_id && out.object_ref == artifact.object_ref
                && out.data_kind == artifact.data_kind && out.codec_id == artifact.codec_id
                && out.codec_version == artifact.codec_version
        })
    {
        bail!("Relax output manifest does not bind the exact consumed final_state");
    }
    let source = manifest.accepted_state_ref.as_ref().context("Relax final_state has no accepted identity")?;
    let evidence = crate::accepted_field_materialization_worker::terminal_completion_for_final_state(
        store, catalog, task, step_id, source, &artifact.object_ref,
    ).context("equilibrium_source='relax' has no unique valid completion proof for this Relax final_state")?;
    if evidence.clock.accepted_step != input.producer_step
        || evidence.clock.time_seconds.to_bits() != input.producer_time_s.to_bits()
        || evidence.solver_dt_s.to_bits() != input.producer_solver_dt_s.to_bits()
    {
        bail!("Relax completion clock differs from the consumed final_state");
    }
    let completion = &evidence.completion;
    if !completion.qualifies_driven_equilibrium() {
        bail!(
            "Relax did not converge for equilibrium_source='relax': reason={:?}, metric={:?}, value={:?}, threshold={:?}",
            completion.reason, completion.metric, completion.metric_value, completion.threshold,
        );
    }
    Ok(())
}

/// Pure accepted-input preflight. No attempt files or native solver calls.
pub(crate) fn prepare(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    step: &AcceptedWorkerStep,
    study_step: &fullmag_authoring::StudyStep,
    case_id: &str,
    runtime: &crate::accepted_study_worker::AcceptedFemRuntime,
    artifact_identity: &fullmag_runner::eigen::FrequencyDomainArtifactIdentity,
    scope_id: &str,
) -> Result<PreparedFrequencyResponse> {
    fullmag_session::repository_path::validate_store_id(case_id)?;
    artifact_identity.validate()?;
    validate_request(
        &step.resolved_input.requested_execution,
        &runtime.resolved_device,
        runtime.gpu_uuid.as_deref(),
    )?;
    if !matches!(
        &study_step.acceptance,
        fullmag_authoring::StudyAcceptancePolicy::Any
    ) || !matches!(
        &study_step.kind,
        fullmag_authoring::StudyStepKind::Primitive {
            stage_kind: fullmag_authoring::StudyPrimitiveStageKind::FrequencyResponse
        }
    ) {
        bail!("driven response requires its explicit primitive and Any acceptance policy");
    }
    if step.until_seconds.is_some()
        || !accepted.run.specification.seeds.is_empty()
        || !step.problem.problem_meta.seeds.is_empty()
        || accepted
            .run
            .specification
            .parameters
            .get(crate::accepted_solver_profile::PARAMETER)
            .is_some()
    {
        bail!("driven response has no time horizon, seed or solver-profile adapter");
    }
    crate::accepted_study_worker::validate_accepted_inspection_run_parameters(
        &accepted.run.specification,
        &step.step_id,
    )?;
    let session_id = accepted
        .run
        .specification
        .parameters
        .pointer("/live_workspace/session_id")
        .and_then(serde_json::Value::as_str)
        .context("accepted driven response requires its immutable UI session binding")?;
    if artifact_identity.session_id != session_id
        || artifact_identity.run_id != step.claim.run_id.as_str()
        || artifact_identity.stage_id != step.step_id
        || artifact_identity.runtime_id
            != format!(
                "runtime:fr:{}:epoch-{}",
                step.claim.attempt_id.as_str(),
                step.claim.ownership_epoch.value()
            )
        || scope_id != "scope:driven-response"
    {
        bail!("driven response artifact identity differs from its immutable accepted attempt");
    }
    let preparation = accepted
        .read_task_preparation_receipt(store, step.claim.task_id.as_str())
        .context("load exact accepted driven-response preparation")?;
    if PreparationBinding::from_receipt(&preparation)? != step.resolved_input.preparation
        || !matches!(preparation.plan.requested_backend, BackendTarget::Fem | BackendTarget::Auto)
        || preparation.plan.resolved_backend != BackendTarget::Fem
    {
        bail!("driven response preparation differs from the durable worker input");
    }
    let spaces = preparation
        .certificates
        .iter()
        .filter_map(|c| c.space.as_ref())
        .collect::<Vec<_>>();
    if spaces.len() != 1
        || spaces[0].fe_family.as_deref() != Some("H1")
        || !matches!(spaces[0].fe_order, Some(1 | 2))
        || !spaces[0].local_dof_count.is_some_and(|n| n > 0)
        || !spaces[0].true_dof_count.is_some_and(|n| n > 0)
    {
        bail!("driven response requires exactly one native H1 preparation certificate");
    }
    let BackendPlanIR::FemFrequencyResponse(request) = &step.execution_plan.backend_plan else {
        bail!("missing accepted FEM driven-response plan");
    };
    let certified_map_plan = crate::accepted_relax_equilibrium::materialize_fmr_map_handoff(store, step)?;
    let (execution_plan, relaxed_input) = if let Some(plan) = certified_map_plan {
        (plan, None)
    } else if requires_relaxation_proof(&step.problem, &request.equilibrium) {
        let predecessor = relaxed_source_step(
            &step.study_inputs,
            step.initial_state_overlay.is_some() || study_step.initial_state_overlay.is_some(),
        )?;
        check_relaxation_dependency(accepted, step, study_step, predecessor)?;
        let materialized = fullmag_runtime_control::materialize_accepted_worker_execution_plan_with_source(
            store, step,
        )?;
        let source = materialized.state_input.context("missing materialized Relax final_state")?;
        if source.input_port != step.study_inputs[0] {
            bail!("materialized Relax final_state differs from the accepted dependency");
        }
        (materialized.execution_plan, Some((predecessor, source)))
    } else {
        (crate::accepted_study_worker::materialize_resolved_study_inputs(store, step)?, None)
    };
    let BackendPlanIR::FemFrequencyResponse(plan) = &execution_plan.backend_plan else {
        bail!("accepted driven response requires its dedicated FEM frequency-response plan");
    };
    if plan.is_lagrange_consistent() {
        if relaxed_input.is_none() || plan.equilibrium != fullmag_ir::EquilibriumSourceIR::RelaxedInitialState {
            bail!("Lagrange P2 RF requires the verified tangent_newton final_state");
        }
    } else if plan.equilibrium != fullmag_ir::EquilibriumSourceIR::Provided
        && !(step.problem.problem_meta.runtime_metadata.contains_key("fmr_map")
            && plan.equilibrium == fullmag_ir::EquilibriumSourceIR::RelaxedInitialState
            && fullmag_runner::frequency_response_equilibrium_verified(plan))
    {
        bail!("accepted driven response requires a materialized equilibrium M0 before execution");
    }
    validate_plan_scope(&step.problem, &execution_plan, &runtime.resolved_device)?;
    if spaces[0].fe_order != Some(plan.fe_order) {
        bail!("driven-response preparation differs from the requested magnetization order");
    }
    if plan.fe_order == 2 {
        let n = u64::try_from(plan.mesh.p2_tet4_dof_count().map_err(anyhow::Error::msg)?)?;
        if spaces[0].local_dof_count != Some(n) || spaces[0].true_dof_count != Some(n)
            || u64::try_from(plan.equilibrium_magnetization.len())? != n
        {
            bail!("P2 RF preparation and equilibrium require the same full vertex and edge space");
        }
    }
    validate_declared_outputs(&study_step.outputs, plan.frequencies_hz.values_hz.len())?;
    let descriptor = fullmag_runner::frequency_response_input_descriptor(plan)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    if let Some((predecessor, source)) = relaxed_input {
        let run_id = step.claim.run_id.as_str();
        let task_id = fullmag_session::task_id_for_study_step(run_id, predecessor)?;
        let run = store.read_run_catalog(run_id)?.context("missing accepted Relax run catalog")?;
        let task = run.tasks.iter().find(|t| t.task_id == task_id)
            .context("missing Relax task in the accepted run")?;
        let artifacts = store.read_artifact_catalog(run_id)?.context("missing Relax artifact catalog")?;
        verify_relaxed_final_state(store, task, &artifacts, predecessor, &source, &descriptor.equilibrium_sha256)?;
    }
    let plan_digest = if step.resolved_input.plan_fingerprint.starts_with("sha256:") {
        step.resolved_input.plan_fingerprint.clone()
    } else {
        format!("sha256:{}", step.resolved_input.plan_fingerprint)
    };
    let equilibrium_verified = fullmag_runner::frequency_response_equilibrium_verified(plan);
    let bundle_identity = FrequencyResponseBundleIdentity {
        session_id: artifact_identity.session_id.clone(),
        run_id: artifact_identity.run_id.clone(),
        task_id: step.claim.task_id.as_str().to_owned(),
        stage_id: artifact_identity.stage_id.clone(),
        scope_id: scope_id.to_owned(),
        runtime_id: artifact_identity.runtime_id.clone(),
        attempt_id: step.claim.attempt_id.as_str().to_owned(),
        ownership_epoch: step.claim.ownership_epoch.value(),
        case_id: case_id.to_owned(),
        plan_fingerprint: plan_digest,
        topology_fingerprint: descriptor.topology_fingerprint,
        equilibrium_sha256: descriptor.equilibrium_sha256,
        equilibrium_verified,
    };
    let memory_budget = step.claim.lease.budget.memory_bytes;
    let artifact_limits = artifact_limits(memory_budget, step.claim.lease.budget.storage_bytes);
    let output_storage_budget = artifact_limits.max_total_output_bytes;
    let estimate =
        fullmag_runner::preflight_frequency_response_artifact_resources(plan, artifact_limits)
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    if estimate.bernstein_solver_reserved_bytes > memory_budget {
        if plan.is_lagrange_consistent() {
            bail!(
                "Lagrange CPU direct factorization reserves {} bytes, accepted lease covers {} bytes. Request more memory. fallback=none",
                estimate.bernstein_solver_reserved_bytes, memory_budget,
            );
        }
        bail!(
            "Bernstein CPU GMRES reserves {} bytes including {} bytes for iterations, accepted lease covers {} bytes. Reduce solver_restart_iterations or request more memory. fallback=none",
            estimate.bernstein_solver_reserved_bytes, estimate.bernstein_gmres_min_bytes, memory_budget,
        );
    }
    let required_free_storage_bytes = storage_reservation_bytes(estimate)
        .context("driven-response storage reserve overflow")?;
    if required_free_storage_bytes > step.claim.lease.budget.storage_bytes {
        bail!("driven-response native and published closure exceed accepted scratch budget");
    }
    let stage_mesh = StageFemMeshAsset::build_from_backend_plan(&execution_plan.backend_plan)
        .context("driven-response stage mesh identity missing")?;
    let mut problem = step.problem.clone();
    problem.problem_meta.runtime_metadata.insert(
        "runtime_device_override".into(),
        serde_json::json!({"device": runtime.resolved_device, "source": "managed_launcher"}),
    );
    validate_native_runtime(&problem, &execution_plan, Some(&runtime.resolved_device))?;
    Ok(PreparedFrequencyResponse {
        case_id: case_id.to_owned(),
        resolved_device: runtime.resolved_device.clone(),
        lease_gpu_uuid: runtime.gpu_uuid.clone(),
        problem,
        execution_plan,
        stage_mesh,
        bundle_identity,
        artifact_identity: artifact_identity.clone(),
        output_storage_budget,
        required_free_storage_bytes,
        memory_budget,
        artifact_limits,
    })
}

/// Validate the future P2 layout on a private copy only. The worker must
/// still materialize and verify the actual predecessor's final state.
pub(crate) fn live_preflight_plan<'a>(
    execution: &'a fullmag_ir::ExecutionPlanIR,
    inputs: &[fullmag_authoring::StudyInputPort],
) -> Result<std::borrow::Cow<'a, fullmag_ir::ExecutionPlanIR>> {
    let BackendPlanIR::FemFrequencyResponse(plan) = &execution.backend_plan else {
        bail!("expected a FEM frequency-response plan");
    };
    if plan.fe_order != 2 || plan.equilibrium_magnetization.len() != plan.mesh.nodes.len()
        || !inputs.iter().any(|input| {
            input.required && matches!(input.data_kind, StudyPortDataKind::State | StudyPortDataKind::InitialState)
                && matches!(&input.source, fullmag_authoring::StudyInputSource::StepOutput { port, .. }
                    if port == "final_state")
        })
    {
        return Ok(std::borrow::Cow::Borrowed(execution));
    }
    let space = fullmag_runner::p2_magnetization_space(&plan.mesh)
        .map_err(|error| anyhow::anyhow!(error.message))?;
    let expanded = space.expand_initial(&plan.equilibrium_magnetization)
        .map_err(|error| anyhow::anyhow!(error.message))?;
    let mut preview = execution.clone();
    let BackendPlanIR::FemFrequencyResponse(response) = &mut preview.backend_plan else { unreachable!() };
    response.equilibrium_magnetization = expanded;
    Ok(std::borrow::Cow::Owned(preview))
}

pub(crate) fn preflight_live_resources(
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    inputs: &[fullmag_authoring::StudyInputPort],
) -> Result<fullmag_runner::AcceptedFrequencyResponseResourceEstimate, fullmag_runner::RunError> {
    // Provided P2 may already have V+E coefficients while still waiting for
    // final_state. Only an authored state is fully known before materialization.
    let pending = inputs.iter().any(|input| {
        matches!(input.data_kind, StudyPortDataKind::InitialState | StudyPortDataKind::State)
            && !matches!(&input.source, fullmag_authoring::StudyInputSource::AuthoredInitialState { .. })
    });
    if pending {
        fullmag_runner::AcceptedFrequencyResponseResourceEstimate::for_pending_state_input(
            plan, Default::default(),
        )
    } else {
        fullmag_runner::preflight_frequency_response_artifact_resources(plan, Default::default())
    }
}

pub(crate) fn storage_reservation_bytes(
    estimate: fullmag_runner::AcceptedFrequencyResponseResourceEstimate,
) -> Option<u64> {
    estimate.native_output_bytes_upper_bound.checked_mul(2)?
        .checked_add(estimate.publisher_output_bytes_upper_bound.checked_mul(4)?)?
        .checked_add(estimate.scratch_bytes_upper_bound)
}

pub(crate) fn validate_native_runtime(
    problem: &fullmag_ir::ProblemIR,
    execution_plan: &fullmag_ir::ExecutionPlanIR,
    expected_device: Option<&str>,
) -> Result<String> {
    let preflight = fullmag_runner::resolve_session_runtime_for_plan_and_preview(
        problem, execution_plan, u64::MAX,
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let expected_engine = match preflight.resolved_device.as_str() {
        "cpu" => RuntimeEngineId::FemFrequencyResponseProductionCpu.as_str(),
        "gpu" => RuntimeEngineId::FemFrequencyResponseProductionGpu.as_str(),
        other => bail!("accepted driven response resolved unsupported native device `{other}`"),
    };
    if let Some(expected) = expected_device {
        if preflight.resolved_device != expected {
            bail!(
                "accepted driven response expected native device `{expected}`; resolved `{}` (fallback {:?})",
                preflight.resolved_device,
                preflight.resolved_fallback,
            );
        }
    }
    if matches!(
        &execution_plan.backend_plan,
        BackendPlanIR::FemFrequencyResponse(plan)
            if plan.requested_device == fullmag_ir::ExecutionDevice::Gpu
    ) && preflight.resolved_device != "gpu"
    {
        bail!(
            "accepted driven response forbids CPU fallback when GPU was explicitly requested (resolved `{}`)",
            preflight.resolved_device,
        );
    }
    if preflight.resolved_backend != "fem"
        || preflight.resolved_precision != "double"
        || preflight.resolved_engine_id.as_deref() != Some(expected_engine)
        || (preflight.requested_device != "auto" && preflight.resolved_fallback.is_some())
    {
        bail!(
            "accepted driven response expected native FEM/{}/double engine {expected_engine}; resolved {}/{}/{} engine {:?}, fallback {:?}",
            preflight.resolved_device,
            preflight.resolved_backend,
            preflight.resolved_device,
            preflight.resolved_precision,
            preflight.resolved_engine_id,
            preflight.resolved_fallback,
        );
    }
    Ok(preflight.resolved_device)
}

pub(crate) fn validate_plan_scope(
    problem: &fullmag_ir::ProblemIR,
    execution_plan: &fullmag_ir::ExecutionPlanIR,
    requested_device: &str,
) -> Result<()> {
    let BackendPlanIR::FemFrequencyResponse(plan) = &execution_plan.backend_plan else {
        bail!("expected a FEM frequency-response plan");
    };
    fullmag_runner::validate_accepted_frequency_response_physics(plan)?;
    if !matches!(problem.backend_policy.requested_backend, BackendTarget::Fem | BackendTarget::Auto)
        || problem.backend_policy.execution_precision != ExecutionPrecision::Double
        || problem.validation_profile.execution_mode != ExecutionMode::Strict
        || !matches!(execution_plan.common.requested_backend, BackendTarget::Fem | BackendTarget::Auto)
        || execution_plan.common.resolved_backend != BackendTarget::Fem
        || execution_plan.common.execution_mode != ExecutionMode::Strict
        || plan.precision != ExecutionPrecision::Double
        || !plan.supports_accepted_equilibrium()
        || problem.requests_lagrange_consistent() != plan.is_lagrange_consistent()
    {
        bail!("accepted driven response requires H1 double/strict FEM and matching formulations. P1 accepts Provided or RelaxedInitialState, Bernstein P2 requires Provided and Lagrange P2 requires RelaxedInitialState.");
    }

    // Both P2 formulations require the full vertex + edge state. Only
    // Bernstein uses the legacy Provided port without a relaxation proof.
    if plan.fe_order == 2
        && (requested_device != "cpu"
            || plan.requested_device != fullmag_ir::ExecutionDevice::Cpu
            || plan.spin_wave_bc.kind() != fullmag_ir::SpinWaveBoundaryKindIR::Free)
    {
        bail!("accepted P2 driven response requires explicit CPU, matching equilibrium and free spin-wave boundaries");
    }

    let is_gamma = plan
        .k_sampling
        .as_ref()
        .is_none_or(fullmag_ir::KSamplingIR::is_single_gamma);
    match plan.spin_wave_bc.kind() {
        fullmag_ir::SpinWaveBoundaryKindIR::Free => {
            if !is_gamma
                || plan.magnetostatic_bc != fullmag_ir::MagnetostaticBoundaryConditionIR::Open
                || !plan.mesh.periodic_node_pairs.is_empty()
                || !plan.mesh.periodic_boundary_pairs.is_empty()
                || !plan.periodic_constraint_sets.is_empty()
            {
                bail!("accepted driven response with free spin-wave BC requires open magnetostatic BC, k=0, and no periodic constraints");
            }
        }
        fullmag_ir::SpinWaveBoundaryKindIR::Periodic => {
            if !is_gamma
                || !matches!(
                    plan.magnetostatic_bc,
                    fullmag_ir::MagnetostaticBoundaryConditionIR::Open
                        | fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0
                )
                || plan.mesh.periodic_node_pairs.is_empty()
            {
                bail!("accepted driven response with periodic spin-wave BC requires k=0, periodic_node_pairs, and open or periodic_airbox_k0 magnetostatic BC");
            }
            if plan.magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0
                && plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
            {
                bail!("accepted driven response with periodic_airbox_k0 requires a shared-domain airbox mesh");
            }
        }
        fullmag_ir::SpinWaveBoundaryKindIR::Floquet => {
            if !matches!(
                plan.magnetostatic_bc,
                fullmag_ir::MagnetostaticBoundaryConditionIR::Open
                    | fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
            ) || plan.mesh.periodic_node_pairs.is_empty()
                || plan.mesh.periodic_boundary_pairs.is_empty()
                || plan.mesh.periodic_boundary_pairs.iter().any(|pair| {
                    pair.translation.is_none_or(|t| !t.iter().all(|v| v.is_finite()))
                })
                || !matches!(
                    plan.k_sampling,
                    Some(fullmag_ir::KSamplingIR::Single { k_vector })
                        if k_vector.iter().all(|v| v.is_finite())
                )
            {
                bail!("accepted driven response with floquet spin-wave BC requires periodic pair translations, periodic_node_pairs, and a finite single k-vector");
            }
            if plan.magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox {
                if is_gamma
                    || plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
                    || requested_device == "cpu"
                    || plan.requested_device == fullmag_ir::ExecutionDevice::Cpu
                {
                    bail!("accepted driven response with floquet_airbox requires nonzero k, a shared-domain airbox mesh, and a GPU execution path");
                }
            }
        }
        _ => {
            bail!("accepted driven response supports free, periodic, or floquet spin-wave boundary conditions only");
        }
    }

    match requested_device {
        "cpu" => {
            if plan.requested_device == fullmag_ir::ExecutionDevice::Gpu {
                bail!("accepted driven response plan requires GPU; CPU fallback is forbidden");
            }
        }
        "gpu" => {
            if plan.requested_device == fullmag_ir::ExecutionDevice::Cpu {
                bail!("accepted driven response plan requires CPU; GPU lease mismatch");
            }
        }
        "auto" => {}
        other => bail!("accepted driven response received unsupported device `{other}`"),
    }

    let uses_periodic_airbox = matches!(
        plan.magnetostatic_bc,
        fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0
            | fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
    );
    let gpu_eligible = requested_device != "cpu"
        && plan.requested_device != fullmag_ir::ExecutionDevice::Cpu;
    match plan.solver_policy.as_ref().and_then(|policy| policy.method) {
        None | Some(fullmag_ir::FrequencyResponseSolverMethodIR::Auto) => {}
        Some(fullmag_ir::FrequencyResponseSolverMethodIR::GpuOperatorHostKrylov)
        | Some(fullmag_ir::FrequencyResponseSolverMethodIR::GpuSparseDirect) => {
            if !gpu_eligible {
                bail!("accepted driven response GPU solver methods (gpu_operator_host_krylov / gpu_sparse_direct) require a GPU request and non-CPU plan");
            }
        }
        Some(fullmag_ir::FrequencyResponseSolverMethodIR::LagrangeDirectFp32) => {
            if !plan.is_lagrange_consistent()
                || plan.equilibrium != fullmag_ir::EquilibriumSourceIR::RelaxedInitialState
            {
                bail!("lagrange_direct_fp32 requires a matching Lagrange P2 relaxation");
            }
        }
        Some(fullmag_ir::FrequencyResponseSolverMethodIR::SchurReduced) => {
            if !uses_periodic_airbox {
                bail!("accepted driven response solver_method=schur_reduced requires periodic_airbox_k0 or floquet_airbox");
            }
        }
        Some(other) => {
            bail!(
                "accepted driven response does not admit solver_method={other:?}; supported production methods are auto, gpu_operator_host_krylov, gpu_sparse_direct (cuDSS), schur_reduced and lagrange_direct_fp32"
            );
        }
    }
    Ok(())
}

pub(crate) fn artifact_limits(
    memory_bytes: u64,
    storage_bytes: u64,
) -> AcceptedFrequencyResponseArtifactLimits {
    AcceptedFrequencyResponseArtifactLimits {
        max_total_output_bytes: (storage_bytes / 2).min(memory_bytes / 8),
        max_peak_working_bytes: memory_bytes / 2,
        max_native_source_bytes: storage_bytes / 2,
        max_native_dense_json_bytes: memory_bytes / 2,
        ..Default::default()
    }
}

/// Fail before native writer side effects: its fixed path buffers require room
/// for the deepest Zarr metadata member and the terminating NUL byte.
pub(crate) fn validate_native_output_path(root: &Path, frequency_count: usize) -> Result<()> {
    let index = frequency_count
        .checked_sub(1)
        .context("empty driven-response frequency grid")?;
    let longest = root.join(format!(
        "response/field_payloads.zarr/frequency_{index:04}/vector_tangent_complex/.zarray"
    ));
    let text = longest
        .to_str()
        .context("native driven-response output path must be UTF-8")?;
    if !root.is_absolute() || text.as_bytes().contains(&0) {
        bail!("native driven-response output needs an absolute path without a NUL byte");
    }
    if text.len() >= 4096 {
        bail!("native driven-response output path exceeds 4095 bytes including the frequency payload suffix");
    }
    Ok(())
}

fn validate_response_generation_path(destination: &Path, frequency_count: usize) -> Result<()> {
    use fullmag_session::frequency_domain_artifact_generation::GENERATION_DIRECTORY;
    // The final SHA-256 directory is longer than .stage-<pid>-<uuid>.
    // Both contain the same deepest Zarr member as the native tree.
    let generation = destination.join(GENERATION_DIRECTORY).join("0".repeat(64));
    validate_native_output_path(&generation, frequency_count)
}

pub(crate) fn validate_response_output_paths(
    native: &Path,
    project: &Path,
    attempt: &Path,
    frequency_count: usize,
) -> Result<()> {
    validate_native_output_path(native, frequency_count)?;
    for (root, label) in [
        (native.join("published"), "staged"),
        (project.join("published"), "project"),
        (attempt.join("analysis"), "attempt"),
    ] {
        validate_response_generation_path(&root, frequency_count)
            .map_err(|error| anyhow::anyhow!("invalid {label} driven-response generation path: {error}"))?;
    }
    Ok(())
}

pub(crate) fn execute(
    prepared: &PreparedFrequencyResponse,
    native_root: &Path,
    autosave_root: &Path,
    interrupt: Option<&AtomicBool>,
    on_progress: impl FnMut(fullmag_runner::StepUpdate) -> fullmag_runner::StepAction + Send,
) -> Result<FrequencyResponseOutcome> {
    let plan = prepared.frequency_plan();
    validate_native_output_path(native_root, plan.frequencies_hz.values_hz.len())?;
    if interrupt.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Ok(FrequencyResponseOutcome::Cancelled {
            completed_frequency_count: 0,
        });
    }
    let result = fullmag_runner::run_planned_problem_with_live_preview_and_artifact_identity(
        &prepared.problem,
        &prepared.execution_plan,
        Some(&prepared.stage_mesh.identity),
        0.0,
        native_root,
        autosave_root,
        u64::MAX,
        &fullmag_runner::DisplaySelectionState::default,
        interrupt,
        false,
        on_progress,
        &prepared.artifact_identity,
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()))
    .context("execute accepted native driven response")?;
    let cancelled = result.status == RunStatus::Cancelled;
    if !cancelled && result.status != RunStatus::Completed {
        bail!("native driven response failed");
    }
    let count = validate_terminal_frequency_count(
        result
            .steps
            .last()
            .context("native response has no terminal frequency count")?
            .step,
        plan.frequencies_hz.values_hz.len(),
        cancelled,
    )?;
    // final_magnetization is the input M0 in this native workflow, not an output state.
    drop(result);
    if cancelled || interrupt.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Ok(FrequencyResponseOutcome::Cancelled {
            completed_frequency_count: count,
        });
    }
    let published_root = native_root.join("published");
    let artifacts = fullmag_runner::collect_publish_accepted_frequency_response_artifacts(
        plan,
        &prepared.artifact_identity,
        native_root,
        &published_root,
        prepared.artifact_limits,
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    if artifacts.points.len() != count {
        bail!("published point count differs from native completion");
    }
    let native_execution_uuid_verified = match (
        prepared.lease_gpu_uuid.as_deref(),
        artifacts.native_execution_gpu_uuid.as_deref(),
    ) {
        (Some(lease), Some(native)) => lease == native,
        _ => false,
    };
    let metadata = serde_json::json!({
        "requested_device": prepared.frequency_plan().requested_device,
        "resolved_device": prepared.resolved_device,
        "resolved_execution_lane": artifacts.resolved_execution_lane,
        "executed_realization": artifacts.executed_realization,
        "lease_gpu_uuid": prepared.lease_gpu_uuid,
        "native_execution_uuid_verified": native_execution_uuid_verified,
        "alpha": plan.material.damping, "gamma0_m_per_a_s": plan.gyromagnetic_ratio,
        "bias_a_per_m": plan.external_field, "excitation": plan.excitation,
        "equilibrium_verified": prepared.bundle_identity.equilibrium_verified,
    });
    let mut outputs = Vec::with_capacity(count + 1);
    let mut references = Vec::with_capacity(count);
    for point in artifacts.points {
        let port_id = format!("response-frequency-{:06}", point.frequency_index);
        let (payloads, files) = bundle_files(point.files)?;
        let manifest = FrequencyResponseBundleManifest {
            schema_version: "fullmag.fem.driven_response_point.v1".into(),
            status: "complete".into(),
            study_product: "driven_response".into(),
            identity: prepared.bundle_identity.clone(),
            frequency_count: count as u64,
            payloads,
            native_metadata: metadata.clone(),
            point: Some(FrequencyResponsePointMetadata {
                index: point.frequency_index,
                frequency_hz: point.frequency_hz,
                port_id: port_id.clone(),
                converged: point.converged,
                relative_residual_l2: point.relative_residual_l2_norm,
                solver_relative_tolerance: point.solver_relative_tolerance,
            }),
            points: Vec::new(),
        };
        let bytes = encode_frequency_response_point_bundle(
            &serde_json::to_vec(&manifest)?,
            &files,
            usize::try_from(prepared.artifact_limits.max_point_bundle_bytes)?,
        )?;
        references.push(FrequencyResponsePointReference {
            index: point.frequency_index,
            frequency_hz: point.frequency_hz,
            port_id: port_id.clone(),
            bundle_sha256: fullmag_session::hex_sha256(&bytes),
        });
        outputs.push(StudyOutputPayload {
            port_id,
            case_id: prepared.case_id.clone(),
            codec_id: FREQUENCY_RESPONSE_POINT_CODEC_ID.into(),
            codec_version: FREQUENCY_RESPONSE_CODEC_VERSION.into(),
            bytes,
        });
    }
    let (payloads, files) = bundle_files(artifacts.global_files)?;
    let mut metadata = metadata;
    metadata["generation"] = serde_json::to_value(&artifacts.artifact_generation)?;
    let manifest = FrequencyResponseBundleManifest {
        schema_version: "fullmag.fem.driven_response_index.v1".into(),
        status: "complete".into(),
        study_product: "driven_response".into(),
        identity: prepared.bundle_identity.clone(),
        frequency_count: count as u64,
        payloads,
        native_metadata: metadata,
        point: None,
        points: references,
    };
    let manifest_bytes = serde_json::to_vec(&manifest)?;
    if manifest_bytes.len() as u64 > prepared.artifact_limits.max_index_bytes {
        bail!("driven-response index metadata byte limit");
    }
    let bytes = encode_frequency_response_index_bundle(
        &manifest_bytes,
        &files,
        usize::try_from(prepared.artifact_limits.max_global_bundle_bytes)?,
    )?;
    outputs.insert(
        0,
        StudyOutputPayload {
            port_id: "response".into(),
            case_id: prepared.case_id.clone(),
            codec_id: FREQUENCY_RESPONSE_INDEX_CODEC_ID.into(),
            codec_version: FREQUENCY_RESPONSE_CODEC_VERSION.into(),
            bytes,
        },
    );
    drop(files);
    validate_outputs(
        &outputs,
        &prepared.bundle_identity,
        plan,
        prepared.output_storage_budget,
        prepared.memory_budget,
    )?;
    Ok(FrequencyResponseOutcome::Completed {
        outputs,
        completed_frequency_count: count,
    })
}

fn bundle_files(
    files: Vec<ArtifactFileBytes>,
) -> Result<(
    BTreeMap<String, FrequencyResponsePayloadReference>,
    BTreeMap<String, Vec<u8>>,
)> {
    let mut payloads = BTreeMap::new();
    let mut bytes = BTreeMap::new();
    for file in files {
        let reference = FrequencyResponsePayloadReference {
            byte_length: u64::try_from(file.bytes.len())?,
            sha256: fullmag_session::hex_sha256(&file.bytes),
            role: file.role.bundle_role().into(),
        };
        if payloads
            .insert(file.relative_path.clone(), reference)
            .is_some()
            || bytes.insert(file.relative_path, file.bytes).is_some()
        {
            bail!("duplicate published driven-response file");
        }
    }
    Ok((payloads, bytes))
}

/// Validate immutable CAS outputs on initial publication and recovery, before
/// any replay decision. Aggregate bytes are bounded before decoder allocations.
pub(crate) fn validate_outputs(
    outputs: &[StudyOutputPayload],
    expected_identity: &FrequencyResponseBundleIdentity,
    plan: &fullmag_ir::FemFrequencyResponsePlanIR,
    max_output_bytes: u64,
    memory_budget: u64,
) -> Result<()> {
    let ports = outputs
        .iter()
        .map(|p| StudyOutputPort {
            port_id: p.port_id.clone(),
            data_kind: StudyPortDataKind::Artifact,
        })
        .collect::<Vec<_>>();
    validate_declared_outputs(&ports, plan.frequencies_hz.values_hz.len())?;
    let total = outputs
        .iter()
        .try_fold(0_u64, |n, output| n.checked_add(output.bytes.len() as u64))
        .context("driven-response result size overflow")?;
    if total > max_output_bytes || total.checked_mul(4).is_none_or(|n| n > memory_budget) {
        bail!("driven-response recovery exceeds aggregate output or peak RAM budget");
    }
    let map_working_bytes = u64::try_from(plan.equilibrium_magnetization.len())?
        .checked_mul(16)
        .context("driven-response input-map bound overflow")?;
    if map_working_bytes > memory_budget / 4 {
        bail!("driven-response recovery input map exceeds peak RAM reserve");
    }
    let descriptor = fullmag_runner::frequency_response_input_descriptor(plan)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let expected_equilibrium_verified =
        fullmag_runner::frequency_response_equilibrium_verified(plan);
    if expected_identity.topology_fingerprint != descriptor.topology_fingerprint
        || expected_identity.equilibrium_sha256 != descriptor.equilibrium_sha256
        || expected_identity.equilibrium_verified != expected_equilibrium_verified
    {
        bail!("driven-response recovered identity differs from the exact equilibrium input");
    }
    let mut decoded_index = None;
    let mut decoded_points = BTreeMap::new();
    for output in outputs {
        if output.case_id != expected_identity.case_id
            || output.codec_version != FREQUENCY_RESPONSE_CODEC_VERSION
        {
            bail!("driven-response output case or codec version differs from accepted identity");
        }
        if output.port_id == "response" {
            if output.codec_id != FREQUENCY_RESPONSE_INDEX_CODEC_ID {
                bail!("driven-response index codec mismatch");
            }
            decoded_index = Some(decode_frequency_response_index_bundle(
                &output.bytes,
                FREQUENCY_RESPONSE_BUNDLE_MAX_BYTES,
            )?);
        } else {
            if output.codec_id != FREQUENCY_RESPONSE_POINT_CODEC_ID {
                bail!("driven-response point codec mismatch");
            }
            let bundle = decode_frequency_response_point_bundle(
                &output.bytes,
                FREQUENCY_RESPONSE_BUNDLE_MAX_BYTES,
            )?;
            let point = bundle
                .manifest()
                .point
                .as_ref()
                .context("driven-response point metadata missing")?;
            if output.port_id != point.port_id {
                bail!("driven-response outer port differs from point metadata");
            }
            decoded_points.insert(point.index, bundle);
        }
    }
    let index = decoded_index.context("driven-response index output missing")?;
    if &index.manifest().identity != expected_identity {
        bail!("driven-response immutable bundle identity mismatch");
    }
    let points = decoded_points.into_values().collect::<Vec<_>>();
    validate_frequency_response_sweep_bundles(
        &index,
        &points,
        &plan.frequencies_hz.values_hz,
        max_output_bytes,
    )?;
    Ok(())
}

/// Rebuild the exact published closure from immutable typed CAS bytes. This
/// operation never reads a mutable native attempt and never calls the solver.
pub(crate) fn restore_published_closure(
    outputs: &[StudyOutputPayload],
    prepared: &PreparedFrequencyResponse,
    destination: &Path,
) -> Result<fullmag_runner::artifact_generation::GenerationCommit> {
    use fullmag_runner::artifact_generation::{
        GenerationCommit, GenerationMember, PublicationOwner,
    };
    validate_response_generation_path(destination, prepared.frequency_plan().frequencies_hz.values_hz.len())
        .context("invalid restored driven-response generation path")?;
    validate_outputs(
        outputs,
        &prepared.bundle_identity,
        prepared.frequency_plan(),
        prepared.output_storage_budget,
        prepared.memory_budget,
    )?;
    let mut expected: Option<GenerationCommit> = None;
    let mut files = BTreeMap::new();
    let mut members = BTreeMap::new();
    for output in outputs {
        let bundle = if output.port_id == "response" {
            decode_frequency_response_index_bundle(
                &output.bytes,
                FREQUENCY_RESPONSE_BUNDLE_MAX_BYTES,
            )?
        } else {
            decode_frequency_response_point_bundle(
                &output.bytes,
                FREQUENCY_RESPONSE_BUNDLE_MAX_BYTES,
            )?
        };
        if output.port_id == "response" {
            expected = Some(serde_json::from_value(
                bundle
                    .manifest()
                    .native_metadata
                    .get("generation")
                    .cloned()
                    .context("driven-response immutable generation metadata missing")?,
            )?);
        }
        for (path, payload) in bundle.payloads() {
            let member = GenerationMember {
                byte_length: u64::try_from(payload.len())?,
                sha256: fullmag_session::frequency_domain_artifact_generation::digest(payload),
            };
            if members.insert(path.clone(), member).is_some()
                || files.insert(path.clone(), payload.clone()).is_some()
            {
                bail!("recovered driven-response closure contains duplicate paths");
            }
        }
    }
    let expected = expected.context("driven-response immutable index generation missing")?;
    let owner = PublicationOwner {
        run_id: prepared.bundle_identity.run_id.clone(),
        stage_id: prepared.bundle_identity.stage_id.clone(),
        stage_kind: "frequency_response".into(),
    };
    if expected.content.producer.as_ref() != Some(&owner)
        || expected.content.members != members
        || fullmag_session::frequency_domain_artifact_generation::generation_id(&expected.content)?
            != expected.generation_id
    {
        bail!("recovered driven-response closure differs from the immutable generation");
    }
    let published =
        fullmag_runner::artifact_generation::publish_immutable(destination, Some(owner), files)?;
    if published != expected {
        bail!("restored driven-response generation identity changed");
    }
    Ok(published)
}

pub(crate) fn validate_declared_outputs(
    outputs: &[StudyOutputPort],
    frequency_count: usize,
) -> Result<()> {
    if frequency_count == 0 || frequency_count.checked_add(1) != Some(outputs.len()) {
        bail!("driven response requires one index and one artifact per frequency");
    }
    let mut seen = std::collections::BTreeSet::new();
    for output in outputs {
        if output.data_kind != StudyPortDataKind::Artifact || !seen.insert(output.port_id.as_str())
        {
            bail!("driven-response ports must be unique analysis artifacts");
        }
        if output.port_id == "response" {
            continue;
        }
        let index = output
            .port_id
            .strip_prefix("response-frequency-")
            .and_then(|suffix| suffix.parse::<usize>().ok());
        if !index.is_some_and(|index| {
            index < frequency_count && output.port_id == format!("response-frequency-{index:06}")
        }) {
            bail!("driven-response output does not name a declared frequency");
        }
    }
    if !seen.contains("response") {
        bail!("driven response requires its index artifact");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn final_state_port() -> fullmag_authoring::StudyInputPort {
        fullmag_authoring::StudyInputPort {
            port_id: "initial_state".into(),
            required: true,
            data_kind: StudyPortDataKind::State,
            source: fullmag_authoring::StudyInputSource::StepOutput {
                step_id: "step".into(), port: "final_state".into(), case_id: "default".into(),
            },
        }
    }

    #[test]
    fn only_a_relaxed_request_requires_the_unmodified_step_output() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        use fullmag_ir::EquilibriumSourceIR::{Provided, RelaxedInitialState};
        assert!(!requires_relaxation_proof(&problem, &Provided));
        // A P1 explicit graph can retain the typed request. A missing
        // conversion marker must not let it bypass the terminal proof.
        assert!(requires_relaxation_proof(&problem, &RelaxedInitialState));
        let key = "frequency_response_equilibrium_request";
        problem.problem_meta.runtime_metadata.insert(key.into(), serde_json::json!("provided"));
        assert!(!requires_relaxation_proof(&problem, &Provided));
        assert!(requires_relaxation_proof(&problem, &RelaxedInitialState));
        problem.problem_meta.runtime_metadata.insert(key.into(), serde_json::json!("relaxed_initial_state"));
        assert!(requires_relaxation_proof(&problem, &Provided));

        let port = final_state_port();
        assert_eq!(relaxed_source_step(&[port.clone()], false).unwrap(), "step");
        assert!(relaxed_source_step(&[], false).is_err());
        assert!(relaxed_source_step(&[port.clone()], true).is_err());
        assert!(relaxed_source_step(&[port.clone(), port.clone()], false).is_err());
        let mut optional = port.clone();
        optional.required = false;
        assert!(relaxed_source_step(&[optional], false).is_err());
        for source in [
            fullmag_authoring::StudyInputSource::PinnedArtifact {
                artifact_id: "other".into(), content_sha256: "f".repeat(64),
            },
            fullmag_authoring::StudyInputSource::StepOutput {
                step_id: "step".into(), port: "other".into(), case_id: "default".into(),
            },
            fullmag_authoring::StudyInputSource::StepOutput {
                step_id: "step".into(), port: "final_state".into(), case_id: "other".into(),
            },
        ] {
            let other = fullmag_authoring::StudyInputPort { source, ..port.clone() };
            assert!(relaxed_source_step(&[other], false).is_err());
        }
    }

    #[test]
    fn relaxed_response_requires_magnetic_pg_bb_at_the_same_order() {
        use fullmag_ir::{
            EquilibriumSourceIR, FemPlanIR, FrequencyResponseSolverMethodIR,
            RelaxationAlgorithmIR, RelaxationControlIR, RelaxStopIR,
        };
        let mut producer = FemPlanIR::default();
        for order in [1, 2] {
            producer.fe_order = order;
            producer.relaxation = Some(RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
                stop: RelaxStopIR {
                    torque_tolerance_apm: Some(0.003), energy_tolerance_j: None,
                    max_steps: Some(100), max_relaxation_time_s: None,
                },
            });
            let mut rf = response_test_plan();
            rf.fe_order = order;
            rf.solver_policy.as_mut().unwrap().method = None;
            rf.equilibrium = EquilibriumSourceIR::Provided;
            assert!(matching_relaxation_plan(&producer, &rf));
            rf.fe_order = 3 - order;
            assert!(!matching_relaxation_plan(&producer, &rf));
            rf.fe_order = order;
            producer.relaxation.as_mut().unwrap().algorithm = RelaxationAlgorithmIR::LlgOverdamped;
            assert!(!matching_relaxation_plan(&producer, &rf));
            rf.equilibrium = EquilibriumSourceIR::RelaxedInitialState;
            assert_eq!(matching_relaxation_plan(&producer, &rf), order == 1);
            producer.relaxation.as_mut().unwrap().algorithm = RelaxationAlgorithmIR::TangentNewton;
            assert!(!matching_relaxation_plan(&producer, &rf));
            rf.solver_policy.as_mut().unwrap().method = Some(FrequencyResponseSolverMethodIR::LagrangeDirectFp32);
            assert_eq!(matching_relaxation_plan(&producer, &rf), order == 2);
            producer.relaxation.as_mut().unwrap().algorithm = RelaxationAlgorithmIR::ProjectedGradientBb;
            if order == 2 {
                assert!(!matching_relaxation_plan(&producer, &rf));
            }
            producer.relaxation = None;
            assert!(!matching_relaxation_plan(&producer, &rf));
            rf.equilibrium = EquilibriumSourceIR::Provided;
            assert!(!matching_relaxation_plan(&producer, &rf));
        }
    }

    #[test]
    fn response_requires_the_exact_succeeded_state_clock_and_converged_completion() {
        use crate::accepted_field_materialization_worker::completion_tests::{entry_for, fixture};
        use fullmag_ir::StageStopReason::{Energy, MaxSteps, Torque};
        use fullmag_session::{FmsArtifactCatalog, FmsArtifactCatalogEntry, FmsArtifactStatus,
            FmsTaskCatalogEntry, FmsTaskLifecycle};
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().join("store")).unwrap();
        for (reason, converged) in [(Torque, true), (Energy, true), (MaxSteps, false)] {
            let (mut record, _) = fixture(reason, converged);
            record.task_id = fullmag_session::task_id_for_study_step(&record.run_id, &record.step_id).unwrap();
            let proof = entry_for(&record);
            store.cas().put(&serde_json::to_vec(&record).unwrap()).unwrap();
            let input = fullmag_runtime_control::AcceptedWorkerStateInputProvenance {
                input_port: final_state_port(),
                artifact: fullmag_application::ResolvedStudyArtifact {
                    artifact_id: "state".into(), object_ref: record.state_object_ref.clone(),
                    data_kind: "state".into(),
                    codec_id: fullmag_application::STUDY_MAGNETIZATION_CODEC_ID.into(),
                    codec_version: fullmag_application::STUDY_MAGNETIZATION_CODEC_VERSION.into(),
                },
                producer_step: record.clock.accepted_step,
                producer_time_s: record.clock.time_seconds,
                producer_solver_dt_s: record.solver_dt_s,
                layout_sha256: "c".repeat(64), values_sha256: "a".repeat(64),
            };
            let state = FmsArtifactCatalogEntry {
                artifact_id: input.artifact.artifact_id.clone(),
                task_id: record.task_id.clone(), attempt_id: record.attempt_id.clone(),
                ownership_epoch: record.ownership_epoch, logical_path: "outputs/state.bin".into(),
                artifact_type: "state".into(), content_sha256: record.state_object_ref.clone(),
                object_ref: Some(record.state_object_ref.clone()), status: FmsArtifactStatus::Published,
                required: true, study_output: Some(fullmag_session::FmsStudyArtifactOutput {
                    step_id: record.step_id.clone(), port_id: "final_state".into(), case_id: "default".into(),
                }),
            };
            let manifest = json!({
                "schema_version": fullmag_session::FMS_STUDY_OUTPUT_MANIFEST_SCHEMA,
                "run_id": record.run_id, "task_id": record.task_id, "step_id": record.step_id,
                "attempt_id": record.attempt_id, "ownership_epoch": record.ownership_epoch,
                "accepted_state_ref": record.source, "outputs": [{
                    "port_id": "final_state", "case_id": "default", "data_kind": "state",
                    "codec_id": input.artifact.codec_id, "codec_version": input.artifact.codec_version,
                    "artifact_id": state.artifact_id, "object_ref": state.content_sha256,
                    "content_sha256": state.content_sha256
                }]
            });
            let digest = store.cas().put(&serde_json::to_vec(&manifest).unwrap()).unwrap();
            let pin = FmsArtifactCatalogEntry {
                artifact_id: "manifest".into(), artifact_type: "study_output_manifest".into(),
                logical_path: "outputs/manifest.json".into(),
                object_ref: Some(digest.clone()), content_sha256: digest, study_output: None,
                ..state.clone()
            };
            let catalog = FmsArtifactCatalog {
                schema_version: fullmag_session::FMS_ARTIFACT_CATALOG_SCHEMA.into(),
                run_id: record.run_id.clone(), revision: 1, updated_at: chrono::Utc::now(),
                entries: vec![state, pin, proof],
            };
            catalog.validate().unwrap();
            let task: FmsTaskCatalogEntry = serde_json::from_value(json!({
                "task_id": record.task_id, "input_fingerprint": record.input_fingerprint,
                "resolved_input_fingerprint": record.resolved_input_fingerprint,
                "lifecycle": FmsTaskLifecycle::Succeeded, "attempt_id": record.attempt_id,
                "ownership_epoch": record.ownership_epoch,
                "artifact_ids": catalog.entries.iter().map(|e| &e.artifact_id).collect::<Vec<_>>(),
            })).unwrap();
            let check = |task: &FmsTaskCatalogEntry, catalog: &FmsArtifactCatalog,
                         source: &fullmag_runtime_control::AcceptedWorkerStateInputProvenance| {
                verify_relaxed_final_state(&store, task, catalog, &record.step_id, source, &input.values_sha256)
            };
            // Only metadata is available: the already materialized state is never re-read.
            let result = check(&task, &catalog, &input);
            if !converged {
                assert!(result.unwrap_err().to_string().contains("did not converge"));
                continue;
            }
            result.unwrap();
            let mut missing = catalog.clone();
            missing.entries.pop();
            assert!(check(&task, &missing, &input).is_err());
            let mut foreign_manifest = manifest.clone();
            foreign_manifest["accepted_state_ref"]["id"]["state_digest"] =
                json!(format!("sha256:{}", "f".repeat(64)));
            let digest = store.cas().put(&serde_json::to_vec(&foreign_manifest).unwrap()).unwrap();
            let mut foreign_catalog = catalog.clone();
            foreign_catalog.entries[1].object_ref = Some(digest.clone());
            foreign_catalog.entries[1].content_sha256 = digest;
            assert!(check(&task, &foreign_catalog, &input).is_err());
            let mut other = task.clone();
            other.ownership_epoch = Some(2);
            assert!(check(&other, &catalog, &input).is_err());
            let mut stale = task.clone();
            stale.resolved_input_fingerprint = Some("d".repeat(64));
            assert!(check(&stale, &catalog, &input).is_err());
            for change in 0..5 {
                let mut foreign = input.clone();
                match change {
                    0 => foreign.producer_step += 1,
                    1 => foreign.producer_time_s = 1e-12,
                    2 => foreign.producer_solver_dt_s = 1e-15,
                    3 => foreign.artifact.object_ref = "f".repeat(64),
                    _ => foreign.values_sha256 = "f".repeat(64),
                }
                assert!(check(&task, &catalog, &foreign).is_err());
            }
        }
    }

    fn ports(n: usize) -> Vec<StudyOutputPort> {
        std::iter::once("response".to_owned())
            .chain((0..n).map(|i| format!("response-frequency-{i:06}")))
            .map(|port_id| StudyOutputPort {
                port_id,
                data_kind: StudyPortDataKind::Artifact,
            })
            .collect()
    }

    #[test]
    fn response_storage_reservation_counts_native_publication_and_scratch() {
        let estimate = fullmag_runner::AcceptedFrequencyResponseResourceEstimate {
            native_output_bytes_upper_bound: 10,
            publisher_output_bytes_upper_bound: 20,
            scratch_bytes_upper_bound: 3,
            ..Default::default()
        };
        assert_eq!(storage_reservation_bytes(estimate), Some(103));
        assert_eq!(storage_reservation_bytes(fullmag_runner::AcceptedFrequencyResponseResourceEstimate {
            scratch_bytes_upper_bound: u64::MAX,
            ..estimate
        }), None);
    }

    #[test]
    fn response_request_enforces_strict_double_fem_cpu_gpu_auto_and_no_fallback() {
        let mut request = fullmag_application::RequestedExecution {
            backend: "fem".into(),
            device: "cpu".into(),
            precision: "double".into(),
            mode: "strict".into(),
            minimum_resources: None,
        };
        assert!(validate_request(&request, "cpu", None).is_ok());
        assert!(validate_request(&request, "cpu", Some("GPU-exact")).is_err());
        assert!(validate_request(&request, "gpu", Some("GPU-exact")).is_err());

        // Forced GPU requires a GPU lease and forbids silent CPU fallback
        request.device = "gpu".into();
        assert!(validate_request(&request, "gpu", Some("GPU-exact")).is_ok());
        assert!(validate_request(&request, "gpu", None).is_err());
        assert!(validate_request(&request, "gpu", Some("   ")).is_err());
        assert!(validate_request(&request, "cpu", None).is_err());

        // Auto preserves intent and resolves to either CPU (no GPU lease) or GPU (with lease)
        request.device = "auto".into();
        assert!(validate_request(&request, "cpu", None).is_ok());
        assert!(validate_request(&request, "gpu", Some("GPU-exact")).is_ok());
        assert!(validate_request(&request, "gpu", None).is_err());
        assert!(validate_request(&request, "cpu", Some("GPU-exact")).is_err());

        request.device = "cpu".into();
        request.precision = "single".into();
        assert!(validate_request(&request, "cpu", None).is_err());
        request.precision = "double".into();
        request.mode = "fallback".into();
        assert!(validate_request(&request, "cpu", None).is_err());
        request.mode = "strict".into();
        request.backend = "fdm".into();
        assert!(validate_request(&request, "cpu", None).is_err());
    }

    fn response_test_plan() -> fullmag_ir::FemFrequencyResponsePlanIR {
        fullmag_ir::FemFrequencyResponsePlanIR {
            dg0_material: None,
            mapped_uniform_handoff_sha256: None,
            mesh_name: "unit".into(),
            mesh_source: None,
            mesh: fullmag_ir::MeshIR::from_legacy_tet4(
                "unit".into(),
                vec![
                    [0.0, 0.0, 0.0],
                    [1e-8, 0.0, 0.0],
                    [0.0, 1e-8, 0.0],
                    [0.0, 0.0, 1e-8],
                ],
                vec![[0, 1, 2, 3]],
                vec![1],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                std::collections::HashMap::new(),
            ),
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            mesh_build_report: None,
            domain_mesh_mode: fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh,
            domain_mesh_workflow_mode: None,
            domain_frame: None,
            fe_order: 1,
            hmax: 1e-8,
            equilibrium_magnetization: vec![[0.0, 0.0, 1.0]; 4],
            material: fullmag_ir::MaterialIR::default(),
            operator: fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
                include_demag: false,
            },
            equilibrium: fullmag_ir::EquilibriumSourceIR::RelaxedInitialState,
            k_sampling: None,
            normalization: fullmag_ir::FrequencyResponseNormalizationIR::UnitL2,
            damping_policy: fullmag_ir::EigenDampingPolicyIR::Include,
            spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
            magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::Open,
            excitation: fullmag_ir::FrequencyExcitationIR {
                field_au_per_m: [1.0, 0.0, 0.0],
                phase_rad: 0.0,
                spatial_profile: None,
            },
            frequencies_hz: fullmag_ir::FrequencySweepIR {
                values_hz: vec![1.0e9],
            },
            solver_policy: Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
                method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::GpuSparseDirect),
                preconditioner: None,
                preconditioner_workspace_bytes: None,
                rtol: Some(1.0e-8),
                max_iterations: None,
                restart_iterations: None,
            }),
            enable_exchange: true,
            enable_demag: false,
            interfacial_dmi: None,
            dmi_interface_normal: None,
            bulk_dmi: None,
            external_field: Some([0.0, 0.0, 8.0e4]),
            gyromagnetic_ratio: 2.211e5,
            precision: ExecutionPrecision::Double,
            requested_device: fullmag_ir::ExecutionDevice::Gpu,
            exchange_bc: fullmag_ir::ExchangeBoundaryCondition::Neumann,
            demag_realization: None,
            air_box_config: None,
            demag_solver_policy: None,
            periodic_constraint_sets: Vec::new(),
            equilibrium_provenance: None,
            include_mechanics: false,
            mechanical_plan: None,
            equilibrium_mechanics: None,
            mechanical_damping_policy: None,
        }
    }

    #[test]
    fn response_minimum_lease_covers_an_incoming_nonuniform_state() {
        let mut plan = response_test_plan();
        plan.equilibrium = fullmag_ir::EquilibriumSourceIR::Provided;
        let known = preflight_live_resources(&plan, &[]).unwrap();
        let pending = preflight_live_resources(&plan, &[final_state_port()]).unwrap();
        let storage = storage_reservation_bytes(pending).unwrap();
        let memory = (2 * pending.peak_working_bytes_upper_bound)
            .max(8 * pending.publisher_output_bytes_upper_bound)
            .max(pending.bernstein_solver_reserved_bytes);
        for (i, m) in plan.equilibrium_magnetization.iter_mut().enumerate() {
            let angle = (i as f64 + 0.1) / 10.;
            *m = [angle.cos(), angle.sin(), -f64::MIN_POSITIVE];
        }
        let actual = fullmag_runner::preflight_frequency_response_artifact_resources(
            &plan, artifact_limits(memory, storage),
        ).unwrap();
        assert_eq!(actual, preflight_live_resources(&plan, &[]).unwrap());
        let required = storage_reservation_bytes(actual).unwrap();
        assert!(required > storage_reservation_bytes(known).unwrap());
        assert!(required <= storage);
    }

    #[cfg(feature = "fem-native")]
    #[test]
    fn pending_lagrange_rf_checks_full_layout_without_changing_the_frozen_state() {
        let mut rf = response_test_plan();
        rf.fe_order = 2;
        rf.requested_device = fullmag_ir::ExecutionDevice::Cpu;
        rf.solver_policy.as_mut().unwrap().method =
            Some(fullmag_ir::FrequencyResponseSolverMethodIR::LagrangeDirectFp32);
        rf.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        rf.enable_demag = true;
        rf.operator.include_demag = true;
        rf.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
        let frozen = fullmag_ir::ExecutionPlanIR {
            common: fullmag_ir::CommonPlanMeta {
                ir_version: fullmag_ir::IR_VERSION.to_string(),
                requested_backend: BackendTarget::Fem,
                resolved_backend: BackendTarget::Fem,
                execution_mode: ExecutionMode::Strict,
                material_field_plans: Vec::new(),
            },
            backend_plan: BackendPlanIR::FemFrequencyResponse(rf),
            output_plan: fullmag_ir::OutputPlanIR { outputs: Vec::new() },
            provenance: fullmag_ir::ProvenancePlanIR::default(),
        };
        let pending = live_preflight_plan(&frozen, &[final_state_port()]).unwrap();
        let BackendPlanIR::FemFrequencyResponse(expanded) = &pending.backend_plan else { unreachable!() };
        assert_eq!(expanded.equilibrium_magnetization.len(), 10);
        assert!(expanded.is_lagrange_consistent());
        assert_eq!(expanded.equilibrium, fullmag_ir::EquilibriumSourceIR::RelaxedInitialState);
        fullmag_runner::validate_accepted_frequency_response_physics(expanded).unwrap();
        let BackendPlanIR::FemFrequencyResponse(original) = &frozen.backend_plan else { unreachable!() };
        assert_eq!(original.equilibrium_magnetization.len(), 4);
        assert!(fullmag_runner::validate_accepted_frequency_response_physics(original).is_err());
        let mut optional = final_state_port();
        optional.required = false;
        for ports in [vec![], vec![optional]] {
            assert!(matches!(live_preflight_plan(&frozen, &ports).unwrap(), std::borrow::Cow::Borrowed(_)));
        }
        assert!(matches!(live_preflight_plan(&pending, &[final_state_port()]).unwrap(), std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn response_plan_scope_admits_gpu_cudss_pbc_and_relaxed_equilibrium_and_rejects_mismatches() {
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.backend_policy.requested_backend = BackendTarget::Fem;
        problem.backend_policy.execution_precision = ExecutionPrecision::Double;
        problem.validation_profile.execution_mode = ExecutionMode::Strict;

        let mut plan_ir = response_test_plan();
        let wrap = |fr: fullmag_ir::FemFrequencyResponsePlanIR| fullmag_ir::ExecutionPlanIR {
            common: fullmag_ir::CommonPlanMeta {
                ir_version: fullmag_ir::IR_VERSION.to_string(),
                requested_backend: BackendTarget::Fem,
                resolved_backend: BackendTarget::Fem,
                execution_mode: ExecutionMode::Strict,
                material_field_plans: Vec::new(),
            },
            backend_plan: BackendPlanIR::FemFrequencyResponse(fr),
            output_plan: fullmag_ir::OutputPlanIR { outputs: Vec::new() },
            provenance: fullmag_ir::ProvenancePlanIR::default(),
        };

        // GPU cuDSS with RelaxedInitialState passes on GPU and rejects CPU fallback
        assert!(validate_plan_scope(&problem, &wrap(plan_ir.clone()), "gpu").is_ok());
        assert!(validate_plan_scope(&problem, &wrap(plan_ir.clone()), "cpu").is_err());

        // P2 keeps the native CPU/free/Provided contract. It cannot inherit
        // P1 GPU, periodic or certified-equilibrium admission from FD18.
        let mut p2 = plan_ir.clone();
        p2.fe_order = 2;
        p2.equilibrium_magnetization = vec![[0.0, 0.0, 1.0]; 10];
        p2.requested_device = fullmag_ir::ExecutionDevice::Cpu;
        p2.solver_policy = None;
        p2.equilibrium = fullmag_ir::EquilibriumSourceIR::Provided;
        assert!(validate_plan_scope(&problem, &wrap(p2.clone()), "cpu").is_ok());
        assert!(validate_plan_scope(&problem, &wrap(p2.clone()), "gpu").is_err());
        p2.requested_device = fullmag_ir::ExecutionDevice::Gpu;
        assert!(validate_plan_scope(&problem, &wrap(p2.clone()), "gpu").is_err());
        p2.requested_device = fullmag_ir::ExecutionDevice::Cpu;
        p2.equilibrium = fullmag_ir::EquilibriumSourceIR::RelaxedInitialState;
        assert!(validate_plan_scope(&problem, &wrap(p2.clone()), "cpu").is_err());

        #[cfg(feature = "fem-native")]
        {
            let mut lagrange = p2.clone();
            lagrange.operator.include_demag = true;
            lagrange.enable_demag = true;
            lagrange.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet);
            lagrange.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
            lagrange.solver_policy = plan_ir.solver_policy.clone();
            lagrange.solver_policy.as_mut().unwrap().method =
                Some(fullmag_ir::FrequencyResponseSolverMethodIR::LagrangeDirectFp32);
            let mut request = problem.clone();
            request.backend_policy.discretization_hints = Some(serde_json::from_value(serde_json::json!({
                "fem": {"order": 2, "hmax": 1e-8, "p2_formulation": "lagrange_consistent"}
            })).unwrap());
            lagrange.frequencies_hz.values_hz = vec![14.163e9, 14.263e9, 14.363e9];
            validate_plan_scope(&request, &wrap(lagrange.clone()), "cpu").unwrap();
            assert!(validate_plan_scope(&request, &wrap(lagrange.clone()), "gpu").is_err());
            assert!(validate_plan_scope(&problem, &wrap(lagrange.clone()), "cpu").is_err());
            for values in [vec![], vec![1e9, 0.0], vec![1e9, f64::NAN]] {
                lagrange.frequencies_hz.values_hz = values;
                assert!(validate_plan_scope(&request, &wrap(lagrange.clone()), "cpu").is_err());
            }
        }
        p2.equilibrium = fullmag_ir::EquilibriumSourceIR::Provided;
        p2.spin_wave_bc = fullmag_ir::SpinWaveBoundaryConditionIR::Legacy(
            fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
        );
        p2.mesh.periodic_node_pairs.push(fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "x".into(),
            node_a: 0,
            node_b: 1,
        });
        assert!(validate_plan_scope(&problem, &wrap(p2), "cpu").is_err());

        // DenseReference stays rejected on accepted production worker
        let mut dense_plan = plan_ir.clone();
        dense_plan.requested_device = fullmag_ir::ExecutionDevice::Cpu;
        dense_plan.solver_policy.as_mut().unwrap().method =
            Some(fullmag_ir::FrequencyResponseSolverMethodIR::DenseReference);
        assert!(validate_plan_scope(&problem, &wrap(dense_plan), "cpu").is_err());

        // PeriodicAirboxK0 with SchurReduced passes when shared-domain mesh + periodic pairs exist
        plan_ir.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        plan_ir.spin_wave_bc = fullmag_ir::SpinWaveBoundaryConditionIR::Legacy(
            fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
        );
        plan_ir.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0;
        plan_ir.mesh.periodic_node_pairs.push(fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "x".into(),
            node_a: 0,
            node_b: 1,
        });
        plan_ir.solver_policy.as_mut().unwrap().method =
            Some(fullmag_ir::FrequencyResponseSolverMethodIR::SchurReduced);
        assert!(validate_plan_scope(&problem, &wrap(plan_ir.clone()), "gpu").is_ok());

        // Floquet nonzero-k with periodic boundary translations passes
        plan_ir.spin_wave_bc = fullmag_ir::SpinWaveBoundaryConditionIR::Legacy(
            fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
        );
        plan_ir.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;
        plan_ir.mesh.periodic_boundary_pairs.push(fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "x".into(),
            source_marker: None,
            destination_marker: None,
            marker_a: 1,
            marker_b: 2,
            translation: Some([1e-8, 0.0, 0.0]),
            tolerance: Some(1e-12),
            axis_hint: Some("x".into()),
            orientation: None,
            pairing_policy: None,
        });
        plan_ir.k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0e6, 0.0, 0.0],
        });
        assert!(validate_plan_scope(&problem, &wrap(plan_ir), "gpu").is_ok());
    }

    #[test]
    fn response_completion_uses_native_frequency_count_and_rejects_prefix_success() {
        assert_eq!(validate_terminal_frequency_count(3, 3, false).unwrap(), 3);
        assert!(validate_terminal_frequency_count(2, 3, false).is_err());
        assert!(validate_terminal_frequency_count(4, 3, false).is_err());
        assert_eq!(validate_terminal_frequency_count(0, 3, true).unwrap(), 0);
        assert_eq!(validate_terminal_frequency_count(2, 3, true).unwrap(), 2);
        assert!(validate_terminal_frequency_count(4, 3, true).is_err());
    }

    #[test]
    fn response_native_output_path_checks_bytes_and_largest_frequency_index() {
        let suffix = "response/field_payloads.zarr/frequency_0000/vector_tangent_complex/.zarray";
        // Use valid directory components, including multibyte names.
        let root_with_len = |length: usize| {
            let prefix = "/é".repeat((length - 2) / 3);
            format!("{prefix}/{}", "x".repeat(length - prefix.len() - 1))
        };
        let at_limit = root_with_len(4095 - suffix.len() - 1);
        assert_eq!(Path::new(&at_limit).join(suffix).to_str().unwrap().len(), 4095);
        assert!(validate_native_output_path(Path::new(&at_limit), 1).is_ok());
        assert!(validate_native_output_path(Path::new(&format!("{at_limit}x")), 1).is_err());
        assert!(validate_native_output_path(Path::new(&at_limit), 100_001).is_err());
        assert!(validate_native_output_path(Path::new(&format!("/{}", "é".repeat(100))), 1).is_ok());
        assert!(validate_native_output_path(Path::new("/bad\0path"), 1).is_err());
        assert!(validate_native_output_path(Path::new("relative"), 1).is_err());
        assert!(validate_native_output_path(Path::new("/short"), 0).is_err());

        // The native path alone fits for all of these failures. Check each
        // publication independently, including the project copy and replay.
        for (slot, directory) in ["published", "published", "analysis"].into_iter().enumerate() {
            let member = format!("{directory}/frequency_domain/generations/{}/{suffix}", "a".repeat(64));
            let exact = root_with_len(4095 - member.len() - 1);
            let longer = format!("{exact}x");
            assert_eq!(Path::new(&exact).join(&member).to_str().unwrap().len(), 4095);
            assert!(validate_native_output_path(Path::new(&longer), 1).is_ok());
            let check = |path: &str, count| {
                let mut roots = [Path::new("/short"); 3];
                roots[slot] = Path::new(path);
                validate_response_output_paths(roots[0], roots[1], roots[2], count)
            };
            assert!(check(&exact, 10_000).is_ok());
            assert!(check(&exact, 10_001).is_err());
            assert!(check(&longer, 1).is_err());
        }
    }

    #[test]
    fn exact_declared_frequency_ports_accept_only_complete_unique_analysis_outputs() {
        let valid = ports(2);
        validate_declared_outputs(&valid, 2).unwrap();
        let mut reordered = valid.clone();
        reordered.reverse();
        validate_declared_outputs(&reordered, 2).unwrap();
        for invalid in [
            valid[..2].to_vec(),
            ports(3),
            vec![valid[0].clone(), valid[1].clone(), valid[1].clone()],
            vec![
                valid[0].clone(),
                valid[1].clone(),
                StudyOutputPort {
                    port_id: "response-frequency-000001".into(),
                    data_kind: StudyPortDataKind::State,
                },
            ],
            vec![
                valid[0].clone(),
                valid[1].clone(),
                StudyOutputPort {
                    port_id: "final_state".into(),
                    data_kind: StudyPortDataKind::State,
                },
            ],
            vec![
                valid[0].clone(),
                valid[1].clone(),
                StudyOutputPort {
                    port_id: "response-frequency-1".into(),
                    data_kind: StudyPortDataKind::Artifact,
                },
            ],
            vec![
                valid[1].clone(),
                valid[2].clone(),
                StudyOutputPort {
                    port_id: "response-frequency-000002".into(),
                    data_kind: StudyPortDataKind::Artifact,
                },
            ],
        ] {
            assert!(validate_declared_outputs(&invalid, 2).is_err());
        }
        assert!(validate_declared_outputs(&ports(0), 0).is_err());
        assert!(validate_declared_outputs(&[], usize::MAX).is_err());
    }
}
