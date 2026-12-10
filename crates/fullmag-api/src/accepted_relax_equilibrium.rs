//! Exact accepted FEM Relax output and its typed modal StepOutput consumer.
use anyhow::{bail, Context, Result};
use fullmag_application::{
    decode_fem_relax_stage_handoff, encode_fem_relax_stage_handoff, FemRelaxStageHandoff,
    FemRelaxStageHandoffProducer, PreparationBinding, ResourceKind,
    FEM_RELAX_STAGE_HANDOFF_CODEC_ID, FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION,
    FEM_RELAX_STAGE_HANDOFF_MAX_BYTES, FEM_RELAX_STAGE_HANDOFF_PORT_ID,
};
use fullmag_authoring::{StudyInputSource, StudyPortDataKind, StudyPrimitiveStageKind, StudyStepKind};
use fullmag_ir::{
    BackendPlanIR, BackendTarget, ExecutionMode, ExecutionPlanIR, ExecutionPrecision, StageCompletionIR,
    StudyIR,
};
use fullmag_runner::{
    AcceptedFemRelaxExactArtifacts, AcceptedFemRelaxStageHandoff, CertifiedFemEquilibriumFields,
    FemRelaxationProducerProvenance, RecomputedFemLinearizationCertificateV1, RunStatus,
};
use fullmag_runtime_control::{AcceptedStudySnapshot, AcceptedWorkerStep, StudyOutputPayload};
use fullmag_session::{FmsArtifactStatus, FmsTaskLifecycle, SessionStore};
use serde::{de::DeserializeOwned, Serialize};
use std::io::{self, Write};
use std::path::Path;

const DEFAULT_CASE_ID: &str = "default";
const SOURCE_STAGE_KIND: &str = "relaxation";

/// A completed Relax run that exhausted its budget cannot supply an equilibrium
/// for a modal step. Repeating the same accepted input cannot extend that budget.
#[derive(Debug)]
pub(crate) struct RelaxHandoffBudgetExhausted(fullmag_ir::StageStopReason);

impl std::fmt::Display for RelaxHandoffBudgetExhausted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "relax_stage_handoff_completion_not_accepted: Relax reached {:?} before convergence", self.0)
    }
}

impl std::error::Error for RelaxHandoffBudgetExhausted {}

fn check_handoff_budget(completion: &StageCompletionIR) -> Result<()> {
    use fullmag_ir::{StageMetricKind, StageStopReason};
    if completion.status == "completed" && !completion.converged {
        match (completion.reason, completion.metric) {
            (Some(reason @ StageStopReason::MaxSteps), Some(StageMetricKind::Steps))
            | (Some(reason @ (StageStopReason::MaxPseudotime | StageStopReason::MaxPhysicalTime)),
               Some(StageMetricKind::RelaxationTimeS)) => {
                return Err(RelaxHandoffBudgetExhausted(reason).into());
            }
            _ => {}
        }
    }
    Ok(())
}

struct BoundedJsonWriter {
    bytes: Vec<u8>,
    maximum: usize,
}

impl Write for BoundedJsonWriter {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        let remaining = self.maximum.saturating_sub(self.bytes.len());
        if input.len() > remaining {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "bounded JSON serialization exceeded its byte limit",
            ));
        }
        self.bytes.try_reserve(input.len()).map_err(|error| {
            io::Error::new(io::ErrorKind::Other, format!("bounded JSON allocation failed: {error}"))
        })?;
        self.bytes.extend_from_slice(input);
        Ok(input.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn bounded_json<T: Serialize>(value: &T, maximum: usize, label: &str) -> Result<Vec<u8>> {
    let mut writer = BoundedJsonWriter {
        bytes: Vec::new(),
        maximum,
    };
    serde_json::to_writer(&mut writer, value)
        .with_context(|| format!("serialize bounded Relax {label}"))?;
    Ok(writer.bytes)
}

fn read_member(root: &Path, path: &str, used: &mut usize, maximum: usize) -> Result<Vec<u8>> {
    let remaining = maximum
        .checked_sub(*used)
        .context("Relax handoff members exceed their aggregate byte budget")?;
    if remaining == 0 {
        bail!("Relax handoff has no remaining member byte budget");
    }
    let bytes = fullmag_session::repository_path::read_bounded_regular_file(root, path, remaining)
        .with_context(|| format!("read exact completed Relax member `{path}`"))?;
    *used = used
        .checked_add(bytes.len())
        .context("Relax handoff member byte count overflow")?;
    Ok(bytes)
}

fn decode_canonical_json<T: DeserializeOwned + Serialize>(bytes: &[u8], label: &str) -> Result<T> {
    let value: T = serde_json::from_slice(bytes).with_context(|| format!("decode {label}"))?;
    let encoded = serde_json::to_vec(&value).with_context(|| format!("re-encode {label}"))?;
    if encoded != bytes {
        bail!("{label} bytes are not the canonical serialization of their typed value");
    }
    Ok(value)
}

fn source_fem_plan<'a>(plan: &'a ExecutionPlanIR) -> Result<&'a fullmag_ir::FemPlanIR> {
    let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
        bail!("accepted Relax handoff source is not a time-domain FEM plan");
    };
    if fem.relaxation.is_none() {
        bail!("accepted Relax handoff source plan has no relaxation stage");
    }
    Ok(fem)
}

fn expected_static_pbc_execution_engine_for_device(device: &str) -> Result<&'static str> {
    match device {
        "cpu" => Ok("fem_cpu_native"),
        "gpu" => Ok("fem_native_gpu"),
        other => bail!("unsupported resolved Relax device `{other}` for static PBC attestation"),
    }
}

fn expected_static_pbc_execution_engine_for_lease_kind(kind: &ResourceKind) -> Result<&'static str> {
    match kind {
        ResourceKind::Cpu => Ok("fem_cpu_native"),
        ResourceKind::Gpu => Ok("fem_native_gpu"),
        other => bail!("unsupported Relax lease resource kind `{other:?}` for static PBC attestation"),
    }
}

fn validate_cpu_relax_source(step: &AcceptedWorkerStep, plan: &ExecutionPlanIR) -> Result<()> {
    let fem = source_fem_plan(plan)?;
    if step.resolved_input.requested_execution.backend != "fem"
        || !matches!(
            step.resolved_input.requested_execution.device.as_str(),
            "cpu" | "gpu" | "auto"
        )
        || step.resolved_input.requested_execution.precision != "double"
        || step.resolved_input.requested_execution.mode != "strict"
        || step.problem.backend_policy.requested_backend != BackendTarget::Fem
        || step.problem.backend_policy.execution_precision != ExecutionPrecision::Double
        || plan.common.requested_backend != BackendTarget::Fem
        || plan.common.resolved_backend != BackendTarget::Fem
        || plan.common.execution_mode != ExecutionMode::Strict
        || fem.fe_order != 1
    {
        bail!("accepted FEM Relax handoff requires the strict CPU/GPU FP64 H1/P1 lane");
    }
    fullmag_runner::validate_fem_relaxation_producer_source_scope(fem)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("validate passive FEM Relax producer scope")?;
    Ok(())
}

/// Capture an exact completed Relax result and the runner-produced certificates
/// into the declared typed output. `remaining_output_bytes` is the accepted
/// worker's budget after its state/scalar outputs have been collected.
pub(crate) fn collect_handoff(
    step: &AcceptedWorkerStep,
    prepared: &crate::accepted_fem_study_worker::AcceptedFemPreparedExecution,
    result: &fullmag_runner::RunResult,
    root: &Path,
    remaining_output_bytes: u64,
) -> Result<StudyOutputPayload> {
    if prepared.case_id != DEFAULT_CASE_ID
        || !matches!(prepared.resolved_device.as_str(), "cpu" | "gpu")
        || result.status != RunStatus::Completed
    {
        bail!("FEM Relax handoff requires one completed default-case producer");
    }
    if !matches!(&step.problem.study, StudyIR::Relaxation { .. }) {
        bail!("FEM Relax handoff producer ProblemIR is not a Relax study");
    }
    validate_cpu_relax_source(step, &prepared.execution_plan)?;
    let source_plan = source_fem_plan(&prepared.execution_plan)?;
    let expected_identity = [
        ("producer_run_id", step.claim.run_id.as_str()),
        ("producer_stage_id", step.step_id.as_str()),
        ("producer_stage_kind", SOURCE_STAGE_KIND),
    ];
    for (key, expected) in expected_identity {
        if prepared.problem.problem_meta.runtime_metadata.get(key).and_then(serde_json::Value::as_str)
            != Some(expected)
        {
            bail!("accepted FEM Relax producer metadata does not bind `{key}` to the exact task");
        }
    }
    let completion = result
        .completion
        .as_ref()
        .context("completed FEM Relax did not publish its completion certificate")?;
    check_handoff_budget(completion)?;
    let maximum = usize::try_from(remaining_output_bytes)
        .unwrap_or(usize::MAX)
        .min(usize::try_from(step.claim.lease.budget.memory_bytes / 8).unwrap_or(usize::MAX))
        .min(FEM_RELAX_STAGE_HANDOFF_MAX_BYTES);
    if maximum == 0 {
        bail!("accepted FEM Relax handoff has no remaining output byte budget");
    }
    let plan_json = bounded_json(&prepared.execution_plan, maximum, "prepared execution plan")?;
    let remaining_after_plan = maximum
        .checked_sub(plan_json.len())
        .context("Relax plan exceeds the remaining output byte budget")?;
    let completion_json = bounded_json(completion, remaining_after_plan, "completion")?;
    let used_after_completion = plan_json
        .len()
        .checked_add(completion_json.len())
        .context("Relax handoff member byte count overflow")?;
    let remaining_after_completion = maximum
        .checked_sub(used_after_completion)
        .context("Relax plan and completion exceed the remaining output byte budget")?;
    let m0_json = bounded_json(&result.final_magnetization, remaining_after_completion, "equilibrium M0")?;
    let mut used = used_after_completion
        .checked_add(m0_json.len())
        .context("Relax handoff member byte count overflow")?;
    let accepted_path = CertifiedFemEquilibriumFields::accepted_artifact_path_for_material(&source_plan.material);
    let (certified_path, certificate_path) =
        CertifiedFemEquilibriumFields::artifact_paths_for_material(&source_plan.material);
    let accepted_fields_json = read_member(root, accepted_path, &mut used, maximum)?;
    let certified_fields_json = read_member(root, certified_path, &mut used, maximum)?;
    let linearization_certificate_json = read_member(root, certificate_path, &mut used, maximum)?;
    let producer_provenance_json = read_member(
        root,
        fullmag_runner::FEM_RELAXATION_PRODUCER_PROVENANCE_RELATIVE_PATH,
        &mut used,
        maximum,
    )?;
    let accepted_fields: CertifiedFemEquilibriumFields =
        serde_json::from_slice(&accepted_fields_json).context("decode exact accepted FEM fields")?;
    let certified_fields: CertifiedFemEquilibriumFields =
        serde_json::from_slice(&certified_fields_json).context("decode exact certified FEM fields")?;
    let linearization_certificate: RecomputedFemLinearizationCertificateV1 =
        serde_json::from_slice(&linearization_certificate_json)
            .context("decode exact recomputed FEM linearization certificate")?;
    let producer_provenance: FemRelaxationProducerProvenance =
        serde_json::from_slice(&producer_provenance_json)
            .context("decode exact FEM Relax producer provenance")?;
    let equilibrium_magnetization: Vec<[f64; 3]> =
        decode_canonical_json(&m0_json, "equilibrium M0")?;
    let source_mesh = fullmag_runner::FemMeshPayload::from(source_plan);
    AcceptedFemRelaxStageHandoff::from_completed_relax_verified_with_exact_artifacts_and_provenance(
        step.claim.run_id.as_str(),
        step.step_id.as_str(),
        SOURCE_STAGE_KIND,
        true,
        source_plan,
        &source_mesh,
        completion,
        equilibrium_magnetization,
        accepted_fields,
        certified_fields,
        linearization_certificate,
        AcceptedFemRelaxExactArtifacts {
            accepted_fields_json: accepted_fields_json.clone(),
            certified_fields_json: certified_fields_json.clone(),
            recomputed_certificate_json: linearization_certificate_json.clone(),
        },
        producer_provenance,
        producer_provenance_json.clone(),
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
    .context("independently verify the exact native Relax endpoint before publication")?;

    let lane_evidence_json = if !source_plan.mesh.periodic_node_pairs.is_empty() {
        if fullmag_runner::accepted_fem_static_pbc_lane(source_plan)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?
            .is_none()
        {
            bail!("periodic FEM Relax has no native static PBC lane");
        }
        let bytes = read_member(
            root,
            fullmag_runner::FEM_STATIC_PBC_LANE_ATTESTATION_RELATIVE_PATH,
            &mut used,
            maximum,
        )?;
        let expected_execution_engine =
            expected_static_pbc_execution_engine_for_device(prepared.resolved_device.as_str())?;
        fullmag_runner::decode_and_validate_fem_static_pbc_lane_attestation_v1(
            &bytes,
            source_plan,
            expected_execution_engine,
            "double",
        )
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("verify runner-emitted native periodic Relax dispatch evidence")?;
        Some(bytes)
    } else {
        None
    };
    let lease_token_sha256 = format!(
        "sha256:{}",
        fullmag_session::hex_sha256(step.claim.lease.lease_token.as_str().as_bytes())
    );
    let bundle = FemRelaxStageHandoff {
        producer: FemRelaxStageHandoffProducer {
            run_id: step.claim.run_id.as_str().to_owned(),
            step_id: step.step_id.clone(),
            task_id: step.claim.task_id.as_str().to_owned(),
            attempt_id: step.claim.attempt_id.as_str().to_owned(),
            ownership_epoch: step.claim.ownership_epoch.value(),
            resource_id: step.claim.lease.resource_id.clone(),
            lease_token_sha256,
        },
        source_run_id: step.claim.run_id.as_str().to_owned(),
        source_stage_id: step.step_id.clone(),
        source_stage_kind: SOURCE_STAGE_KIND.to_owned(),
        prepared_execution_plan_json: plan_json,
        relax_completion_json: completion_json,
        equilibrium_m0_json: m0_json,
        lane_evidence_json,
        accepted_fields_json,
        certified_fields_json,
        linearization_certificate_json,
        producer_provenance_json,
    };
    let bytes = encode_fem_relax_stage_handoff(&bundle, maximum)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("encode bounded exact accepted FEM Relax handoff")?;
    let decoded = decode_fem_relax_stage_handoff(&bytes, maximum)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("validate encoded accepted FEM Relax handoff")?;
    if decoded != bundle {
        bail!("encoded FEM Relax handoff did not preserve its exact JSON members");
    }
    Ok(StudyOutputPayload {
        port_id: FEM_RELAX_STAGE_HANDOFF_PORT_ID.to_owned(),
        case_id: prepared.case_id.clone(),
        codec_id: FEM_RELAX_STAGE_HANDOFF_CODEC_ID.to_owned(),
        codec_version: FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION.to_owned(),
        bytes,
    })
}

fn validate_started_source_owner(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    source_step_id: &str,
    source_task_id: &str,
    producer: &FemRelaxStageHandoffProducer,
) -> Result<&'static str> {
    let source_plan = accepted
        .lowered
        .steps
        .iter()
        .find(|candidate| candidate.step_id == source_step_id)
        .and_then(|candidate| candidate.execution_plan.as_ref())
        .context("accepted FEM Relax source has no exact lowered execution plan")?;
    let expected_plan_fingerprint = fullmag_session::canonical_json_sha256(
        &serde_json::to_value(source_plan)
            .context("serialize exact accepted FEM Relax source plan for Started receipt")?,
    );
    let attempt_root = crate::accepted_study_worker::existing_private_attempt_output_dir_for_identity(
        store,
        &producer.run_id,
        source_task_id,
        &producer.attempt_id,
        producer.ownership_epoch,
    )
    .context("resolve exact accepted FEM Relax producer attempt directory")?;
    let started_bytes = fullmag_session::repository_path::read_bounded_regular_file(
        &attempt_root,
        crate::accepted_worker_execution_receipt::WORKER_EXECUTION_STARTED_RECEIPT,
        1024 * 1024,
    )
    .context("read exact accepted FEM Relax Started receipt")?;
    let started: crate::accepted_worker_execution_receipt::WorkerExecutionStartedReceipt =
        serde_json::from_slice(&started_bytes).context("decode accepted FEM Relax Started receipt")?;
    let claim = &started.identity.claim;
    let token_sha256 = format!(
        "sha256:{}",
        fullmag_session::hex_sha256(claim.lease.lease_token.as_str().as_bytes())
    );
    if started.identity.schema_version
        != crate::accepted_worker_execution_receipt::WORKER_EXECUTION_RECEIPT_SCHEMA
        || started.identity.case_id != DEFAULT_CASE_ID
        || started.identity.plan_fingerprint != expected_plan_fingerprint
        || claim.run_id.as_str() != producer.run_id
        || claim.task_id.as_str() != source_task_id
        || claim.attempt_id.as_str() != producer.attempt_id
        || claim.ownership_epoch.value() != producer.ownership_epoch
        || claim.lease.resource_id != producer.resource_id
        || token_sha256 != producer.lease_token_sha256
    {
        bail!("accepted FEM Relax Started receipt does not bind the exact producer owner and plan");
    }
    expected_static_pbc_execution_engine_for_lease_kind(&claim.lease.kind)
}

/// Resolve only the explicit accepted StepOutput pinned by modal preparation.
/// The exact producer task, attempt, epoch, resource, artifact bytes, and lane
/// evidence are rechecked before constructing a verified runner handoff.
pub(crate) fn prepare_modal_handoff(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    step: &AcceptedWorkerStep,
    target: &ExecutionPlanIR,
) -> Result<(ExecutionPlanIR, AcceptedFemRelaxStageHandoff)> {
    let ports: Vec<_> = step
        .study_inputs
        .iter()
        .filter(|port| port.port_id == FEM_RELAX_STAGE_HANDOFF_PORT_ID)
        .collect();
    let [port] = ports.as_slice() else {
        bail!("accepted FEM modal solve requires exactly one explicit Relax handoff input");
    };
    if !port.required || port.data_kind != StudyPortDataKind::Artifact {
        bail!("accepted FEM modal Relax handoff input must be a required Artifact");
    }
    let StudyInputSource::StepOutput {
        step_id: source_step_id,
        port: source_port,
        case_id,
    } = &port.source
    else {
        bail!("accepted FEM modal Relax handoff must be an explicit StepOutput");
    };
    if source_port != FEM_RELAX_STAGE_HANDOFF_PORT_ID || case_id != DEFAULT_CASE_ID {
        bail!("accepted FEM modal Relax StepOutput port or case differs from the fixed contract");
    }
    let current_run_id = step.claim.run_id.as_str();
    if accepted.run.specification.run_id.as_str() != current_run_id {
        bail!("accepted FEM modal task and snapshot run identities differ");
    }
    let source_stage = accepted
        .study
        .steps
        .iter()
        .find(|candidate| candidate.step_id == *source_step_id)
        .context("accepted Relax StepOutput source stage is missing")?;
    if !matches!(&source_stage.kind, StudyStepKind::Primitive { stage_kind: StudyPrimitiveStageKind::Relax })
        || !source_stage.outputs.iter().any(|output| {
            output.port_id == FEM_RELAX_STAGE_HANDOFF_PORT_ID
                && output.data_kind == StudyPortDataKind::Artifact
        })
    {
        bail!("accepted FEM modal handoff source is not a declared Relax Artifact output");
    }
    let source_task_id = fullmag_session::task_id_for_study_step(current_run_id, source_step_id)?;
    let resolved = step
        .resolved_input
        .inputs
        .get(&port.port_id)
        .context("accepted FEM modal handoff input was not resolved")?;
    resolved.validate().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let artifact = resolved
        .study_artifact
        .as_ref()
        .context("accepted FEM modal handoff input has no typed artifact reference")?;
    if artifact.data_kind != "artifact"
        || artifact.codec_id != FEM_RELAX_STAGE_HANDOFF_CODEC_ID
        || artifact.codec_version != FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION
    {
        bail!("accepted FEM modal handoff artifact codec differs from the declared contract");
    }
    let run_catalog = store
        .read_run_catalog(current_run_id)?
        .context("accepted FEM Relax source run catalog is missing")?;
    if run_catalog.run_id != current_run_id {
        bail!("accepted FEM Relax source task catalog belongs to another run");
    }
    let source_task = run_catalog
        .tasks
        .iter()
        .find(|task| task.task_id == source_task_id)
        .context("accepted FEM Relax source task is missing from the run catalog")?;
    if source_task.lifecycle != FmsTaskLifecycle::Succeeded {
        bail!("accepted FEM Relax source task has not succeeded");
    }
    let source_attempt = source_task
        .attempt_id
        .as_deref()
        .context("accepted FEM Relax source task has no completed attempt identity")?;
    let source_epoch = source_task
        .ownership_epoch
        .context("accepted FEM Relax source task has no ownership epoch")?;
    let source_resource = source_task
        .resource_id
        .as_deref()
        .context("accepted FEM Relax source task has no resource identity")?;
    let artifact_catalog = store
        .read_artifact_catalog(current_run_id)?
        .context("accepted FEM Relax source artifact catalog is missing")?;
    let mut artifact_entries = artifact_catalog
        .entries
        .iter()
        .filter(|entry| entry.artifact_id == artifact.artifact_id);
    let entry = artifact_entries
        .next()
        .context("accepted FEM Relax handoff is absent from the source artifact catalog")?;
    if artifact_entries.next().is_some()
        || entry.task_id != source_task_id
        || entry.attempt_id != source_attempt
        || entry.ownership_epoch != source_epoch
        || entry.status != FmsArtifactStatus::Published
        || !entry.required
        || entry.artifact_type != "artifact"
        || entry.object_ref.as_deref() != Some(artifact.object_ref.as_str())
        || entry.content_sha256 != artifact.object_ref
    {
        bail!("accepted FEM Relax handoff CAS object differs from its successful source attempt");
    }
    let lineage = entry
        .study_output
        .as_ref()
        .context("accepted FEM Relax artifact has no typed StudyOutput lineage")?;
    if lineage.step_id != *source_step_id
        || lineage.port_id != *source_port
        || lineage.case_id != *case_id
    {
        bail!("accepted FEM Relax artifact lineage differs from the exact declared StepOutput");
    }
    let source_preparation = accepted.read_task_preparation_receipt(store, &source_task_id)?;
    if source_preparation
        .accepted_run_source
        .as_ref()
        .is_none_or(|source| source.step_id != *source_step_id || source.run_id.as_str() != current_run_id)
    {
        bail!("accepted FEM Relax preparation receipt is not bound to its source Run/step");
    }
    let maximum = usize::try_from(step.claim.lease.budget.storage_bytes)
        .unwrap_or(usize::MAX)
        .min(usize::try_from(step.claim.lease.budget.memory_bytes / 8).unwrap_or(usize::MAX))
        .min(FEM_RELAX_STAGE_HANDOFF_MAX_BYTES);
    if maximum == 0 {
        bail!("accepted FEM modal task has no byte budget for its Relax handoff");
    }
    let bytes = store
        .cas()
        .get_bounded(&artifact.object_ref, maximum as u64)?
        .context("accepted FEM Relax handoff CAS bytes are missing")?;
    if fullmag_application::study_artifact_content_sha256(&bytes) != artifact.object_ref {
        bail!("accepted FEM Relax handoff bytes differ from their pinned CAS digest");
    }
    let bundle = decode_fem_relax_stage_handoff(&bytes, maximum)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("decode exact accepted FEM Relax handoff")?;
    if bundle.source_run_id != current_run_id
        || bundle.source_run_id != bundle.producer.run_id
        || bundle.source_stage_id != *source_step_id
        || bundle.source_stage_id != bundle.producer.step_id
        || bundle.source_stage_kind != SOURCE_STAGE_KIND
        || bundle.producer.task_id != source_task_id
        || bundle.producer.attempt_id != source_attempt
        || bundle.producer.ownership_epoch != source_epoch
        || bundle.producer.resource_id != source_resource
        || !bundle.producer.lease_token_sha256.starts_with("sha256:")
    {
        bail!("accepted FEM Relax handoff producer identity differs from the exact source task owner");
    }
    let expected_execution_engine = validate_started_source_owner(
        store,
        accepted,
        source_step_id,
        &source_task_id,
        &bundle.producer,
    )?;
    let source_plan: ExecutionPlanIR =
        decode_canonical_json(&bundle.prepared_execution_plan_json, "prepared Relax plan")?;
    let source_fem = source_fem_plan(&source_plan)?;
    let source_problem = accepted
        .catalog
        .entries()
        .iter()
        .find(|candidate| candidate.step_id() == source_step_id)
        .context("accepted FEM Relax source ProblemIR is missing")?
        .problem();
    if !matches!(&source_problem.study, StudyIR::Relaxation { .. })
        || source_problem.backend_policy.requested_backend != BackendTarget::Fem
        || source_problem.backend_policy.execution_precision != ExecutionPrecision::Double
        || source_plan.common.requested_backend != BackendTarget::Fem
        || source_plan.common.resolved_backend != BackendTarget::Fem
        || source_plan.common.execution_mode != ExecutionMode::Strict
        || source_fem.fe_order != 1
    {
        bail!("accepted FEM Relax producer plan is outside the strict CPU FP64 H1/P1 source scope");
    }
    fullmag_runner::validate_fem_relaxation_producer_source_scope(source_fem)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("revalidate passive FEM Relax producer scope")?;
    let completion: StageCompletionIR =
        decode_canonical_json(&bundle.relax_completion_json, "Relax completion")?;
    let m0: Vec<[f64; 3]> = decode_canonical_json(&bundle.equilibrium_m0_json, "equilibrium M0")?;
    let accepted_fields: CertifiedFemEquilibriumFields =
        serde_json::from_slice(&bundle.accepted_fields_json).context("decode exact accepted FEM fields")?;
    let certified_fields: CertifiedFemEquilibriumFields =
        serde_json::from_slice(&bundle.certified_fields_json).context("decode exact certified FEM fields")?;
    let linearization_certificate: RecomputedFemLinearizationCertificateV1 =
        serde_json::from_slice(&bundle.linearization_certificate_json)
            .context("decode exact recomputed FEM linearization certificate")?;
    let producer_provenance: FemRelaxationProducerProvenance =
        serde_json::from_slice(&bundle.producer_provenance_json)
            .context("decode exact FEM Relax producer provenance")?;
    let exact_artifacts = AcceptedFemRelaxExactArtifacts {
        accepted_fields_json: bundle.accepted_fields_json.clone(),
        certified_fields_json: bundle.certified_fields_json.clone(),
        recomputed_certificate_json: bundle.linearization_certificate_json.clone(),
    };
    let source_mesh = fullmag_runner::FemMeshPayload::from(source_fem);
    let handoff = AcceptedFemRelaxStageHandoff::from_completed_relax_verified_with_exact_artifacts_and_provenance(
        bundle.source_run_id.as_str(),
        bundle.source_stage_id.as_str(),
        bundle.source_stage_kind.as_str(),
        true,
        source_fem,
        &source_mesh,
        &completion,
        m0.clone(),
        accepted_fields,
        certified_fields,
        linearization_certificate,
        exact_artifacts,
        producer_provenance,
        bundle.producer_provenance_json.clone(),
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
    .context("replay exact accepted FEM Relax artifacts and producer provenance")?;
    let source_is_periodic = !source_fem.mesh.periodic_node_pairs.is_empty();
    match (&bundle.lane_evidence_json, source_is_periodic) {
        (Some(bytes), true) => {
            fullmag_runner::decode_and_validate_fem_static_pbc_lane_attestation_v1(
                bytes,
                source_fem,
                expected_execution_engine,
                "double",
            )
            .map_err(|error| anyhow::anyhow!(error.to_string()))
            .context("revalidate exact native static PBC Relax dispatch evidence")?;
        }
        (None, false) => {}
        (Some(_), false) => bail!("nonperiodic Relax handoff cannot carry static PBC lane evidence"),
        (None, true) => bail!("periodic Relax handoff is missing native FemStaticPbcLane evidence"),
    }
    let plan = fullmag_runner::materialize_accepted_fem_eigen_relax_handoff(target, &handoff, &m0)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("bind the modal plan to its verified Relax equilibrium")?;
    let _ = PreparationBinding::from_receipt(&source_preparation)
        .context("validate exact accepted FEM Relax preparation binding")?;
    Ok((plan, handoff))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_completed_unconverged_budget_stop_is_a_terminal_handoff_error() {
        let mut completion: StageCompletionIR = serde_json::from_value(serde_json::json!({
            "status":"completed", "converged":false, "reason":"max_steps", "metric":"steps"
        })).unwrap();
        assert!(check_handoff_budget(&completion).unwrap_err().is::<RelaxHandoffBudgetExhausted>());
        completion.converged = true;
        assert!(check_handoff_budget(&completion).is_ok());
        completion.converged = false;
        completion.metric = Some(fullmag_ir::StageMetricKind::MaxTorqueApm);
        assert!(check_handoff_budget(&completion).is_ok());
        completion.reason = Some(fullmag_ir::StageStopReason::UserCancelled);
        assert!(check_handoff_budget(&completion).is_ok());
        completion.metric = Some(fullmag_ir::StageMetricKind::RelaxationTimeS);
        for reason in [fullmag_ir::StageStopReason::MaxPseudotime, fullmag_ir::StageStopReason::MaxPhysicalTime] {
            completion.reason = Some(reason);
            assert!(check_handoff_budget(&completion).unwrap_err().is::<RelaxHandoffBudgetExhausted>());
        }
        completion.status = "cancelled".into();
        assert!(check_handoff_budget(&completion).is_ok());
    }

    #[test]
    fn static_pbc_execution_engine_maps_cpu_and_gpu_strictly() {
        assert_eq!(
            expected_static_pbc_execution_engine_for_device("cpu").unwrap(),
            "fem_cpu_native"
        );
        assert_eq!(
            expected_static_pbc_execution_engine_for_device("gpu").unwrap(),
            "fem_native_gpu"
        );
        assert!(expected_static_pbc_execution_engine_for_device("auto").is_err());

        assert_eq!(
            expected_static_pbc_execution_engine_for_lease_kind(&ResourceKind::Cpu).unwrap(),
            "fem_cpu_native"
        );
        assert_eq!(
            expected_static_pbc_execution_engine_for_lease_kind(&ResourceKind::Gpu).unwrap(),
            "fem_native_gpu"
        );
        assert!(expected_static_pbc_execution_engine_for_lease_kind(&ResourceKind::Meshing).is_err());
    }
}
