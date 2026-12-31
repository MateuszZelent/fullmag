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

#[cfg(all(test, feature = "fem-native"))]
mod native_fmr_map_tests {
    include!("accepted_fmr_map_native_tests.rs");
}
const PORTABLE_MAGIC: &[u8; 8] = b"FMRELH01";
const PORTABLE_TAG_BYTES: usize = 32;
const PORTABLE_KEY_ENV: &str = fullmag_runtime_control::process_environment::FEM_RELAX_HANDOFF_KEY_ENV;

/// Report configuration availability without disclosing any key material.
pub(crate) fn portable_handoff_ready() -> bool {
    portable_key().is_ok()
}

fn portable_key() -> Result<Vec<u8>> {
    let key = std::env::var(PORTABLE_KEY_ENV)
        .context("portable FEM Relax handoff requires a configured trusted key")?
        .into_bytes();
    if key.len() < 32 {
        bail!("portable FEM Relax handoff key must contain at least 32 bytes");
    }
    Ok(key)
}

fn seal_portable_handoff(bytes: &[u8], key: &[u8]) -> Result<Vec<u8>> {
    if key.len() < 32 || bytes.len() > FEM_RELAX_STAGE_HANDOFF_MAX_BYTES {
        bail!("invalid portable FEM Relax handoff key or size");
    }
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    let mut context = ring::hmac::Context::with_key(&key);
    context.update(PORTABLE_MAGIC);
    context.update(bytes);
    let tag = context.sign();
    let mut envelope = Vec::with_capacity(PORTABLE_MAGIC.len() + PORTABLE_TAG_BYTES + bytes.len());
    envelope.extend_from_slice(PORTABLE_MAGIC);
    envelope.extend_from_slice(tag.as_ref());
    envelope.extend_from_slice(bytes);
    Ok(envelope)
}

fn open_portable_handoff<'a>(envelope: &'a [u8], key: &[u8]) -> Result<&'a [u8]> {
    let header = PORTABLE_MAGIC.len() + PORTABLE_TAG_BYTES;
    if key.len() < 32 || envelope.len() <= header
        || envelope.len() - header > FEM_RELAX_STAGE_HANDOFF_MAX_BYTES
        || !envelope.starts_with(PORTABLE_MAGIC)
    {
        bail!("invalid portable FEM Relax handoff envelope");
    }
    let tag = &envelope[PORTABLE_MAGIC.len()..header];
    let bytes = &envelope[header..];
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key);
    // The domain separator is authenticated together with the exact codec bytes.
    let mut authenticated = Vec::with_capacity(PORTABLE_MAGIC.len() + bytes.len());
    authenticated.extend_from_slice(PORTABLE_MAGIC);
    authenticated.extend_from_slice(bytes);
    ring::hmac::verify(&key, &authenticated, tag)
        .map_err(|_| anyhow::anyhow!("portable FEM Relax handoff authentication failed"))?;
    Ok(bytes)
}

#[cfg(test)]
mod portable_tests {
    use super::*;

    #[test]
    fn portable_envelope_rejects_tampering_and_wrong_keys() {
        let key = [7_u8; 32];
        let encoded = seal_portable_handoff(b"verified handoff", &key).unwrap();
        assert_eq!(open_portable_handoff(&encoded, &key).unwrap(), b"verified handoff");
        assert!(open_portable_handoff(&encoded, &[8_u8; 32]).is_err());
        let mut modified = encoded;
        *modified.last_mut().unwrap() ^= 1;
        assert!(open_portable_handoff(&modified, &key).is_err());
        assert!(seal_portable_handoff(b"verified handoff", b"short").is_err());
    }

    #[test]
    fn raw_handoffs_are_not_portable_envelopes() {
        assert!(open_portable_handoff(b"FMMRHL01untrusted", &[7_u8; 32]).is_err());
    }
}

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

/// Bound the handoff and terminal state before admission. The native producer
/// snapshot embeds the serialized FEM plan as an escaped JSON string, and the
/// handoff also carries the execution plan and two full field bundles.
fn handoff_budget_from_sizes(plan_bytes: u64, nodes: u64) -> Result<(u64, u64)> {
    let handoff = plan_bytes.checked_mul(8)
        .and_then(|n| nodes.checked_mul(4096).and_then(|vectors| n.checked_add(vectors)))
        .and_then(|n| n.checked_add(64 << 10))
        .context("FEM Relax handoff byte estimate overflow")?;
    let memory = handoff.checked_mul(8).context("FEM Relax handoff RAM estimate overflow")?;
    // collect_handoff first reserves final_state from the same output budget.
    let storage = handoff.checked_mul(2).context("FEM Relax handoff storage estimate overflow")?;
    Ok((memory, storage))
}

pub(crate) fn handoff_minimum_resources(plan: &ExecutionPlanIR) -> Result<(u64, u64)> {
    struct CountBytes(u64);
    impl Write for CountBytes {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self.0.checked_add(bytes.len() as u64)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "plan size overflow"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }
    let fem = source_fem_plan(plan)?;
    let mut count = CountBytes(0);
    serde_json::to_writer(&mut count, plan).context("count serialized FEM Relax plan bytes")?;
    handoff_budget_from_sizes(count.0, u64::try_from(fem.mesh.nodes.len())?)
}

#[cfg(test)]
mod fmr_map_handoff_budget_tests {
    use super::handoff_budget_from_sizes;

    #[test]
    fn fmr_map_handoff_budget_covers_plan_fields_and_terminal_state() {
        let (memory, storage) = handoff_budget_from_sizes(1000, 100).unwrap();
        assert!(memory / 8 >= 1000 * 8 + 100 * 4096);
        assert!(storage / 2 >= memory / 8);
        assert!(handoff_budget_from_sizes(2000, 100).unwrap().0 > memory);
        assert!(handoff_budget_from_sizes(1000, 200).unwrap().1 > storage);
        assert!(handoff_budget_from_sizes(u64::MAX, 1).is_err());
        assert!(handoff_budget_from_sizes(1, u64::MAX).is_err());
    }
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

/// Recompute the native endpoint certificate after a trusted source has been
/// authenticated. Authentication never replaces physical replay.
fn replay_portable_handoff(
    bundle: &FemRelaxStageHandoff,
) -> Result<(AcceptedFemRelaxStageHandoff, Vec<[f64; 3]>)> {
    if bundle.source_run_id != bundle.producer.run_id
        || bundle.source_stage_id != bundle.producer.step_id
        || bundle.source_stage_kind != SOURCE_STAGE_KIND
        || bundle.producer.task_id != fullmag_session::task_id_for_study_step(
            &bundle.source_run_id, &bundle.source_stage_id,
        )?
    {
        bail!("portable FEM Relax producer identity is inconsistent");
    }
    let source_plan: ExecutionPlanIR =
        decode_canonical_json(&bundle.prepared_execution_plan_json, "prepared Relax plan")?;
    let source_fem = source_fem_plan(&source_plan)?;
    if source_plan.common.requested_backend != BackendTarget::Fem
        || source_plan.common.resolved_backend != BackendTarget::Fem
        || source_plan.common.execution_mode != ExecutionMode::Strict
        || source_fem.fe_order != 1
    {
        bail!("portable FEM Relax is outside the strict P1 source scope");
    }
    fullmag_runner::validate_fem_relaxation_producer_source_scope(source_fem)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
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
    producer_provenance.validate_current_build_snapshot()
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("validate FEM Relax producer source snapshot against the running build")?;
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
    let periodic = !source_fem.mesh.periodic_node_pairs.is_empty();
    match (&bundle.lane_evidence_json, periodic) {
        (None, false) => {}
        (Some(bytes), true) => {
            let valid = ["fem_cpu_native", "fem_native_gpu"].iter().any(|engine| {
                fullmag_runner::decode_and_validate_fem_static_pbc_lane_attestation_v1(
                    bytes, source_fem, engine, "double",
                ).is_ok()
            });
            if !valid {
                bail!("portable FEM Relax has invalid native periodic lane evidence");
            }
        }
        _ => bail!("portable FEM Relax periodic lane evidence does not match the mesh"),
    }
    Ok((handoff, m0))
}


enum PublishedHandoffUse {
    NewExecution,
    HistoricalPublication,
}

/// Replay an exact published Relax handoff against the source run's durable
/// catalog, Started receipt, canonical plan and native certificates.
fn verify_published_handoff(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    source_step_id: &str,
    artifact: &fullmag_application::ResolvedStudyArtifact,
    maximum: usize,
    usage: PublishedHandoffUse,
) -> Result<(AcceptedFemRelaxStageHandoff, Vec<[f64; 3]>)> {
    let current_run_id = accepted.run.specification.run_id.as_str();
    let source_stage = accepted.study.steps.iter()
        .find(|candidate| candidate.step_id == source_step_id)
        .context("accepted FEM Relax source stage is missing")?;
    if !matches!(&source_stage.kind, StudyStepKind::Primitive { stage_kind: StudyPrimitiveStageKind::Relax })
        || !source_stage.outputs.iter().any(|output| {
            output.port_id == FEM_RELAX_STAGE_HANDOFF_PORT_ID
                && output.data_kind == StudyPortDataKind::Artifact
        })
        || artifact.data_kind != "artifact"
        || artifact.codec_id != FEM_RELAX_STAGE_HANDOFF_CODEC_ID
        || artifact.codec_version != FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION
        || maximum == 0
    {
        bail!("accepted FEM Relax source is not the required typed handoff");
    }
    let source_task_id = fullmag_session::task_id_for_study_step(current_run_id, source_step_id)?;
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
        || !source_task.artifact_ids.contains(&entry.artifact_id)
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
    if lineage.step_id != source_step_id
        || lineage.port_id != FEM_RELAX_STAGE_HANDOFF_PORT_ID
        || lineage.case_id != DEFAULT_CASE_ID
    {
        bail!("accepted FEM Relax artifact lineage differs from the exact declared StepOutput");
    }
    let source_preparation = accepted.read_task_preparation_receipt(store, &source_task_id)?;
    if source_preparation
        .accepted_run_source
        .as_ref()
        .is_none_or(|source| source.step_id != source_step_id || source.run_id.as_str() != current_run_id)
    {
        bail!("accepted FEM Relax preparation receipt is not bound to its source Run/step");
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
        || bundle.source_stage_id != source_step_id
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
    // Only re-publication of an existing result is independent of the
    // reader's build. All new solves must match before the solver starts.
    if matches!(usage, PublishedHandoffUse::NewExecution) {
        producer_provenance.validate_current_build_snapshot()
            .map_err(|error| anyhow::anyhow!(error.to_string()))
            .context("validate FEM Relax producer source snapshot against the running build")?;
    }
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
    let _ = PreparationBinding::from_receipt(&source_preparation)
        .context("validate exact accepted FEM Relax preparation binding")?;
    Ok((handoff, m0))
}


/// Find the unique successful source output and replay it before exposing a
/// reference. Local consumers can pin this object without a transport key.
pub(crate) fn published_relax_handoff_reference(
    store: &SessionStore,
    run_id: &fullmag_application::RunId,
    project_id: &fullmag_application::ProjectId,
    step_id: &str,
) -> Result<fullmag_application::ResolvedStudyArtifact> {
    let accepted = fullmag_runtime_control::load_accepted_study_snapshot(store, run_id, project_id)?;
    let catalog = store.read_artifact_catalog(run_id.as_str())?
        .context("accepted FEM Relax artifact catalog is missing")?;
    let mut entries = catalog.entries.iter().filter(|entry| {
        entry.study_output.as_ref().is_some_and(|lineage| {
            lineage.step_id == step_id && lineage.port_id == FEM_RELAX_STAGE_HANDOFF_PORT_ID
                && lineage.case_id == DEFAULT_CASE_ID
        })
    });
    let entry = entries.next().context("accepted FEM Relax handoff is not published")?;
    if entries.next().is_some() {
        bail!("accepted FEM Relax handoff is ambiguous");
    }
    let artifact = fullmag_application::ResolvedStudyArtifact {
        artifact_id: entry.artifact_id.clone(),
        object_ref: entry.object_ref.clone().context("accepted FEM Relax handoff has no CAS object")?,
        data_kind: "artifact".into(),
        codec_id: FEM_RELAX_STAGE_HANDOFF_CODEC_ID.into(),
        codec_version: FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION.into(),
    };
    verify_published_handoff(
        store, &accepted, step_id, &artifact, FEM_RELAX_STAGE_HANDOFF_MAX_BYTES,
        PublishedHandoffUse::NewExecution,
    )?;
    Ok(artifact)
}

/// Export only a replayed, successful source attempt. The portable signature
/// is optional for local use and mandatory when crossing independent stores.
pub(crate) fn export_certified_relax_handoff(
    store: &SessionStore,
    run_id: &fullmag_application::RunId,
    project_id: &fullmag_application::ProjectId,
    step_id: &str,
) -> Result<Vec<u8>> {
    let key = portable_key()?;
    let artifact = published_relax_handoff_reference(store, run_id, project_id, step_id)?;
    let bytes = store.cas().get_bounded(&artifact.object_ref, FEM_RELAX_STAGE_HANDOFF_MAX_BYTES as u64)?
        .context("verified FEM Relax handoff is missing")?;
    seal_portable_handoff(&bytes, &key)
}

/// Admit a portable handoff only after checking the configured authority and
/// replaying all native endpoint certificates. Arbitrary uploaded JSON cannot
/// establish a Relax producer.
pub(crate) fn import_certified_relax_handoff(
    store: &SessionStore,
    envelope: &[u8],
) -> Result<fullmag_application::ResolvedStudyArtifact> {
    let key = portable_key()?;
    let bytes = open_portable_handoff(envelope, &key)?;
    let bundle = decode_fem_relax_stage_handoff(bytes, FEM_RELAX_STAGE_HANDOFF_MAX_BYTES)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    replay_portable_handoff(&bundle)?;
    let object_ref = store.cas().put(envelope)?;
    Ok(fullmag_application::ResolvedStudyArtifact {
        artifact_id: format!("fem-relax-{}", object_ref.strip_prefix("sha256:").unwrap_or(&object_ref)),
        object_ref,
        data_kind: "artifact".into(),
        codec_id: FEM_RELAX_STAGE_HANDOFF_CODEC_ID.into(),
        codec_version: FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION.into(),
    })
}

/// Resolve the explicitly pinned map input. Raw objects are accepted only
/// when this store can independently prove their successful source attempt.
pub(crate) fn materialize_fmr_map_handoff(
    store: &SessionStore,
    step: &AcceptedWorkerStep,
) -> Result<Option<ExecutionPlanIR>> {
    let Some(map) = step.problem.problem_meta.runtime_metadata.get("fmr_map") else {
        return Ok(None);
    };
    if map.get("relax_handoff").is_some_and(serde_json::Value::is_null) {
        return Ok(None);
    }
    let ports: Vec<_> = step.study_inputs.iter()
        .filter(|port| port.port_id == FEM_RELAX_STAGE_HANDOFF_PORT_ID)
        .collect();
    let [port] = ports.as_slice() else {
        bail!("FMR map requires exactly one explicit Relax handoff input");
    };
    let StudyInputSource::PinnedArtifact { artifact_id, content_sha256 } = &port.source else {
        bail!("FMR map requires a pinned Relax handoff");
    };
    if !port.required || port.data_kind != StudyPortDataKind::Artifact || step.initial_state_overlay.is_some() {
        bail!("FMR map Relax handoff must be a required, unmodified Artifact");
    }
    let declared = map.get("relax_handoff").context("FMR map has no handoff declaration")?;
    if declared.get("kind").and_then(serde_json::Value::as_str) != Some("pinned_artifact")
        || declared.get("artifact_id").and_then(serde_json::Value::as_str) != Some(artifact_id)
        || declared.get("content_sha256").and_then(serde_json::Value::as_str) != Some(content_sha256)
    {
        bail!("FMR map handoff differs from its authored pin");
    }
    let input = step.resolved_input.inputs.get(FEM_RELAX_STAGE_HANDOFF_PORT_ID)
        .context("FMR map handoff was not resolved")?;
    input.validate().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let artifact = input.study_artifact.as_ref().context("FMR map handoff has no typed artifact")?;
    if artifact.artifact_id != *artifact_id || artifact.object_ref != *content_sha256
        || artifact.data_kind != "artifact" || artifact.codec_id != FEM_RELAX_STAGE_HANDOFF_CODEC_ID
        || artifact.codec_version != FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION
    {
        bail!("FMR map handoff differs from the accepted Artifact binding");
    }
    let maximum = usize::try_from(step.claim.lease.budget.storage_bytes).unwrap_or(usize::MAX)
        .min(usize::try_from(step.claim.lease.budget.memory_bytes / 8).unwrap_or(usize::MAX))
        .min(FEM_RELAX_STAGE_HANDOFF_MAX_BYTES);
    let bytes = store.cas().get_bounded(&artifact.object_ref, (maximum as u64).saturating_add(40))?
        .context("FMR map handoff CAS object is missing")?;
    if fullmag_application::study_artifact_content_sha256(&bytes) != artifact.object_ref {
        bail!("FMR map handoff CAS digest mismatch");
    }
    let portable = bytes.starts_with(PORTABLE_MAGIC);
    let payload = if portable {
        let key = portable_key()?;
        open_portable_handoff(&bytes, &key)?
    } else {
        &bytes
    };
    let bundle = decode_fem_relax_stage_handoff(payload, maximum)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let (handoff, m0) = if portable {
        replay_portable_handoff(&bundle)?
    } else {
        let run_id = fullmag_application::RunId::parse(&bundle.source_run_id)?;
        let intent = store.read_run_intent(run_id.as_str())?.context("local Relax source run is missing")?;
        let specification: fullmag_application::RunSpecification =
            serde_json::from_value(intent.specification).context("decode local Relax source specification")?;
        let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            store, &run_id, &specification.snapshot.project_id,
        )?;
        verify_published_handoff(
            store, &accepted, &bundle.source_stage_id, artifact, maximum, PublishedHandoffUse::NewExecution,
        )?
    };
    let stage = map.get("stage").and_then(serde_json::Value::as_str)
        .context("FMR map has no stage kind")?;
    match (stage, &step.execution_plan.backend_plan) {
        ("rf", BackendPlanIR::FemFrequencyResponse(_)) => {
            let plan = fullmag_runner::materialize_accepted_fem_frequency_response_relax_handoff(
                &step.execution_plan, &handoff, &m0,
            ).map_err(|error| anyhow::anyhow!(error.to_string()))?;
            Ok(Some(plan))
        }
        ("relax", BackendPlanIR::Fem(target)) if target.fe_order == 1 && target.relaxation.is_some() => {
            let source: ExecutionPlanIR = decode_canonical_json(&bundle.prepared_execution_plan_json, "prepared Relax plan")?;
            let source_fem = source_fem_plan(&source)?;
            fullmag_runner::validate_fem_relax_seed_compatibility(source_fem, target)
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            let source_layout = fullmag_runner::study_magnetization_layout_for_plan(&source)
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            let bound = fullmag_runner::materialize_study_magnetization_input(&step.execution_plan, &source_layout, &m0)
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
            Ok(Some(bound))
        }
        _ => bail!("FMR map handoff is not bound to a supported P1 Relax or RF stage"),
    }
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
    verify_modal_handoff(store, accepted, step, target, PublishedHandoffUse::NewExecution)
}

/// Verify an already computed immutable modal generation. The original solver
/// diagnostics must reference this exact handoff. Never return an executable
/// plan to the recovery path.
pub(crate) fn recover_modal_handoff(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    step: &AcceptedWorkerStep,
    target: &ExecutionPlanIR,
) -> Result<AcceptedFemRelaxStageHandoff> {
    let (_, handoff) = verify_modal_handoff(
        store, accepted, step, target, PublishedHandoffUse::HistoricalPublication,
    )?;
    Ok(handoff)
}

fn verify_modal_handoff(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    step: &AcceptedWorkerStep,
    target: &ExecutionPlanIR,
    usage: PublishedHandoffUse,
) -> Result<(ExecutionPlanIR, AcceptedFemRelaxStageHandoff)> {
    let ports: Vec<_> = step.study_inputs.iter()
        .filter(|port| port.port_id == FEM_RELAX_STAGE_HANDOFF_PORT_ID).collect();
    let [port] = ports.as_slice() else {
        bail!("accepted FEM modal solve requires exactly one explicit Relax handoff input");
    };
    let StudyInputSource::StepOutput { step_id, port: source_port, case_id } = &port.source else {
        bail!("accepted FEM modal Relax handoff must be an explicit StepOutput");
    };
    if !port.required || port.data_kind != StudyPortDataKind::Artifact
        || source_port != FEM_RELAX_STAGE_HANDOFF_PORT_ID || case_id != DEFAULT_CASE_ID
        || accepted.run.specification.run_id != step.claim.run_id
    {
        bail!("accepted FEM modal Relax handoff differs from its fixed source contract");
    }
    let resolved = step.resolved_input.inputs.get(&port.port_id)
        .context("accepted FEM modal handoff input was not resolved")?;
    resolved.validate().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let artifact = resolved.study_artifact.as_ref()
        .context("accepted FEM modal handoff input has no typed artifact reference")?;
    let maximum = usize::try_from(step.claim.lease.budget.storage_bytes).unwrap_or(usize::MAX)
        .min(usize::try_from(step.claim.lease.budget.memory_bytes / 8).unwrap_or(usize::MAX))
        .min(FEM_RELAX_STAGE_HANDOFF_MAX_BYTES);
    let (handoff, m0) = verify_published_handoff(
        store, accepted, step_id, artifact, maximum, usage,
    )?;
    let plan = fullmag_runner::materialize_accepted_fem_eigen_relax_handoff(target, &handoff, &m0)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("bind the modal plan to its verified Relax equilibrium")?;
    Ok((plan, handoff))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_modal_equilibrium_requires_a_matching_build_for_field_map_reuse() {
        use crate::accepted_study_worker::recovered_modal_publication::tests::setup_failed_modal_attempt;

        let fixture = setup_failed_modal_attempt(false);
        let intent = fixture.store.read_run_intent(&fixture.run_id).unwrap().unwrap();
        let spec: fullmag_application::RunSpecification =
            serde_json::from_value(intent.specification).unwrap();
        let reference = published_relax_handoff_reference(
            &fixture.store, &spec.run_id, &spec.snapshot.project_id, "relax",
        );
        // This fixture was produced by the historical modal build.
        if fullmag_build_info::identity().source_snapshot_sha256 == "a".repeat(64) {
            assert!(reference.is_ok());
        } else {
            let error = reference.err().expect("a new FMR solve needs its own build identity");
            assert!(format!("{error:#}").contains("fem_relaxation_producer_build_snapshot_"));
        }
    }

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
