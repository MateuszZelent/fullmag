//! Accepted modal execution and publication. The accepted worker owns scheduling and leases.

#[path = "accepted_bdmm_worker.rs"]
mod bdmm;
pub(crate) use bdmm::{bdmm_generation_budget, fem_bdmm_header, prepare_bdmm};

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use fullmag_antenna_artifacts::artifact_json::UnambiguousJson;
use fullmag_application::{
    decode_fem_relax_stage_handoff, decode_modal_eigen_bundle, decode_modal_eigen_manifest_v2,
    encode_modal_eigen_manifest_v2, study_artifact_content_sha256, FemRelaxStageHandoff,
    ModalEigenBundle, ModalEigenManifestMember, ModalEigenManifestOwner,
    ModalEigenManifestRecovery, ModalEigenManifestV2, PreparationBinding, RunDependency,
    FEM_RELAX_STAGE_HANDOFF_CODEC_ID, FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION,
    FEM_RELAX_STAGE_HANDOFF_MAX_BYTES, FEM_RELAX_STAGE_HANDOFF_PORT_ID,
    MODAL_EIGEN_BUNDLE_CODEC_ID, MODAL_EIGEN_BUNDLE_CODEC_VERSION, MODAL_EIGEN_BUNDLE_MAX_BYTES,
    MODAL_EIGEN_MANIFEST_CODEC_ID, MODAL_EIGEN_MANIFEST_CODEC_VERSION,
    MODAL_EIGEN_MANIFEST_MAX_MEMBERS, MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES,
    MODAL_EIGEN_MANIFEST_SCHEMA_V2, MODAL_EIGEN_OUTPUT_PORT,
};
use fullmag_authoring::{
    StudyInputPort, StudyInputSource, StudyOutputPort, StudyPortDataKind, StudyPrimitiveStageKind,
    StudyStepKind,
};
use fullmag_ir::{
    BackendPlanIR, BackendTarget, EquilibriumSourceIR, ExecutionDevice, ExecutionMode,
    ExecutionPlanIR, ExecutionPrecision, FemEigenPlanIR, FemPlanIR, GpuSelectorIR, KSamplingIR,
    ModalStorageProfileIR, OutputIR, StageCompletionIR, StageMetricKind, StageStopReason, StudyIR,
};
use fullmag_runner::artifact_generation::{self, GenerationCommit, PublicationOwner};
use fullmag_runner::eigen::{expand_k_sampling, FrequencyDomainArtifactIdentity};
use fullmag_runner::{
    AcceptedFemRelaxExactArtifacts, AcceptedFemRelaxStageHandoff, CertifiedFemEquilibriumFields,
    FemMeshPayload, FemRelaxationProducerProvenance, RecomputedFemLinearizationCertificateV1,
    RunStatus, StageFemMeshAsset, StepAction,
};
use fullmag_runtime_control::{AcceptedStudySnapshot, AcceptedWorkerStep, StudyOutputPayload};
use fullmag_session::SessionStore;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) const FEM_EQUILIBRIUM_CERTIFICATE_PORT_ID: &str = "equilibrium_artifact";
pub(crate) const FEM_EQUILIBRIUM_CERTIFICATE_CODEC_ID: &str = "fullmag.fem.equilibrium_certificate";
pub(crate) const FEM_EQUILIBRIUM_CERTIFICATE_CODEC_VERSION: &str = "v1";
pub(crate) const FEM_EQUILIBRIUM_CERTIFICATE_SCHEMA_V1: &str =
    "fullmag.fem.equilibrium_certificate.v1";

const INTERNAL_SESSION_META_DIR: &str = ".fullmag";
const RELAX_SOURCE_STAGE_KIND: &str = "relaxation";
const HANDOFF_BINARY_MAGIC: &[u8; 8] = b"FMMRHL01";
const CANONICAL_SESSION_UPLOAD_FILENAMES: &[&str] = &[
    "relax_handoff.fmrhl",
    "equilibrium_certificate.v1.json",
    "equilibrium_artifact.v8.json",
    "equilibrium_artifact.v7.json",
];

/// Terminal scientific error returned when an upstream `Relax` handoff stopped
/// because its step/time budget was exhausted before convergence and the modal
/// stage did not explicitly request diagnostic `equilibrium_acceptance="force"`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PrecertifiedRelaxHandoffBudgetExhausted(pub(crate) StageStopReason);

impl std::fmt::Display for PrecertifiedRelaxHandoffBudgetExhausted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "RelaxHandoffBudgetExhausted: relax_stage_handoff_completion_not_accepted: Relax reached {:?} before convergence",
            self.0
        )
    }
}

impl std::error::Error for PrecertifiedRelaxHandoffBudgetExhausted {}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ModalEquilibriumAcceptancePolicy {
    Certified,
    Force,
}

impl ModalEquilibriumAcceptancePolicy {
    pub(crate) fn from_problem(problem: &fullmag_ir::ProblemIR) -> Result<Self> {
        let parse_entry = |key: &str| -> Result<Option<Self>> {
            let Some(raw) = problem.problem_meta.runtime_metadata.get(key) else {
                return Ok(None);
            };
            let text = raw.as_str().with_context(|| {
                format!("modal runtime_metadata `{key}` must be a string (`certified` or `force`)")
            })?;
            match text {
                "certified" => Ok(Some(Self::Certified)),
                "force" => Ok(Some(Self::Force)),
                other => bail!(
                    "invalid modal `{key}` value `{other}`: expected `certified` or `force`"
                ),
            }
        };
        let modal_key = parse_entry("modal_equilibrium_acceptance")?;
        let alias_key = parse_entry("equilibrium_acceptance")?;
        match (modal_key, alias_key) {
            (Some(a), Some(b)) if a != b => {
                bail!("conflicting modal_equilibrium_acceptance and equilibrium_acceptance policies")
            }
            (Some(policy), _) | (None, Some(policy)) => Ok(policy),
            (None, None) => Ok(Self::Certified),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExecutionIntentDescriptor {
    pub backend: String,
    pub device: String,
    pub precision: String,
    pub mode: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResolvedExecutionDescriptor {
    pub backend: String,
    pub device: String,
    pub precision: String,
    pub mode: String,
    pub engine: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModalExecutionLaneProvenance {
    pub requested_execution: ExecutionIntentDescriptor,
    pub resolved_execution: ResolvedExecutionDescriptor,
}

impl ModalExecutionLaneProvenance {
    pub(crate) fn validate(&self, owner_label: &str) -> Result<()> {
        if !matches!(self.requested_execution.backend.as_str(), "fem" | "auto")
            || self.resolved_execution.backend != "fem"
        {
            bail!("{owner_label} execution provenance requires FEM backend resolution");
        }
        if !matches!(
            self.requested_execution.device.as_str(),
            "cpu" | "gpu" | "auto"
        ) || !matches!(self.resolved_execution.device.as_str(), "cpu" | "gpu")
        {
            bail!(
                "{owner_label} execution provenance has invalid device intent `{}` or resolved device `{}`",
                self.requested_execution.device,
                self.resolved_execution.device
            );
        }
        if self.requested_execution.device != "auto"
            && self.requested_execution.device != self.resolved_execution.device
        {
            bail!(
                "{owner_label} execution lane violation: requested device `{}` cannot silently resolve to `{}` in strict mode",
                self.requested_execution.device,
                self.resolved_execution.device
            );
        }
        if self.requested_execution.precision != "double"
            || self.resolved_execution.precision != "double"
            || self.requested_execution.mode != "strict"
            || self.resolved_execution.mode != "strict"
            || self.resolved_execution.engine.trim().is_empty()
        {
            bail!("{owner_label} execution provenance requires strict FP64 execution and a non-empty engine id");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HydratedEquilibriumCertificateDigests {
    pub equilibrium_artifact_sha256: String,
    pub linearization_state_sha256: String,
    pub operator_input_signature_sha256: String,
    pub mesh_content_sha256: String,
    pub node_indexing_sha256: String,
    pub part_registry_sha256: String,
}

impl HydratedEquilibriumCertificateDigests {
    pub(crate) fn validate_format(&self) -> Result<()> {
        for (name, digest) in [
            ("equilibrium_artifact_sha256", &self.equilibrium_artifact_sha256),
            ("linearization_state_sha256", &self.linearization_state_sha256),
            (
                "operator_input_signature_sha256",
                &self.operator_input_signature_sha256,
            ),
            ("mesh_content_sha256", &self.mesh_content_sha256),
            ("node_indexing_sha256", &self.node_indexing_sha256),
            ("part_registry_sha256", &self.part_registry_sha256),
        ] {
            if !is_canonical_prefixed_sha256(digest) {
                bail!("invalid canonical sha256 digest for `{name}`: `{digest}`");
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct HydratedEquilibriumProvenance {
    pub source_kind: String,
    pub source_run_id: String,
    pub source_stage_id: String,
    pub acceptance_policy: ModalEquilibriumAcceptancePolicy,
    pub converged: bool,
    pub stop_reason: Option<StageStopReason>,
    pub handoff_content_sha256: String,
    pub equilibrium_m0_sha256: String,
    pub producer_execution: ModalExecutionLaneProvenance,
    pub consumer_execution: ModalExecutionLaneProvenance,
    pub digests: HydratedEquilibriumCertificateDigests,
}

/// Self-contained JSON envelope for `fullmag.fem.equilibrium_certificate@v1`,
/// supporting both CAS `PinnedArtifact` inputs and single-file session uploads
/// via `/v2/sessions/current/files/upload`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FemEquilibriumCertificateV1 {
    pub schema_version: String,
    pub producer_execution: ModalExecutionLaneProvenance,
    pub digests: HydratedEquilibriumCertificateDigests,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equilibrium_artifact: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equilibrium_artifact_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linearization_state: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linearization_state_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator_input_signature: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relax_handoff_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relax_handoff_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relax_handoff_sha256: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct ModalManifestPublishContext {
    pub(crate) bdmm_basis: Option<fullmag_ir::BlochBasisIR>,
    pub(crate) fem_bdmm_header: Option<Value>,
    pub(crate) identity: FrequencyDomainArtifactIdentity,
    pub(crate) task_id: String,
    pub(crate) attempt_id: String,
    pub(crate) ownership_epoch: u64,
    pub(crate) case_id: String,
    pub(crate) samples: Vec<[f64; 3]>,
    pub(crate) resolved_device: Option<String>,
}

enum ModalInput {
    Fem {
        mesh: StageFemMeshAsset,
        relax_handoff: fullmag_runner::AcceptedFemRelaxStageHandoff,
    },
    Bdmm(fullmag_ir::BlochBasisIR),
}

pub(crate) struct PreparedModalExecution {
    pub(crate) problem: fullmag_ir::ProblemIR,
    plan: fullmag_ir::ExecutionPlanIR,
    fem_bdmm_header: Option<Value>,
    input: ModalInput,
    pub(crate) identity: FrequencyDomainArtifactIdentity,
    hydration_provenance: Option<HydratedEquilibriumProvenance>,
    task_id: String,
    attempt_id: String,
    ownership_epoch: u64,
    case_id: String,
    samples: Vec<[f64; 3]>,
    requested_device: String,
    resolved_device: String,
    pub(crate) estimated_generation_bytes: u64,
    pub(crate) storage_bytes: u64,
    pub(crate) estimated_saved_mode_fields: u64,
}

impl PreparedModalExecution {
    pub(crate) fn sample_count(&self) -> usize {
        self.samples.len()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn requested_device(&self) -> &str {
        &self.requested_device
    }

    pub(crate) fn resolved_device(&self) -> &str {
        &self.resolved_device
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn hydration_provenance(&self) -> Option<&HydratedEquilibriumProvenance> {
        self.hydration_provenance.as_ref()
    }

    pub(crate) fn requested_modes(&self) -> u64 {
        match &self.problem.study {
            fullmag_ir::StudyIR::Eigenmodes { count, .. } => u64::from(*count),
            _ => 0,
        }
    }

    pub(crate) fn publish_context(&self) -> ModalManifestPublishContext {
        ModalManifestPublishContext {
            fem_bdmm_header: self.fem_bdmm_header.clone(),
            bdmm_basis: match &self.input {
                ModalInput::Bdmm(basis) => Some(*basis),
                ModalInput::Fem { .. } => None,
            },
            identity: self.identity.clone(),
            task_id: self.task_id.clone(),
            attempt_id: self.attempt_id.clone(),
            ownership_epoch: self.ownership_epoch,
            case_id: self.case_id.clone(),
            samples: self.samples.clone(),
            resolved_device: Some(self.resolved_device.clone()),
        }
    }
}

pub(crate) fn validate_declared_outputs(outputs: &[StudyOutputPort]) -> Result<()> {
    if outputs.len() != 1
        || outputs[0].port_id != MODAL_EIGEN_OUTPUT_PORT
        || outputs[0].data_kind != StudyPortDataKind::Artifact
    {
        bail!("accepted FEM modal solve requires its exact modal artifacts output");
    }
    Ok(())
}

pub(crate) fn prepare(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    step: &AcceptedWorkerStep,
    study_step: &fullmag_authoring::StudyStep,
    case_id: &str,
    runtime: &crate::accepted_study_worker::AcceptedFemRuntime,
    identity: FrequencyDomainArtifactIdentity,
) -> Result<PreparedModalExecution> {
    validate_declared_outputs(&study_step.outputs)?;
    if !matches!(
        &study_step.kind,
        fullmag_authoring::StudyStepKind::Primitive {
            stage_kind: fullmag_authoring::StudyPrimitiveStageKind::Eigenmodes
        }
    ) || step.until_seconds.is_some()
    {
        bail!("accepted modal execution requires an eigenmodes stage without a time horizon");
    }
    let request = &step.resolved_input.requested_execution;
    let valid_device_lease = matches!(request.device.as_str(), "cpu" | "gpu" | "auto")
        && matches!(runtime.resolved_device.as_str(), "cpu" | "gpu")
        && (request.device == "auto" || request.device == runtime.resolved_device)
        && ((runtime.resolved_device == "cpu" && runtime.gpu_uuid.is_none())
            || (runtime.resolved_device == "gpu" && runtime.gpu_uuid.is_some()));
    if request.backend != "fem"
        || !valid_device_lease
        || request.precision != "double"
        || step.problem.backend_policy.execution_precision != ExecutionPrecision::Double
        || request.mode != "strict"
    {
        bail!("accepted FEM modal execution requires strict FP64 FEM and a matching CPU or GPU lease");
    }
    identity.validate()?;
    let acceptance_policy = ModalEquilibriumAcceptancePolicy::from_problem(&step.problem)?;
    validate_consumer_problem_device_provenance(&step.problem, &request.device)?;
    let preparation = accepted.read_task_preparation_receipt(store, step.claim.task_id.as_str())?;
    if PreparationBinding::from_receipt(&preparation)? != step.resolved_input.preparation {
        bail!("modal worker preparation differs from the accepted input binding");
    }
    let declared_plan = &step.execution_plan;
    let equilibrium_route = classify_modal_equilibrium_route(
        store,
        accepted,
        step,
        declared_plan,
        &identity.session_id,
    )?;
    let normalized_for_plan_gate = match &equilibrium_route {
        ModalEquilibriumRoute::InRunStepOutput => None,
        ModalEquilibriumRoute::PinnedCasArtifact { .. }
        | ModalEquilibriumRoute::UploadedSessionWorkspace { .. } => {
            Some(normalize_eigen_plan_for_handoff_binding(declared_plan)?)
        }
    };
    let gate_plan = normalized_for_plan_gate.as_ref().unwrap_or(declared_plan);
    let eigen = fullmag_plan::accepted_fem_eigen_preparation_plan(BackendTarget::Fem, gate_plan)
        .context("validate the accepted FEM modal plan")?;
    let fem_bdmm_header = fem_bdmm_header(eigen)?;
    let consumer_execution =
        validate_consumer_modal_execution_provenance(request, runtime, gate_plan)?;
    let model = &step.problem;
    if model
        .current_density
        .is_some_and(|density| density != [0.0; 3])
        || !model.current_modules.is_empty()
        || !model.spin_transport_modules.is_empty()
        || !model.spin_torque_modules.is_empty()
        || !model.field_drives.is_empty()
        || !model.mask_field_drives.is_empty()
        || !model.solved_antenna_drives.is_empty()
    {
        bail!("accepted passive FEM modal solve requires a model without spin transport");
    }
    let sample_count = eigen
        .k_sampling
        .as_ref()
        .map_or(1, KSamplingIR::sample_count_hint);
    let sample_bytes = sample_count
        .checked_mul(
            std::mem::size_of::<fullmag_runner::eigen::KSampleDescriptor>()
                + std::mem::size_of::<[f64; 3]>(),
        )
        .context("modal sample budget overflow")?;
    if sample_count == 0 || u64::try_from(sample_bytes)? > step.claim.lease.budget.memory_bytes / 8
    {
        bail!("accepted modal path exceeds its bounded sample count");
    }
    bdmm::check_fem_bdmm_memory(eigen, model, sample_count, step.claim.lease.budget.memory_bytes)?;
    let samples: Vec<[f64; 3]> = expand_k_sampling(eigen.k_sampling.as_ref())
        .map_err(anyhow::Error::msg)?
        .into_iter()
        .map(|sample| sample.k_vector)
        .collect();
    let (plan, relax_handoff, hydration_provenance) = match equilibrium_route {
        ModalEquilibriumRoute::InRunStepOutput => {
            let (bound_plan, handoff) =
                crate::accepted_relax_equilibrium::prepare_modal_handoff(
                    store,
                    accepted,
                    step,
                    declared_plan,
                )
                .context("bind exact accepted Relax-to-Eigen equilibrium")?;
            (bound_plan, handoff, None)
        }
        route => {
            let (bound_plan, handoff, provenance) = hydrate_precertified_modal_equilibrium(
                store,
                accepted,
                step,
                gate_plan,
                route,
                acceptance_policy,
                consumer_execution,
            )
            .context("hydrate pre-certified equilibrium for standalone FEM modal execution")?;
            (bound_plan, handoff, Some(provenance))
        }
    };
    let mut problem = step.problem.clone();
    if matches!(
        &problem.study,
        StudyIR::Eigenmodes {
            equilibrium: EquilibriumSourceIR::Artifact { .. } | EquilibriumSourceIR::Provided,
            ..
        }
    ) {
        if let StudyIR::Eigenmodes { equilibrium, .. } = &mut problem.study {
            *equilibrium = EquilibriumSourceIR::RelaxedInitialState;
        }
    }
    bind_modal_producer(&mut problem, &identity)?;
    if let Some(ref provenance) = hydration_provenance {
        problem.problem_meta.runtime_metadata.insert(
            "hydrated_equilibrium_provenance".into(),
            serde_json::to_value(provenance)
                .context("serialize hydrated modal equilibrium provenance")?,
        );
    }
    let resolved = fullmag_runner::resolve_planned_runtime_engine(&problem, &plan)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if resolved.backend_family != "fem_eigen" || resolved.accelerator != runtime.resolved_device {
        bail!("accepted modal runtime no longer matches the planned FEM modal backend");
    }
    let mesh = StageFemMeshAsset::build_from_backend_plan(&plan.backend_plan)
        .context("accepted modal plan is missing the exact stage mesh identity")?;
    let storage_bytes = step.claim.lease.budget.storage_bytes;
    let (mode_count, all_modes) = modal_output_selection(&problem, eigen.count);
    let (storage_profile, legacy_export) =
        resolve_modal_storage_profile(&problem.study.sampling().outputs);
    let estimated_generation_bytes = estimate_modal_generation_bytes(
        mesh.payload.nodes.len(),
        mesh.payload.cells.len(),
        samples.len(),
        mode_count,
        all_modes,
        storage_profile,
        legacy_export,
    );
    let estimated_saved_mode_fields = (mode_count as u64).saturating_mul(samples.len() as u64);
    Ok(PreparedModalExecution {
        problem,
        plan,
        fem_bdmm_header,
        input: ModalInput::Fem { mesh, relax_handoff },
        identity,
        hydration_provenance,
        task_id: step.claim.task_id.as_str().into(),
        attempt_id: step.claim.attempt_id.as_str().into(),
        ownership_epoch: step.claim.ownership_epoch.value(),
        case_id: case_id.into(),
        samples,
        requested_device: request.device.clone(),
        resolved_device: runtime.resolved_device.clone(),
        estimated_generation_bytes,
        storage_bytes,
        estimated_saved_mode_fields,
    })
}

#[derive(Clone, Debug)]
enum ModalEquilibriumRoute {
    InRunStepOutput,
    PinnedCasArtifact {
        port_id: String,
        artifact_id: String,
        content_sha256: String,
    },
    UploadedSessionWorkspace {
        session_dir: Option<PathBuf>,
        relative_path: String,
        pinned_cas_sha256: Option<String>,
    },
}

fn is_equilibrium_input_port(port: &StudyInputPort) -> bool {
    matches!(
        port.port_id.as_str(),
        FEM_RELAX_STAGE_HANDOFF_PORT_ID | FEM_EQUILIBRIUM_CERTIFICATE_PORT_ID
    )
}

fn is_canonical_prefixed_sha256(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn normalize_cas_digest_key(raw: &str) -> Result<(String, String)> {
    let hex = raw.strip_prefix("sha256:").unwrap_or(raw);
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        bail!("invalid SHA-256 digest `{raw}`");
    }
    Ok((hex.to_owned(), format!("sha256:{hex}")))
}

fn prefixed_sha256_bytes(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn canonical_json_prefixed_sha256<T: Serialize + ?Sized>(
    label: &str,
    value: &T,
) -> Result<String> {
    let encoded =
        serde_json::to_vec(value).with_context(|| format!("serialize `{label}` digest preimage"))?;
    Ok(prefixed_sha256_bytes(&encoded))
}

fn namespaced_canonical_json_sha256(namespace: &str, value: &Value) -> String {
    let encoded = fullmag_session::canonical_json_bytes(value);
    let mut hasher = Sha256::new();
    hasher.update(namespace.as_bytes());
    hasher.update([0_u8]);
    hasher.update(&encoded);
    format!("sha256:{:x}", hasher.finalize())
}

/// Deterministic per-session upload folder key matching `script::session_folder_key`.
pub(crate) fn modal_session_folder_key(session_id: &str) -> String {
    let prefix: String = session_id
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let prefix = if prefix.is_empty() {
        "default"
    } else {
        prefix.as_str()
    };
    let digest = format!("{:x}", Sha256::digest(session_id.as_bytes()));
    format!("{prefix}-{}", &digest[..16])
}

/// Canonical mesh content digest (`fem_mesh_topology_fingerprint`) binding node
/// coordinates, element connectivity, region markers, boundary facets, and PBC pairs.
pub(crate) fn compute_modal_mesh_content_sha256(mesh: &FemMeshPayload) -> String {
    fullmag_runner::fem_mesh_topology_fingerprint(mesh)
}

/// Canonical node/cell/facet indexing digest matching `AcceptedFemRelaxStageHandoff`.
pub(crate) fn compute_modal_node_indexing_sha256(mesh: &FemMeshPayload) -> Result<String> {
    canonical_json_prefixed_sha256(
        "relax_stage_mesh_indexing",
        &serde_json::json!({
            "cells": mesh.cells,
            "element_markers": mesh.element_markers,
            "facets": mesh.facets,
            "boundary_markers": mesh.boundary_markers,
            "periodic_boundary_pairs": mesh.periodic_boundary_pairs,
            "periodic_node_pairs": mesh.periodic_node_pairs,
        }),
    )
}

/// Canonical object-segment / mesh-part / domain-frame registry digest.
pub(crate) fn compute_modal_part_registry_sha256(mesh: &FemMeshPayload) -> Result<String> {
    canonical_json_prefixed_sha256(
        "relax_stage_mesh_part_registry",
        &serde_json::json!({
            "object_segments": mesh.object_segments,
            "mesh_parts": mesh.mesh_parts,
            "domain_mesh_mode": mesh.domain_mesh_mode,
            "domain_frame": mesh.domain_frame,
        }),
    )
}

/// Deterministic SHA-256 signature binding all static & modal operator inputs of
/// a `FemEigenPlanIR` to its certified equilibrium handoff and mesh identity.
pub(crate) fn compute_modal_operator_input_signature_sha256(
    eigen: &FemEigenPlanIR,
    mesh: &FemMeshPayload,
    equilibrium_content_sha256: &str,
    certified_fields_content_sha256: &str,
    material_signature: &str,
    static_physics_signature: &str,
    boundary_signature: &str,
) -> Result<String> {
    let mesh_content_sha256 = compute_modal_mesh_content_sha256(mesh);
    let node_indexing_sha256 = compute_modal_node_indexing_sha256(mesh)?;
    let part_registry_sha256 = compute_modal_part_registry_sha256(mesh)?;
    canonical_json_prefixed_sha256(
        "modal_operator_input_signature.v1",
        &serde_json::json!({
            "schema_version": "modal_operator_input_signature.v1",
            "fe_order": eigen.fe_order,
            "precision": eigen.precision,
            "operator": eigen.operator,
            "damping_policy": eigen.damping_policy,
            "magnetostatic_bc": eigen.magnetostatic_bc,
            "spin_wave_bc": eigen.spin_wave_bc,
            "enable_exchange": eigen.enable_exchange,
            "enable_demag": eigen.enable_demag,
            "external_field_a_per_m": eigen.external_field,
            "gyromagnetic_ratio": eigen.gyromagnetic_ratio,
            "mesh_content_sha256": mesh_content_sha256,
            "node_indexing_sha256": node_indexing_sha256,
            "part_registry_sha256": part_registry_sha256,
            "equilibrium_content_sha256": equilibrium_content_sha256,
            "certified_fields_content_sha256": certified_fields_content_sha256,
            "equilibrium_material_signature": material_signature,
            "equilibrium_static_physics_signature": static_physics_signature,
            "equilibrium_boundary_signature": boundary_signature,
        }),
    )
}

fn validate_consumer_problem_device_provenance(
    problem: &fullmag_ir::ProblemIR,
    requested_device: &str,
) -> Result<()> {
    if let Some(selection) = problem.problem_meta.runtime_metadata.get("runtime_selection") {
        let obj = selection
            .as_object()
            .context("modal problem runtime_selection metadata must be an object")?;
        if let Some(raw_device) = obj.get("device").and_then(Value::as_str) {
            let normalized = raw_device.replace("cuda", "gpu");
            if !matches!(normalized.as_str(), "cpu" | "gpu" | "auto") {
                bail!("modal problem runtime_selection.device `{raw_device}` is invalid");
            }
            if requested_device == "auto" && normalized != "auto" {
                bail!(
                    "modal consumer provenance violation: requested_execution.device=`auto` cannot be erased by runtime_selection.device=`{normalized}`"
                );
            }
            if requested_device != "auto" && normalized != "auto" && normalized != requested_device {
                bail!(
                    "modal consumer provenance conflict: requested_execution.device=`{requested_device}` contradicts runtime_selection.device=`{normalized}`"
                );
            }
        }
    }
    Ok(())
}

fn validate_consumer_modal_execution_provenance(
    request: &fullmag_application::RequestedExecution,
    runtime: &crate::accepted_study_worker::AcceptedFemRuntime,
    plan: &ExecutionPlanIR,
) -> Result<ModalExecutionLaneProvenance> {
    let resolution = plan
        .provenance
        .fem_eigen_execution_resolution
        .as_ref()
        .context("accepted FEM modal plan is missing fem_eigen_execution_resolution provenance")?;
    let plan_requested_device = match resolution.requested_device {
        ExecutionDevice::Auto => "auto",
        ExecutionDevice::Cpu => "cpu",
        ExecutionDevice::Gpu => "gpu",
    };
    let plan_resolved_device = match resolution.resolved_device {
        ExecutionDevice::Cpu => "cpu",
        ExecutionDevice::Gpu => "gpu",
        ExecutionDevice::Auto => bail!("FEM modal execution resolution cannot leave resolved_device=`auto`"),
    };
    if request.device == "auto" && plan_requested_device != "auto" {
        bail!(
            "modal consumer provenance violation: requested `auto` was dropped in plan provenance (`{plan_requested_device}`)"
        );
    }
    if request.device != "auto" && plan_requested_device != request.device {
        bail!(
            "modal consumer provenance mismatch: step requested `{}` but plan provenance recorded `{plan_requested_device}`",
            request.device
        );
    }
    if plan_resolved_device != runtime.resolved_device {
        bail!(
            "modal consumer resolved device `{plan_resolved_device}` differs from leased device `{}`",
            runtime.resolved_device
        );
    }
    if resolution.fallback_used || resolution.fallback_reason.is_some() {
        bail!("modal consumer execution provenance rejects fallback in strict mode");
    }
    let engine_value = serde_json::to_value(resolution.resolved_engine)
        .context("serialize resolved FEM modal engine")?;
    let engine = engine_value
        .as_str()
        .unwrap_or("fem_eigen_native")
        .to_owned();
    let provenance = ModalExecutionLaneProvenance {
        requested_execution: ExecutionIntentDescriptor {
            backend: request.backend.clone(),
            device: request.device.clone(),
            precision: request.precision.clone(),
            mode: request.mode.clone(),
        },
        resolved_execution: ResolvedExecutionDescriptor {
            backend: plan.common.resolved_backend.as_str().to_owned(),
            device: runtime.resolved_device.clone(),
            precision: "double".into(),
            mode: "strict".into(),
            engine,
        },
    };
    provenance.validate("consumer FemEigen")?;
    Ok(provenance)
}

fn normalize_eigen_plan_for_handoff_binding(plan: &ExecutionPlanIR) -> Result<ExecutionPlanIR> {
    let mut normalized = plan.clone();
    let BackendPlanIR::FemEigen(eigen) = &mut normalized.backend_plan else {
        bail!("accepted FEM modal execution requires a FEM eigen execution plan");
    };
    eigen.equilibrium = EquilibriumSourceIR::RelaxedInitialState;
    Ok(normalized)
}

fn classify_modal_equilibrium_route(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    step: &AcceptedWorkerStep,
    declared_plan: &ExecutionPlanIR,
    session_id: &str,
) -> Result<ModalEquilibriumRoute> {
    let BackendPlanIR::FemEigen(declared_eigen) = &declared_plan.backend_plan else {
        bail!("accepted FEM modal execution requires a FEM eigen execution plan");
    };
    let eq_ports: Vec<&StudyInputPort> = step
        .study_inputs
        .iter()
        .filter(|port| is_equilibrium_input_port(port))
        .collect();
    if eq_ports.len() > 1 {
        bail!("accepted FEM modal solve cannot bind multiple equilibrium handoff input ports");
    }
    if let [port] = eq_ports.as_slice() {
        if !port.required || port.data_kind != StudyPortDataKind::Artifact {
            bail!(
                "accepted FEM modal equilibrium input `{}` must be a required Artifact port",
                port.port_id
            );
        }
        return match &port.source {
            StudyInputSource::StepOutput { .. } => {
                if port.port_id != FEM_RELAX_STAGE_HANDOFF_PORT_ID {
                    bail!(
                        "in-run StepOutput modal equilibrium input must use port `{FEM_RELAX_STAGE_HANDOFF_PORT_ID}`"
                    );
                }
                Ok(ModalEquilibriumRoute::InRunStepOutput)
            }
            StudyInputSource::PinnedArtifact {
                artifact_id,
                content_sha256,
            } => {
                if artifact_id.trim().is_empty() {
                    bail!("pinned modal equilibrium artifact_id cannot be empty");
                }
                let _ = normalize_cas_digest_key(content_sha256)?;
                Ok(ModalEquilibriumRoute::PinnedCasArtifact {
                    port_id: port.port_id.clone(),
                    artifact_id: artifact_id.clone(),
                    content_sha256: content_sha256.clone(),
                })
            }
            other => bail!(
                "unsupported modal equilibrium StudyInputSource `{other:?}` on port `{}`",
                port.port_id
            ),
        };
    }

    // No StudyInputPort was declared on the eigenmodes step. Check whether the
    // study contains an in-run Relax step (which would require an explicit StepOutput edge).
    let has_in_run_relax_step = accepted.study.steps.iter().any(|candidate| {
        matches!(
            &candidate.kind,
            StudyStepKind::Primitive {
                stage_kind: StudyPrimitiveStageKind::Relax
            }
        )
    });

    let metadata_artifact_path = step
        .problem
        .problem_meta
        .runtime_metadata
        .get("equilibrium_artifact_path")
        .or_else(|| {
            step.problem
                .problem_meta
                .runtime_metadata
                .get("precertified_equilibrium_path")
        });
    let explicit_metadata_path = match metadata_artifact_path {
        Some(value) => Some(
            value
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .context("modal runtime_metadata equilibrium_artifact_path must be a non-empty string")?
                .to_owned(),
        ),
        None => None,
    };

    match (&declared_eigen.equilibrium, explicit_metadata_path) {
        (EquilibriumSourceIR::Artifact { path }, Some(meta_path)) if path != &meta_path => {
            bail!(
                "conflicting EquilibriumSourceIR::Artifact path `{path}` and runtime_metadata equilibrium_artifact_path `{meta_path}`"
            );
        }
        (EquilibriumSourceIR::Artifact { path }, _) => {
            resolve_session_workspace_route(store, accepted, session_id, path)
        }
        (_, Some(meta_path)) => {
            resolve_session_workspace_route(store, accepted, session_id, &meta_path)
        }
        (EquilibriumSourceIR::Provided, None) => {
            bail!(
                "uncertified_provided_equilibrium: standalone accepted FEM modal solve rejects bare Provided m0 without a pinned or uploaded certified equilibrium handoff"
            );
        }
        (EquilibriumSourceIR::RelaxedInitialState, None) if !has_in_run_relax_step => {
            discover_single_canonical_session_upload(store, session_id)?.ok_or_else(|| {
                anyhow::anyhow!(
                    "accepted FEM modal solve requires exactly one explicit Relax handoff input or an uploaded certified equilibrium bundle in the active session workspace"
                )
            })
        }
        (EquilibriumSourceIR::RelaxedInitialState, None) => {
            bail!("accepted FEM modal solve requires exactly one explicit Relax handoff input");
        }
    }
}

fn validate_safe_relative_session_path(raw_rel: &str) -> Result<String> {
    let trimmed = raw_rel.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains('\\') {
        bail!("uploaded session equilibrium path `{raw_rel}` must be a clean POSIX relative path");
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        bail!("expected relative session workspace path, got `{raw_rel}`");
    }
    let mut normalized = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(seg) => {
                let seg_str = seg
                    .to_str()
                    .context("session workspace path must be valid UTF-8")?;
                if seg_str.is_empty()
                    || seg_str == "."
                    || seg_str == ".."
                    || seg_str == INTERNAL_SESSION_META_DIR
                {
                    bail!(
                        "uploaded session equilibrium path `{raw_rel}` cannot traverse `{seg_str}`"
                    );
                }
                normalized.push(seg_str);
            }
            _ => bail!("uploaded session equilibrium path `{raw_rel}` contains forbidden components"),
        }
    }
    if normalized.is_empty() {
        bail!("uploaded session equilibrium path cannot be empty");
    }
    Ok(normalized.join("/"))
}

fn ensure_no_symlinks_under_session_dir(session_dir: &Path, relative_path: &str) -> Result<()> {
    let root_meta = std::fs::symlink_metadata(session_dir).with_context(|| {
        format!(
            "inspect session workspace directory `{}`",
            session_dir.display()
        )
    })?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        bail!(
            "session workspace root `{}` is not a real directory",
            session_dir.display()
        );
    }
    let mut cursor = session_dir.to_path_buf();
    for segment in relative_path.split('/') {
        cursor.push(segment);
        let meta = std::fs::symlink_metadata(&cursor).with_context(|| {
            format!(
                "uploaded session equilibrium artifact `{relative_path}` is missing under `{}`",
                session_dir.display()
            )
        })?;
        if meta.file_type().is_symlink() {
            bail!(
                "refusing symlink in uploaded session equilibrium path `{}`",
                cursor.display()
            );
        }
    }
    Ok(())
}

fn candidate_session_dirs_for_store(store: &SessionStore, session_id: &str) -> Vec<PathBuf> {
    let expected_key = modal_session_folder_key(session_id);
    let mut roots = Vec::new();
    if let Some(explicit_root) = std::env::var_os("FULLMAG_SESSION_FILES_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        roots.push(explicit_root.join(&expected_key));
    }
    if let Some(data_root) = std::env::var_os("FULLMAG_DATA_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        roots.push(data_root.join(".fullmag-sessions").join(&expected_key));
        roots.push(data_root.join("sessions").join(&expected_key));
    }
    for ancestor in store.root().ancestors().skip(1).take(5) {
        roots.push(ancestor.join(".fullmag-sessions").join(&expected_key));
        roots.push(ancestor.join("sessions").join(&expected_key));
    }
    let mut deduped = Vec::new();
    for candidate in roots {
        if !deduped.contains(&candidate) {
            deduped.push(candidate);
        }
    }
    deduped
}

fn split_confined_session_absolute_path(
    raw_path: &Path,
    expected_session_folder: &str,
) -> Result<(PathBuf, String)> {
    let configured_session_root = std::env::var_os("FULLMAG_SESSION_FILES_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let components: Vec<Component<'_>> = raw_path.components().collect();
    for (idx, comp) in components.iter().enumerate() {
        let Component::Normal(name) = comp else {
            continue;
        };
        if name.to_str() != Some(expected_session_folder) {
            continue;
        }
        let session_dir: PathBuf = components[..=idx].iter().collect();
        let parent_ok = session_dir
            .parent()
            .and_then(|parent| {
                if configured_session_root
                    .as_deref()
                    .is_some_and(|cfg| cfg == parent)
                {
                    return Some(true);
                }
                parent
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| matches!(n, "sessions" | ".fullmag-sessions"))
            })
            .unwrap_or(false);
        if !parent_ok {
            continue;
        }
        let tail_components = &components[idx + 1..];
        if tail_components.is_empty() {
            bail!("uploaded session equilibrium path must name a file inside the session directory");
        }
        let mut tail_segments = Vec::with_capacity(tail_components.len());
        for tail in tail_components {
            match tail {
                Component::Normal(seg) => {
                    let seg_str = seg
                        .to_str()
                        .context("uploaded session path must be valid UTF-8")?;
                    tail_segments.push(seg_str);
                }
                _ => {
                    bail!(
                        "uploaded session equilibrium path `{}` contains forbidden traversal components",
                        raw_path.display()
                    );
                }
            }
        }
        let rel = validate_safe_relative_session_path(&tail_segments.join("/"))?;
        return Ok((session_dir, rel));
    }
    bail!(
        "equilibrium artifact path `{}` is outside the isolated session workspace `{expected_session_folder}`",
        raw_path.display()
    )
}

fn resolve_session_workspace_route(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    session_id: &str,
    raw_path: &str,
) -> Result<ModalEquilibriumRoute> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        bail!("equilibrium artifact path cannot be empty");
    }
    // Check if pinned in immutable_assets first (CAS-backed immutable submission).
    if !Path::new(trimmed).is_absolute() && !trimmed.contains('\\') {
        let clean_rel = validate_safe_relative_session_path(trimmed)?;
        if let Some(asset) = accepted
            .run
            .specification
            .immutable_assets
            .iter()
            .find(|asset| asset.asset_id == clean_rel)
        {
            return Ok(ModalEquilibriumRoute::UploadedSessionWorkspace {
                session_dir: None,
                relative_path: clean_rel,
                pinned_cas_sha256: Some(asset.content_sha256.clone()),
            });
        }
    }

    let expected_folder = modal_session_folder_key(session_id);
    let as_path = Path::new(trimmed);
    if as_path.is_absolute() {
        let (session_dir, relative_path) =
            split_confined_session_absolute_path(as_path, &expected_folder)?;
        ensure_no_symlinks_under_session_dir(&session_dir, &relative_path)?;
        return Ok(ModalEquilibriumRoute::UploadedSessionWorkspace {
            session_dir: Some(session_dir),
            relative_path,
            pinned_cas_sha256: None,
        });
    }

    let relative_path = validate_safe_relative_session_path(trimmed)?;
    let mut matches = Vec::new();
    for candidate_dir in candidate_session_dirs_for_store(store, session_id) {
        if candidate_dir.join(&relative_path).exists() {
            ensure_no_symlinks_under_session_dir(&candidate_dir, &relative_path)?;
            matches.push(candidate_dir);
        }
    }
    match matches.len() {
        1 => Ok(ModalEquilibriumRoute::UploadedSessionWorkspace {
            session_dir: Some(matches.remove(0)),
            relative_path,
            pinned_cas_sha256: None,
        }),
        0 => bail!(
            "uploaded session equilibrium artifact `{relative_path}` was not found in isolated session workspace `{expected_folder}`"
        ),
        _ => bail!(
            "uploaded session equilibrium artifact `{relative_path}` matched multiple candidate session roots; refusing ambiguous hydration"
        ),
    }
}

fn discover_single_canonical_session_upload(
    store: &SessionStore,
    session_id: &str,
) -> Result<Option<ModalEquilibriumRoute>> {
    let mut found = Vec::new();
    for candidate_dir in candidate_session_dirs_for_store(store, session_id) {
        let Ok(meta) = std::fs::symlink_metadata(&candidate_dir) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        // If both `equilibrium_artifact.v8.json`/`v7.json` and `relax_handoff.fmrhl` or
        // `equilibrium_certificate.v1.json` exist as part of one coherent bundle, prefer the
        // top-level certificate envelope (`equilibrium_certificate.v1.json` > `relax_handoff.fmrhl` > `equilibrium_artifact.v8/v7.json`),
        // while rejecting conflicting duplicate top-level candidates across distinct directories.
        let mut dir_choice = None;
        for &name in CANONICAL_SESSION_UPLOAD_FILENAMES {
            if candidate_dir.join(name).exists() {
                ensure_no_symlinks_under_session_dir(&candidate_dir, name)?;
                dir_choice = Some(name.to_owned());
                break;
            }
        }
        if let Some(rel) = dir_choice {
            found.push((candidate_dir, rel));
        }
    }
    match found.len() {
        0 => Ok(None),
        1 => {
            let (session_dir, relative_path) = found.remove(0);
            Ok(Some(ModalEquilibriumRoute::UploadedSessionWorkspace {
                session_dir: Some(session_dir),
                relative_path,
                pinned_cas_sha256: None,
            }))
        }
        _ => bail!("multiple candidate session directories contain equilibrium handoff files; refusing ambiguous hydration"),
    }
}

fn check_precertified_handoff_completion(
    completion: &StageCompletionIR,
    policy: ModalEquilibriumAcceptancePolicy,
) -> Result<()> {
    if policy == ModalEquilibriumAcceptancePolicy::Force {
        if completion.status != "completed" {
            bail!(
                "forced modal equilibrium acceptance still requires a completed Relax stage, got status `{}`",
                completion.status
            );
        }
        if completion.reason.is_none() {
            bail!("forced modal equilibrium acceptance requires an explicit StageStopReason");
        }
        return Ok(());
    }
    if completion.status == "completed" && !completion.converged {
        match (completion.reason, completion.metric) {
            (Some(reason @ StageStopReason::MaxSteps), Some(StageMetricKind::Steps))
            | (
                Some(reason @ (StageStopReason::MaxPseudotime | StageStopReason::MaxPhysicalTime)),
                Some(StageMetricKind::RelaxationTimeS),
            )
            | (
                Some(
                    reason @ (StageStopReason::MaxSteps
                    | StageStopReason::MaxPseudotime
                    | StageStopReason::MaxPhysicalTime),
                ),
                _,
            ) => {
                return Err(PrecertifiedRelaxHandoffBudgetExhausted(reason).into());
            }
            (Some(reason), _) => {
                bail!(
                    "relax_stage_handoff_completion_not_accepted: Relax stopped with {:?} without convergence",
                    reason
                );
            }
            (None, _) => {
                bail!(
                    "relax_stage_handoff_completion_not_accepted: Relax completed without convergence or StageStopReason"
                );
            }
        }
    }
    if completion.status != "completed" || !completion.converged {
        bail!(
            "relax_stage_handoff_completion_not_accepted: Relax status `{}` (converged={}) cannot supply a strict modal equilibrium",
            completion.status,
            completion.converged
        );
    }
    Ok(())
}

fn decode_unambiguous_json<T: DeserializeOwned>(bytes: &[u8], label: &str) -> Result<T> {
    serde_json::from_slice::<UnambiguousJson>(bytes)
        .with_context(|| format!("{label} is not unambiguous JSON (duplicate keys or syntax error)"))?;
    serde_json::from_slice(bytes).with_context(|| format!("decode {label}"))
}

fn decode_canonical_json_exact<T: DeserializeOwned + Serialize>(
    bytes: &[u8],
    label: &str,
) -> Result<T> {
    let value: T = decode_unambiguous_json(bytes, label)?;
    let encoded = serde_json::to_vec(&value).with_context(|| format!("re-encode {label}"))?;
    if encoded != bytes {
        bail!("{label} bytes are not the canonical serialization of their typed value");
    }
    Ok(value)
}

fn read_bounded_session_companion(
    session_dir: &Path,
    base_rel_dir: &str,
    member_rel: &str,
    used_bytes: &mut usize,
    maximum: usize,
) -> Result<Vec<u8>> {
    let joined = if base_rel_dir.is_empty() {
        validate_safe_relative_session_path(member_rel)?
    } else {
        validate_safe_relative_session_path(&format!("{base_rel_dir}/{member_rel}"))?
    };
    ensure_no_symlinks_under_session_dir(session_dir, &joined)?;
    let remaining = maximum
        .checked_sub(*used_bytes)
        .context("pre-certified equilibrium bundle exceeds aggregate byte budget")?;
    if remaining == 0 {
        bail!("pre-certified equilibrium bundle has no remaining byte budget");
    }
    let bytes =
        fullmag_session::repository_path::read_bounded_regular_file(session_dir, &joined, remaining)
            .with_context(|| format!("read uploaded session equilibrium member `{joined}`"))?;
    *used_bytes = used_bytes
        .checked_add(bytes.len())
        .context("pre-certified equilibrium byte counter overflow")?;
    Ok(bytes)
}

fn infer_producer_execution_from_relax_plan(
    source_plan: &ExecutionPlanIR,
    resource_id: &str,
    lane_evidence_json: Option<&[u8]>,
) -> Result<ModalExecutionLaneProvenance> {
    if source_plan.common.resolved_backend != BackendTarget::Fem
        || !matches!(
            source_plan.common.requested_backend,
            BackendTarget::Fem | BackendTarget::Auto
        )
        || source_plan.common.execution_mode != ExecutionMode::Strict
    {
        bail!("producer Relax plan must resolve to strict FEM");
    }
    let BackendPlanIR::Fem(source_fem) = &source_plan.backend_plan else {
        bail!("producer Relax plan is not a time-domain FEM plan");
    };
    if source_fem.relaxation.is_none() || source_fem.fe_order != 1 {
        bail!("producer Relax plan must be an H1/P1 FEM relaxation stage");
    }
    let lane_engine = if let Some(bytes) = lane_evidence_json {
        let val: Value = decode_unambiguous_json(bytes, "static PBC lane attestation")?;
        val.get("execution_engine")
            .and_then(Value::as_str)
            .map(str::to_owned)
    } else {
        None
    };
    let gpu_sel = source_plan.provenance.gpu_selection.as_ref();
    let explicitly_requested_gpu = gpu_sel.is_some_and(|sel| {
        !matches!(sel.requested_selector, GpuSelectorIR::AnyCompatible)
            || !sel.requested_device_uuids.is_empty()
            || sel.requested_device_index.is_some()
    }) || source_plan
        .provenance
        .notes
        .iter()
        .any(|note| note.contains("requested_device=gpu"));
    let explicitly_requested_auto = source_plan.common.requested_backend == BackendTarget::Auto
        || source_plan
            .provenance
            .notes
            .iter()
            .any(|note| note.contains("requested_device=auto"))
        || (gpu_sel.is_some_and(|sel| {
            matches!(sel.requested_selector, GpuSelectorIR::AnyCompatible)
                && sel.requested_device_uuids.is_empty()
                && sel.requested_device_index.is_none()
        }));

    let resolved_device = if let Some(ref engine) = lane_engine {
        match engine.as_str() {
            "fem_cpu_native" => "cpu",
            "fem_native_gpu" => "gpu",
            other => bail!("unsupported producer static PBC execution_engine `{other}`"),
        }
    } else if gpu_sel.is_some_and(|sel| sel.resolved_gpu_uuid.is_some())
        || resource_id.starts_with("gpu")
    {
        "gpu"
    } else {
        "cpu"
    };

    let requested_device = if explicitly_requested_gpu {
        "gpu"
    } else if explicitly_requested_auto {
        "auto"
    } else {
        resolved_device
    };

    let engine = match resolved_device {
        "cpu" => "fem_cpu_native",
        "gpu" => "fem_native_gpu",
        _ => unreachable!(),
    };
    let provenance = ModalExecutionLaneProvenance {
        requested_execution: ExecutionIntentDescriptor {
            backend: source_plan.common.requested_backend.as_str().to_owned(),
            device: requested_device.to_owned(),
            precision: "double".into(),
            mode: "strict".into(),
        },
        resolved_execution: ResolvedExecutionDescriptor {
            backend: "fem".into(),
            device: resolved_device.to_owned(),
            precision: "double".into(),
            mode: "strict".into(),
            engine: engine.into(),
        },
    };
    provenance.validate("producer Relax")?;
    Ok(provenance)
}

fn verify_equilibrium_artifact_json_and_digest(
    artifact: &Value,
    target_eigen: &FemEigenPlanIR,
    expected_m0: &[[f64; 3]],
    policy: ModalEquilibriumAcceptancePolicy,
) -> Result<(String, String, Option<ModalExecutionLaneProvenance>)> {
    let obj = artifact
        .as_object()
        .context("equilibrium_artifact payload must be a JSON object; raw m0 arrays are rejected")?;
    let schema = obj
        .get("schema_version")
        .and_then(Value::as_str)
        .context("equilibrium_artifact is missing schema_version")?;
    if !matches!(schema, "equilibrium_artifact.v7" | "equilibrium_artifact.v8") {
        bail!("unsupported equilibrium_artifact schema_version `{schema}`");
    }
    let declared_sha = obj
        .get("content_sha256")
        .and_then(Value::as_str)
        .context("equilibrium_artifact is missing content_sha256")?;
    let declared_id = obj
        .get("equilibrium_id")
        .and_then(Value::as_str)
        .context("equilibrium_artifact is missing equilibrium_id")?;
    let mut preimage = artifact.clone();
    let preimage_obj = preimage.as_object_mut().expect("validated object");
    preimage_obj.remove("content_sha256");
    preimage_obj.remove("equilibrium_id");
    preimage_obj.remove("producer_execution");
    let recomputed_sha = canonical_json_prefixed_sha256(schema, &preimage)?;
    let expected_id = format!(
        "{schema}:{}",
        recomputed_sha
            .strip_prefix("sha256:")
            .unwrap_or(&recomputed_sha)
    );
    if declared_sha != recomputed_sha || declared_id != expected_id {
        bail!(
            "equilibrium_artifact_sha256_mismatch: declared `{declared_sha}` (`{declared_id}`), recomputed `{recomputed_sha}` (`{expected_id}`)"
        );
    }

    let accepted_flag = obj.get("accepted_for_linearization").and_then(Value::as_bool);
    if policy == ModalEquilibriumAcceptancePolicy::Certified && accepted_flag != Some(true) {
        bail!("equilibrium_artifact is not accepted_for_linearization in strict certified mode");
    }

    let acceptance = obj
        .get("acceptance_certificate")
        .and_then(Value::as_object)
        .context("equilibrium_artifact is missing acceptance_certificate")?;
    let status = acceptance
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let converged = acceptance
        .get("converged")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let stop_reason: Option<StageStopReason> = acceptance
        .get("stop_reason")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .context("decode equilibrium_artifact acceptance_certificate.stop_reason")?;
    let metric_kind: Option<StageMetricKind> = acceptance
        .get("metric_kind")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .context("decode equilibrium_artifact acceptance_certificate.metric_kind")?;
    let completion = StageCompletionIR {
        status,
        converged,
        reason: stop_reason,
        metric: metric_kind,
        metric_name: acceptance
            .get("metric_kind")
            .and_then(Value::as_str)
            .map(str::to_owned),
        metric_value: acceptance.get("metric_value").and_then(Value::as_f64),
        threshold: acceptance.get("threshold").and_then(Value::as_f64),
    };
    check_precertified_handoff_completion(&completion, policy)?;

    let mesh_sig = obj
        .get("mesh_signature")
        .and_then(Value::as_str)
        .context("equilibrium_artifact is missing mesh_signature")?;
    let expected_mesh_sig = target_eigen.mesh.topology_fingerprint_v6();
    if mesh_sig != expected_mesh_sig {
        bail!(
            "equilibrium_mesh_hash_mismatch: equilibrium_artifact mesh_signature `{mesh_sig}` != target `{expected_mesh_sig}`"
        );
    }

    let artifact_m0: Vec<[f64; 3]> = serde_json::from_value(
        obj.get("m0")
            .cloned()
            .context("equilibrium_artifact is missing m0")?,
    )
    .context("decode equilibrium_artifact m0")?;
    if artifact_m0.as_slice() != expected_m0 {
        bail!("equilibrium_m0_mismatch: equilibrium_artifact m0 differs from certified Relax m0");
    }

    let embedded_exec = obj
        .get("producer_execution")
        .cloned()
        .map(serde_json::from_value::<ModalExecutionLaneProvenance>)
        .transpose()
        .context("decode equilibrium_artifact producer_execution")?;
    if let Some(ref exec) = embedded_exec {
        exec.validate("equilibrium_artifact producer")?;
    }

    Ok((recomputed_sha, expected_id, embedded_exec))
}

fn verify_linearization_state_json_and_digest(
    state: &Value,
    expected_equilibrium_sha: &str,
    expected_equilibrium_id: &str,
    target_eigen: &FemEigenPlanIR,
) -> Result<String> {
    let obj = state
        .as_object()
        .context("linearization_state payload must be a JSON object")?;
    let schema = obj
        .get("schema_version")
        .and_then(Value::as_str)
        .context("linearization_state is missing schema_version")?;
    let expected_state_schema = if expected_equilibrium_id.starts_with("equilibrium_artifact.v8:") {
        "LinearizationState.v7"
    } else {
        "LinearizationState.v6"
    };
    if schema != expected_state_schema {
        bail!(
            "linearization_state schema `{schema}` does not match `{expected_state_schema}`"
        );
    }
    let declared_sha = obj
        .get("content_sha256")
        .and_then(Value::as_str)
        .context("linearization_state is missing content_sha256")?;
    let declared_id = obj
        .get("linearization_state_id")
        .and_then(Value::as_str)
        .context("linearization_state is missing linearization_state_id")?;
    let mut preimage = state.clone();
    let preimage_obj = preimage.as_object_mut().expect("validated object");
    preimage_obj.remove("content_sha256");
    preimage_obj.remove("linearization_state_id");
    let recomputed_sha = canonical_json_prefixed_sha256(schema, &preimage)?;
    let expected_id = format!(
        "{schema}:{}",
        recomputed_sha
            .strip_prefix("sha256:")
            .unwrap_or(&recomputed_sha)
    );
    if declared_sha != recomputed_sha || declared_id != expected_id {
        bail!(
            "linearization_state_sha256_mismatch: declared `{declared_sha}` (`{declared_id}`), recomputed `{recomputed_sha}` (`{expected_id}`)"
        );
    }
    if obj.get("source_equilibrium_artifact").and_then(Value::as_str)
        != Some(expected_equilibrium_sha)
        || obj.get("source_equilibrium_id").and_then(Value::as_str) != Some(expected_equilibrium_id)
    {
        bail!(
            "linearization_state_source_binding_mismatch: linearization_state does not bind exact equilibrium_artifact_sha256"
        );
    }
    if obj
        .get("accepted_for_frequency_operator")
        .and_then(Value::as_bool)
        != Some(true)
    {
        bail!("linearization_state is not accepted_for_frequency_operator");
    }
    let mesh_sig = obj
        .get("mesh_signature")
        .and_then(Value::as_str)
        .context("linearization_state is missing mesh_signature")?;
    let expected_mesh_sig = target_eigen.mesh.topology_fingerprint_v6();
    if mesh_sig != expected_mesh_sig {
        bail!(
            "linearization_state_mesh_hash_mismatch: `{mesh_sig}` != target `{expected_mesh_sig}`"
        );
    }
    Ok(recomputed_sha)
}

fn verify_optional_domain_mesh_cache_files(
    session_dir: &Path,
    base_rel_dir: &str,
    target_eigen: &FemEigenPlanIR,
    used_bytes: &mut usize,
    maximum: usize,
) -> Result<()> {
    let manifest_rel = if base_rel_dir.is_empty() {
        "manifest.json".to_owned()
    } else {
        format!("{base_rel_dir}/manifest.json")
    };
    if !session_dir.join(&manifest_rel).exists() {
        return Ok(());
    }
    let manifest_bytes =
        read_bounded_session_companion(session_dir, base_rel_dir, "manifest.json", used_bytes, maximum)?;
    let manifest: Value = decode_unambiguous_json(&manifest_bytes, "equilibrium cache manifest.json")?;
    if manifest.get("schema_version").and_then(Value::as_str)
        != Some("fem_periodic_antidot_equilibrium_cache.v2")
    {
        return Ok(());
    }
    let expected_cache_sha = manifest
        .get("cache_identity_sha256")
        .and_then(Value::as_str)
        .context("equilibrium cache manifest missing cache_identity_sha256")?;
    let mut cache_preimage = manifest.clone();
    cache_preimage
        .as_object_mut()
        .context("equilibrium cache manifest must be an object")?
        .remove("cache_identity_sha256");
    let actual_cache_sha = namespaced_canonical_json_sha256(
        "fem_periodic_antidot_equilibrium_cache_identity.v1",
        &cache_preimage,
    );
    if actual_cache_sha != expected_cache_sha {
        bail!("equilibrium cache manifest failed its canonical cache_identity_sha256 check");
    }
    let identity = manifest
        .get("identity")
        .and_then(Value::as_object)
        .context("equilibrium cache manifest missing identity")?;
    let domain_mesh_bytes = read_bounded_session_companion(
        session_dir,
        base_rel_dir,
        "domain_mesh.json",
        used_bytes,
        maximum,
    )?;
    let domain_mesh: Value = decode_unambiguous_json(&domain_mesh_bytes, "domain_mesh.json")?;
    let expected_mesh_content = identity
        .get("mesh_content_sha256")
        .and_then(Value::as_str)
        .context("equilibrium cache identity missing mesh_content_sha256")?;
    let actual_mesh_content =
        namespaced_canonical_json_sha256("fem_periodic_antidot_domain_mesh.v1", &domain_mesh);
    if actual_mesh_content != expected_mesh_content {
        bail!("mesh_content_sha256 mismatch in domain_mesh.json");
    }
    let expected_node_indexing = identity
        .get("node_indexing_sha256")
        .and_then(Value::as_str)
        .context("equilibrium cache identity missing node_indexing_sha256")?;
    let actual_node_indexing = namespaced_canonical_json_sha256(
        "fem_periodic_antidot_mesh_indexing.v1",
        &serde_json::json!({
            "nodes": domain_mesh.get("nodes"),
            "cells": domain_mesh.get("cells"),
        }),
    );
    if actual_node_indexing != expected_node_indexing {
        bail!("node_indexing_sha256 mismatch in domain_mesh.json");
    }
    let parsed_mesh: fullmag_ir::MeshIR =
        serde_json::from_value(domain_mesh).context("decode domain_mesh.json as MeshIR")?;
    if parsed_mesh.topology_fingerprint_v6() != target_eigen.mesh.topology_fingerprint_v6() {
        bail!("domain_mesh.json topology fingerprint differs from target FemEigenPlanIR mesh");
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn build_verified_handoff_from_members(
    source_run_id: &str,
    source_stage_id: &str,
    source_stage_kind: &str,
    source_fem: &FemPlanIR,
    completion: &StageCompletionIR,
    m0: Vec<[f64; 3]>,
    accepted_fields_json: Vec<u8>,
    certified_fields_json: Vec<u8>,
    linearization_certificate_json: Vec<u8>,
    producer_provenance_json: Vec<u8>,
    lane_evidence_json: Option<&[u8]>,
    producer_execution: &ModalExecutionLaneProvenance,
    target_plan: &ExecutionPlanIR,
    policy: ModalEquilibriumAcceptancePolicy,
) -> Result<(
    ExecutionPlanIR,
    AcceptedFemRelaxStageHandoff,
    HydratedEquilibriumCertificateDigests,
)> {
    producer_execution.validate("producer Relax")?;
    if source_fem.fe_order != 1 {
        bail!("pre-certified FEM Relax source requires H1/P1 (fe_order == 1)");
    }
    fullmag_runner::validate_fem_relaxation_producer_source_scope(source_fem)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("validate passive FEM Relax producer scope")?;
    check_precertified_handoff_completion(completion, policy)?;

    let accepted_fields: CertifiedFemEquilibriumFields =
        decode_unambiguous_json(&accepted_fields_json, "accepted FEM equilibrium fields")?;
    let certified_fields: CertifiedFemEquilibriumFields =
        decode_unambiguous_json(&certified_fields_json, "certified FEM equilibrium fields")?;
    let linearization_certificate: RecomputedFemLinearizationCertificateV1 =
        decode_unambiguous_json(
            &linearization_certificate_json,
            "recomputed FEM linearization certificate",
        )?;
    let producer_provenance: FemRelaxationProducerProvenance =
        decode_unambiguous_json(&producer_provenance_json, "FEM Relax producer provenance")?;

    let source_mesh = FemMeshPayload::from(source_fem);
    let BackendPlanIR::FemEigen(target_eigen) = &target_plan.backend_plan else {
        bail!("pre-certified equilibrium target must be a FEM eigen plan");
    };
    let target_mesh = FemMeshPayload::from(target_eigen);

    // Explicit fail-closed mesh content & node-indexing SHA-256 verification
    // BEFORE constructing the handoff so bare node-count matches are rejected
    // with an explicit cryptographic digest error.
    let source_mesh_content_sha256 = compute_modal_mesh_content_sha256(&source_mesh);
    let target_mesh_content_sha256 = compute_modal_mesh_content_sha256(&target_mesh);
    if source_mesh_content_sha256 != target_mesh_content_sha256 {
        bail!(
            "mesh_content_sha256 mismatch: producer mesh `{source_mesh_content_sha256}` != consumer modal mesh `{target_mesh_content_sha256}`"
        );
    }
    let source_node_indexing_sha256 = compute_modal_node_indexing_sha256(&source_mesh)?;
    let target_node_indexing_sha256 = compute_modal_node_indexing_sha256(&target_mesh)?;
    if source_node_indexing_sha256 != target_node_indexing_sha256 {
        bail!(
            "node_indexing_sha256 mismatch: producer indexing `{source_node_indexing_sha256}` != consumer modal indexing `{target_node_indexing_sha256}`"
        );
    }
    let source_part_registry_sha256 = compute_modal_part_registry_sha256(&source_mesh)?;
    let target_part_registry_sha256 = compute_modal_part_registry_sha256(&target_mesh)?;
    if source_part_registry_sha256 != target_part_registry_sha256 {
        bail!(
            "part_registry_sha256 mismatch: producer parts `{source_part_registry_sha256}` != consumer modal parts `{target_part_registry_sha256}`"
        );
    }

    let exact_artifacts = AcceptedFemRelaxExactArtifacts {
        accepted_fields_json,
        certified_fields_json,
        recomputed_certificate_json: linearization_certificate_json,
    };
    let certified_fields_sha256 = certified_fields.content_sha256.clone();
    let cert_material_sig = linearization_certificate
        .equilibrium_material_signature
        .clone();
    let cert_physics_sig = linearization_certificate
        .equilibrium_static_physics_signature
        .clone();
    let cert_boundary_sig = linearization_certificate
        .equilibrium_boundary_signature
        .clone();
    let recomputed_cert_sha256 = linearization_certificate.content_sha256.clone();

    let handoff = match policy {
        ModalEquilibriumAcceptancePolicy::Certified => {
            AcceptedFemRelaxStageHandoff::from_completed_relax_verified_with_exact_artifacts_and_provenance(
                source_run_id,
                source_stage_id,
                source_stage_kind,
                true,
                source_fem,
                &source_mesh,
                completion,
                m0.clone(),
                accepted_fields,
                certified_fields,
                linearization_certificate,
                exact_artifacts,
                producer_provenance,
                producer_provenance_json,
            )
        }
        ModalEquilibriumAcceptancePolicy::Force => {
            AcceptedFemRelaxStageHandoff::from_completed_relax_verified_with_exact_artifacts_and_provenance_forced(
                source_run_id,
                source_stage_id,
                source_stage_kind,
                true,
                source_fem,
                &source_mesh,
                completion,
                m0.clone(),
                accepted_fields,
                certified_fields,
                linearization_certificate,
                exact_artifacts,
                producer_provenance,
                producer_provenance_json,
            )
        }
    }
    .map_err(|error| anyhow::anyhow!(error.to_string()))
    .context("verify pre-certified Relax equilibrium artifacts and producer provenance")?;

    let source_is_periodic = !source_fem.mesh.periodic_node_pairs.is_empty();
    match (lane_evidence_json, source_is_periodic) {
        (Some(bytes), true) => {
            if fullmag_runner::accepted_fem_static_pbc_lane(source_fem)
                .map_err(|error| anyhow::anyhow!(error.to_string()))?
                .is_none()
            {
                bail!("periodic pre-certified FEM Relax has no native static PBC lane");
            }
            fullmag_runner::decode_and_validate_fem_static_pbc_lane_attestation_v1(
                bytes,
                source_fem,
                producer_execution.resolved_execution.engine.as_str(),
                "double",
            )
            .map_err(|error| anyhow::anyhow!(error.to_string()))
            .context("revalidate pre-certified periodic static PBC dispatch attestation")?;
        }
        (None, false) => {}
        (Some(_), false) => {
            bail!("nonperiodic pre-certified Relax handoff cannot carry static PBC lane evidence")
        }
        (None, true) => {
            bail!("periodic pre-certified Relax handoff is missing native FemStaticPbcLane evidence")
        }
    }

    let bound_plan =
        fullmag_runner::materialize_accepted_fem_eigen_relax_handoff(target_plan, &handoff, &m0)
            .map_err(|error| anyhow::anyhow!(error.to_string()))
            .context("bind standalone FEM modal plan to verified pre-certified equilibrium")?;
    let BackendPlanIR::FemEigen(bound_eigen) = &bound_plan.backend_plan else {
        unreachable!("materialized modal plan is guaranteed FemEigen");
    };
    let operator_input_signature_sha256 = compute_modal_operator_input_signature_sha256(
        bound_eigen,
        &target_mesh,
        handoff.equilibrium_content_sha256(),
        &certified_fields_sha256,
        &cert_material_sig,
        &cert_physics_sig,
        &cert_boundary_sig,
    )?;
    let default_digests = HydratedEquilibriumCertificateDigests {
        equilibrium_artifact_sha256: certified_fields_sha256,
        linearization_state_sha256: recomputed_cert_sha256,
        operator_input_signature_sha256,
        mesh_content_sha256: target_mesh_content_sha256,
        node_indexing_sha256: target_node_indexing_sha256,
        part_registry_sha256: target_part_registry_sha256,
    };
    default_digests.validate_format()?;
    Ok((bound_plan, handoff, default_digests))
}

fn hydrate_from_fmmrhl01_bytes(
    bytes: &[u8],
    maximum: usize,
    target_plan: &ExecutionPlanIR,
    policy: ModalEquilibriumAcceptancePolicy,
    explicit_producer_execution: Option<ModalExecutionLaneProvenance>,
) -> Result<(
    ExecutionPlanIR,
    AcceptedFemRelaxStageHandoff,
    ModalExecutionLaneProvenance,
    StageCompletionIR,
    Vec<[f64; 3]>,
    HydratedEquilibriumCertificateDigests,
)> {
    let bundle: FemRelaxStageHandoff = decode_fem_relax_stage_handoff(bytes, maximum)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("decode FMMRHL01 pre-certified FEM Relax stage handoff")?;
    bundle
        .validate()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if bundle.source_stage_kind != RELAX_SOURCE_STAGE_KIND {
        bail!(
            "pre-certified FEM Relax handoff must originate from `relaxation`, got `{}`",
            bundle.source_stage_kind
        );
    }
    let source_plan: ExecutionPlanIR = decode_canonical_json_exact(
        &bundle.prepared_execution_plan_json,
        "prepared Relax execution plan",
    )?;
    let BackendPlanIR::Fem(source_fem) = &source_plan.backend_plan else {
        bail!("pre-certified Relax handoff plan is not a FEM plan");
    };
    let inferred_exec = infer_producer_execution_from_relax_plan(
        &source_plan,
        &bundle.producer.resource_id,
        bundle.lane_evidence_json.as_deref(),
    )?;
    let producer_execution = if let Some(explicit) = explicit_producer_execution {
        explicit.validate("certificate producer_execution")?;
        if explicit.resolved_execution.device != inferred_exec.resolved_execution.device
            || explicit.resolved_execution.engine != inferred_exec.resolved_execution.engine
        {
            bail!(
                "certificate producer_execution resolved device/engine (`{}`/`{}`) conflicts with FMMRHL01 Relax plan (`{}`/`{}`)",
                explicit.resolved_execution.device,
                explicit.resolved_execution.engine,
                inferred_exec.resolved_execution.device,
                inferred_exec.resolved_execution.engine
            );
        }
        explicit
    } else {
        inferred_exec
    };
    let completion: StageCompletionIR =
        decode_canonical_json_exact(&bundle.relax_completion_json, "Relax completion")?;
    let m0: Vec<[f64; 3]> =
        decode_canonical_json_exact(&bundle.equilibrium_m0_json, "equilibrium M0")?;
    let (bound_plan, handoff, digests) = build_verified_handoff_from_members(
        bundle.source_run_id.as_str(),
        bundle.source_stage_id.as_str(),
        bundle.source_stage_kind.as_str(),
        source_fem,
        &completion,
        m0.clone(),
        bundle.accepted_fields_json,
        bundle.certified_fields_json,
        bundle.linearization_certificate_json,
        bundle.producer_provenance_json,
        bundle.lane_evidence_json.as_deref(),
        &producer_execution,
        target_plan,
        policy,
    )?;
    Ok((
        bound_plan,
        handoff,
        producer_execution,
        completion,
        m0,
        digests,
    ))
}

#[allow(clippy::too_many_arguments)]
fn hydrate_precertified_modal_equilibrium(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    step: &AcceptedWorkerStep,
    target_plan: &ExecutionPlanIR,
    route: ModalEquilibriumRoute,
    policy: ModalEquilibriumAcceptancePolicy,
    consumer_execution: ModalExecutionLaneProvenance,
) -> Result<(
    ExecutionPlanIR,
    AcceptedFemRelaxStageHandoff,
    HydratedEquilibriumProvenance,
)> {
    let maximum = usize::try_from(step.claim.lease.budget.storage_bytes)
        .unwrap_or(usize::MAX)
        .min(usize::try_from(step.claim.lease.budget.memory_bytes / 8).unwrap_or(usize::MAX))
        .min(FEM_RELAX_STAGE_HANDOFF_MAX_BYTES);
    if maximum == 0 {
        bail!("accepted FEM modal task has no byte budget for pre-certified equilibrium hydration");
    }

    let (source_kind, payload_bytes, companion_ctx): (&str, Vec<u8>, Option<(PathBuf, String)>) =
        match route {
            ModalEquilibriumRoute::InRunStepOutput => {
                unreachable!("in-run StepOutput is handled by accepted_relax_equilibrium")
            }
            ModalEquilibriumRoute::PinnedCasArtifact {
                port_id,
                artifact_id,
                content_sha256,
            } => {
                let (cas_hex, expected_prefixed) = normalize_cas_digest_key(&content_sha256)?;
                if let Some(resolved) = step.resolved_input.inputs.get(&port_id) {
                    let (_, resolved_prefixed) =
                        normalize_cas_digest_key(&resolved.content_sha256)?;
                    if resolved_prefixed != expected_prefixed {
                        bail!("pinned modal equilibrium input `{port_id}` content_sha256 differs from resolved binding");
                    }
                    if let Some(ref art) = resolved.study_artifact {
                        let (_, obj_prefixed) = normalize_cas_digest_key(&art.object_ref)?;
                        if art.artifact_id != artifact_id
                            || obj_prefixed != expected_prefixed
                            || art.data_kind != "artifact"
                            || !matches!(
                                (art.codec_id.as_str(), art.codec_version.as_str()),
                                (
                                    FEM_RELAX_STAGE_HANDOFF_CODEC_ID,
                                    FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION
                                ) | (
                                    FEM_EQUILIBRIUM_CERTIFICATE_CODEC_ID,
                                    FEM_EQUILIBRIUM_CERTIFICATE_CODEC_VERSION
                                )
                            )
                        {
                            bail!(
                                "pinned modal equilibrium artifact `{port_id}` has incompatible codec or identity"
                            );
                        }
                    }
                }
                for dep in &accepted.run.specification.dependencies {
                    if let RunDependency::PinnedArtifact {
                        artifact_id: dep_id,
                        content_sha256: dep_sha,
                    } = dep
                    {
                        if dep_id == &artifact_id {
                            let (_, dep_prefixed) = normalize_cas_digest_key(dep_sha)?;
                            if dep_prefixed != expected_prefixed {
                                bail!("RunSpecification pinned dependency `{artifact_id}` digest conflicts with step port");
                            }
                        }
                    }
                }
                let bytes = store
                    .cas()
                    .get_bounded(&cas_hex, maximum as u64)
                    .or_else(|_| store.cas().get_bounded(&expected_prefixed, maximum as u64))?
                    .with_context(|| {
                        format!("pinned modal equilibrium CAS object `{content_sha256}` is missing")
                    })?;
                if prefixed_sha256_bytes(&bytes) != expected_prefixed
                    && study_artifact_content_sha256(&bytes) != cas_hex
                {
                    bail!("pinned modal equilibrium CAS bytes failed SHA-256 verification");
                }
                ("pinned_cas_artifact", bytes, None)
            }
            ModalEquilibriumRoute::UploadedSessionWorkspace {
                session_dir,
                relative_path,
                pinned_cas_sha256,
            } => {
                if let Some(cas_sha) = pinned_cas_sha256 {
                    let (cas_hex, expected_prefixed) = normalize_cas_digest_key(&cas_sha)?;
                    let bytes = store
                        .cas()
                        .get_bounded(&cas_hex, maximum as u64)
                        .or_else(|_| store.cas().get_bounded(&expected_prefixed, maximum as u64))?
                        .with_context(|| {
                            format!(
                                "immutable session equilibrium asset `{relative_path}` missing from CAS"
                            )
                        })?;
                    if prefixed_sha256_bytes(&bytes) != expected_prefixed {
                        bail!(
                            "immutable session equilibrium asset `{relative_path}` failed SHA-256 verification"
                        );
                    }
                    ("uploaded_session_workspace", bytes, None)
                } else {
                    let dir = session_dir.context("missing resolved session workspace directory")?;
                    ensure_no_symlinks_under_session_dir(&dir, &relative_path)?;
                    let bytes = fullmag_session::repository_path::read_bounded_regular_file(
                        &dir,
                        &relative_path,
                        maximum,
                    )
                    .with_context(|| {
                        format!(
                            "read uploaded session equilibrium artifact `{relative_path}`"
                        )
                    })?;
                    let parent_rel = Path::new(&relative_path)
                        .parent()
                        .and_then(|p| p.to_str())
                        .unwrap_or("")
                        .to_owned();
                    ("uploaded_session_workspace", bytes, Some((dir, parent_rel)))
                }
            }
        };

    let BackendPlanIR::FemEigen(target_eigen) = &target_plan.backend_plan else {
        bail!("accepted FEM modal target must be a FEM eigen plan");
    };
    let mut used_bytes = payload_bytes.len();

    if payload_bytes.starts_with(HANDOFF_BINARY_MAGIC) {
        let (bound_plan, handoff, producer_execution, completion, m0, digests) =
            hydrate_from_fmmrhl01_bytes(&payload_bytes, maximum, target_plan, policy, None)?;
        let provenance = HydratedEquilibriumProvenance {
            source_kind: source_kind.to_owned(),
            source_run_id: producer_provenance_run_id(&payload_bytes, maximum)?,
            source_stage_id: producer_provenance_stage_id(&payload_bytes, maximum)?,
            acceptance_policy: policy,
            converged: completion.converged,
            stop_reason: completion.reason,
            handoff_content_sha256: handoff.content_sha256().to_owned(),
            equilibrium_m0_sha256: fullmag_runner::recomputed_fem_equilibrium_content_sha256(&m0),
            producer_execution,
            consumer_execution,
            digests,
        };
        return Ok((bound_plan, handoff, provenance));
    }

    // Otherwise payload must be an unambiguous JSON certificate object (never a bare m0 vector array!).
    let json_val: Value =
        decode_unambiguous_json(&payload_bytes, "uploaded equilibrium certificate JSON")?;
    let json_obj = json_val.as_object().ok_or_else(|| {
        anyhow::anyhow!(
            "uncertified_equilibrium_payload: raw m0 vector arrays are rejected in strict mode; upload a certified FMMRHL01 handoff or equilibrium certificate object"
        )
    })?;
    let schema = json_obj
        .get("schema_version")
        .and_then(Value::as_str)
        .context("equilibrium certificate JSON is missing schema_version")?;

    match schema {
        FEM_EQUILIBRIUM_CERTIFICATE_SCHEMA_V1 => {
            let cert: FemEquilibriumCertificateV1 =
                serde_json::from_value(json_val).context("decode FemEquilibriumCertificateV1")?;
            cert.producer_execution
                .validate("FemEquilibriumCertificateV1 producer")?;
            cert.digests.validate_format()?;

            let handoff_bytes = match (&cert.relax_handoff_base64, &cert.relax_handoff_path) {
                (Some(b64), None) => {
                    let decoded = BASE64_STANDARD
                        .decode(b64.as_bytes())
                        .context("decode FemEquilibriumCertificateV1 relax_handoff_base64")?;
                    if decoded.len() > maximum.saturating_sub(used_bytes) {
                        bail!("FemEquilibriumCertificateV1 embedded handoff exceeds byte budget");
                    }
                    used_bytes += decoded.len();
                    decoded
                }
                (None, Some(rel_path)) => {
                    let (ref session_dir, ref base_rel) = companion_ctx.as_ref().context(
                        "FemEquilibriumCertificateV1 relax_handoff_path requires an uploaded session workspace directory",
                    )?;
                    read_bounded_session_companion(
                        session_dir,
                        base_rel,
                        rel_path,
                        &mut used_bytes,
                        maximum,
                    )?
                }
                _ => bail!(
                    "FemEquilibriumCertificateV1 requires exactly one of relax_handoff_base64 or relax_handoff_path"
                ),
            };
            if let Some(ref expected_handoff_sha) = cert.relax_handoff_sha256 {
                let actual_sha = prefixed_sha256_bytes(&handoff_bytes);
                if &actual_sha != expected_handoff_sha {
                    bail!(
                        "FemEquilibriumCertificateV1 relax_handoff_sha256 mismatch: expected `{expected_handoff_sha}`, got `{actual_sha}`"
                    );
                }
            }
            let (bound_plan, handoff, producer_execution, completion, m0, mut computed_digests) =
                hydrate_from_fmmrhl01_bytes(
                    &handoff_bytes,
                    maximum,
                    target_plan,
                    policy,
                    Some(cert.producer_execution.clone()),
                )?;

            // Verify mesh & operator digests declared in the certificate envelope fail-closed!
            if cert.digests.mesh_content_sha256 != computed_digests.mesh_content_sha256 {
                bail!(
                    "mesh_content_sha256 mismatch: certificate `{}` != target `{}`",
                    cert.digests.mesh_content_sha256,
                    computed_digests.mesh_content_sha256
                );
            }
            if cert.digests.node_indexing_sha256 != computed_digests.node_indexing_sha256 {
                bail!(
                    "node_indexing_sha256 mismatch: certificate `{}` != target `{}`",
                    cert.digests.node_indexing_sha256,
                    computed_digests.node_indexing_sha256
                );
            }
            if cert.digests.part_registry_sha256 != computed_digests.part_registry_sha256 {
                bail!(
                    "part_registry_sha256 mismatch: certificate `{}` != target `{}`",
                    cert.digests.part_registry_sha256,
                    computed_digests.part_registry_sha256
                );
            }

            if let Some(ref op_preimage) = cert.operator_input_signature {
                let preimage_sha =
                    canonical_json_prefixed_sha256("operator_input_signature", op_preimage)?;
                if preimage_sha != cert.digests.operator_input_signature_sha256 {
                    bail!(
                        "operator_input_signature_sha256 mismatch against embedded preimage: declared `{}`, recomputed `{preimage_sha}`",
                        cert.digests.operator_input_signature_sha256
                    );
                }
            }
            if cert.digests.operator_input_signature_sha256
                != computed_digests.operator_input_signature_sha256
            {
                bail!(
                    "operator_input_signature_sha256 mismatch: certificate `{}` != target modal operator `{}`",
                    cert.digests.operator_input_signature_sha256,
                    computed_digests.operator_input_signature_sha256
                );
            }

            let eq_artifact_val = match (&cert.equilibrium_artifact, &cert.equilibrium_artifact_path)
            {
                (Some(val), None) => Some(val.clone()),
                (None, Some(rel)) => {
                    let (ref session_dir, ref base_rel) = companion_ctx.as_ref().context(
                        "equilibrium_artifact_path requires an uploaded session workspace directory",
                    )?;
                    let bytes = read_bounded_session_companion(
                        session_dir,
                        base_rel,
                        rel,
                        &mut used_bytes,
                        maximum,
                    )?;
                    Some(decode_unambiguous_json(&bytes, "equilibrium_artifact")?)
                }
                (None, None) => None,
                (Some(_), Some(_)) => bail!(
                    "FemEquilibriumCertificateV1 cannot specify both equilibrium_artifact and equilibrium_artifact_path"
                ),
            };
            let lin_state_val = match (&cert.linearization_state, &cert.linearization_state_path) {
                (Some(val), None) => Some(val.clone()),
                (None, Some(rel)) => {
                    let (ref session_dir, ref base_rel) = companion_ctx.as_ref().context(
                        "linearization_state_path requires an uploaded session workspace directory",
                    )?;
                    let bytes = read_bounded_session_companion(
                        session_dir,
                        base_rel,
                        rel,
                        &mut used_bytes,
                        maximum,
                    )?;
                    Some(decode_unambiguous_json(&bytes, "linearization_state")?)
                }
                (None, None) => None,
                (Some(_), Some(_)) => bail!(
                    "FemEquilibriumCertificateV1 cannot specify both linearization_state and linearization_state_path"
                ),
            };

            if let Some(ref eq_val) = eq_artifact_val {
                let (eq_sha, eq_id, _) =
                    verify_equilibrium_artifact_json_and_digest(eq_val, target_eigen, &m0, policy)?;
                if cert.digests.equilibrium_artifact_sha256 != eq_sha {
                    bail!(
                        "equilibrium_artifact_sha256 mismatch: certificate `{}` != verified artifact `{eq_sha}`",
                        cert.digests.equilibrium_artifact_sha256
                    );
                }
                computed_digests.equilibrium_artifact_sha256 = eq_sha.clone();
                if let Some(ref state_val) = lin_state_val {
                    let state_sha = verify_linearization_state_json_and_digest(
                        state_val,
                        &eq_sha,
                        &eq_id,
                        target_eigen,
                    )?;
                    if cert.digests.linearization_state_sha256 != state_sha {
                        bail!(
                            "linearization_state_sha256 mismatch: certificate `{}` != verified state `{state_sha}`",
                            cert.digests.linearization_state_sha256
                        );
                    }
                    computed_digests.linearization_state_sha256 = state_sha;
                } else if cert.digests.linearization_state_sha256
                    != computed_digests.linearization_state_sha256
                {
                    bail!(
                        "linearization_state_sha256 mismatch: certificate `{}` != recomputed linearization certificate `{}`",
                        cert.digests.linearization_state_sha256,
                        computed_digests.linearization_state_sha256
                    );
                }
            } else {
                if cert.digests.equilibrium_artifact_sha256
                    != computed_digests.equilibrium_artifact_sha256
                {
                    bail!(
                        "equilibrium_artifact_sha256 mismatch: certificate `{}` != certified fields `{}`",
                        cert.digests.equilibrium_artifact_sha256,
                        computed_digests.equilibrium_artifact_sha256
                    );
                }
                if cert.digests.linearization_state_sha256
                    != computed_digests.linearization_state_sha256
                {
                    bail!(
                        "linearization_state_sha256 mismatch: certificate `{}` != recomputed certificate `{}`",
                        cert.digests.linearization_state_sha256,
                        computed_digests.linearization_state_sha256
                    );
                }
            }

            if let Some((ref session_dir, ref base_rel)) = companion_ctx {
                verify_optional_domain_mesh_cache_files(
                    session_dir,
                    base_rel,
                    target_eigen,
                    &mut used_bytes,
                    maximum,
                )?;
            }

            let provenance = HydratedEquilibriumProvenance {
                source_kind: source_kind.to_owned(),
                source_run_id: producer_provenance_run_id(&handoff_bytes, maximum)?,
                source_stage_id: producer_provenance_stage_id(&handoff_bytes, maximum)?,
                acceptance_policy: policy,
                converged: completion.converged,
                stop_reason: completion.reason,
                handoff_content_sha256: handoff.content_sha256().to_owned(),
                equilibrium_m0_sha256: fullmag_runner::recomputed_fem_equilibrium_content_sha256(
                    &m0,
                ),
                producer_execution,
                consumer_execution,
                digests: computed_digests,
            };
            Ok((bound_plan, handoff, provenance))
        }
        "equilibrium_artifact.v7" | "equilibrium_artifact.v8" => {
            let (ref session_dir, ref base_rel) = companion_ctx.as_ref().context(
                "equilibrium_artifact.v7/v8 requires its companion linearization_state and Relax certificates in the uploaded session workspace",
            )?;
            let state_filename = if schema == "equilibrium_artifact.v8" {
                "linearization_state.v7.json"
            } else {
                "linearization_state.v6.json"
            };
            let state_bytes = read_bounded_session_companion(
                session_dir,
                base_rel,
                state_filename,
                &mut used_bytes,
                maximum,
            )?;
            let state_val: Value = decode_unambiguous_json(&state_bytes, state_filename)?;

            verify_optional_domain_mesh_cache_files(
                session_dir,
                base_rel,
                target_eigen,
                &mut used_bytes,
                maximum,
            )?;

            // Check if a sibling `relax_handoff.fmrhl` exists or reconstruct from the
            // 4 exact Relax producer certificate files in the same uploaded folder.
            let sibling_fmrhl = if base_rel.is_empty() {
                "relax_handoff.fmrhl".to_owned()
            } else {
                format!("{base_rel}/relax_handoff.fmrhl")
            };
            if session_dir.join(&sibling_fmrhl).exists() {
                let fmrhl_bytes = read_bounded_session_companion(
                    session_dir,
                    base_rel,
                    "relax_handoff.fmrhl",
                    &mut used_bytes,
                    maximum,
                )?;
                let (
                    bound_plan,
                    handoff,
                    mut producer_execution,
                    completion,
                    m0,
                    mut computed_digests,
                ) = hydrate_from_fmmrhl01_bytes(&fmrhl_bytes, maximum, target_plan, policy, None)?;
                let (eq_sha, eq_id, embedded_exec) = verify_equilibrium_artifact_json_and_digest(
                    &json_val,
                    target_eigen,
                    &m0,
                    policy,
                )?;
                if let Some(exec) = embedded_exec {
                    if exec.resolved_execution.device != producer_execution.resolved_execution.device
                    {
                        bail!("equilibrium_artifact producer_execution device conflicts with sibling FMMRHL01 handoff");
                    }
                    producer_execution = exec;
                }
                let state_sha = verify_linearization_state_json_and_digest(
                    &state_val,
                    &eq_sha,
                    &eq_id,
                    target_eigen,
                )?;
                computed_digests.equilibrium_artifact_sha256 = eq_sha;
                computed_digests.linearization_state_sha256 = state_sha;
                let provenance = HydratedEquilibriumProvenance {
                    source_kind: source_kind.to_owned(),
                    source_run_id: producer_provenance_run_id(&fmrhl_bytes, maximum)?,
                    source_stage_id: producer_provenance_stage_id(&fmrhl_bytes, maximum)?,
                    acceptance_policy: policy,
                    converged: completion.converged,
                    stop_reason: completion.reason,
                    handoff_content_sha256: handoff.content_sha256().to_owned(),
                    equilibrium_m0_sha256:
                        fullmag_runner::recomputed_fem_equilibrium_content_sha256(&m0),
                    producer_execution,
                    consumer_execution,
                    digests: computed_digests,
                };
                return Ok((bound_plan, handoff, provenance));
            }

            // Reconstruct directly from the uploaded Relax producer sidecars alongside
            // `equilibrium_artifact.v7/v8.json` + `linearization_state.v6/v7.json`.
            let prov_rel = fullmag_runner::FEM_RELAXATION_PRODUCER_PROVENANCE_RELATIVE_PATH;
            let prov_basename = Path::new(prov_rel)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("fem_relaxation_producer_provenance.v1.json");
            let producer_provenance_json = if session_dir
                .join(if base_rel.is_empty() {
                    prov_rel.to_owned()
                } else {
                    format!("{base_rel}/{prov_rel}")
                })
                .exists()
            {
                read_bounded_session_companion(
                    session_dir,
                    base_rel,
                    prov_rel,
                    &mut used_bytes,
                    maximum,
                )?
            } else {
                read_bounded_session_companion(
                    session_dir,
                    base_rel,
                    prov_basename,
                    &mut used_bytes,
                    maximum,
                )?
            };
            let parsed_prov: FemRelaxationProducerProvenance = decode_unambiguous_json(
                &producer_provenance_json,
                "FEM Relax producer provenance",
            )?;
            let source_fem: FemPlanIR = decode_unambiguous_json(
                parsed_prov.producer_plan_snapshot.preimage_json.as_bytes(),
                "producer Relax FemPlanIR snapshot",
            )?;
            let read_sidecar = |canonical_rel: &str, used: &mut usize| -> Result<Vec<u8>> {
                let candidate = if base_rel.is_empty() {
                    canonical_rel.to_owned()
                } else {
                    format!("{base_rel}/{canonical_rel}")
                };
                if session_dir.join(&candidate).exists() {
                    read_bounded_session_companion(
                        session_dir,
                        base_rel,
                        canonical_rel,
                        used,
                        maximum,
                    )
                } else {
                    let base = Path::new(canonical_rel)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .context("invalid sidecar filename")?;
                    read_bounded_session_companion(session_dir, base_rel, base, used, maximum)
                }
            };
            let accepted_fields_json =
                read_sidecar(&parsed_prov.payloads.accepted_fields.path, &mut used_bytes)?;
            let certified_fields_json =
                read_sidecar(&parsed_prov.payloads.certified_fields.path, &mut used_bytes)?;
            let linearization_certificate_json = read_sidecar(
                &parsed_prov.payloads.recomputed_certificate.path,
                &mut used_bytes,
            )?;
            let lane_rel = fullmag_runner::FEM_STATIC_PBC_LANE_ATTESTATION_RELATIVE_PATH;
            let lane_evidence_json = if !source_fem.mesh.periodic_node_pairs.is_empty() {
                Some(read_sidecar(lane_rel, &mut used_bytes)?)
            } else {
                None
            };
            let m0: Vec<[f64; 3]> = serde_json::from_value(
                json_obj
                    .get("m0")
                    .cloned()
                    .context("equilibrium_artifact is missing m0")?,
            )
            .context("decode equilibrium_artifact m0")?;
            let (eq_sha, eq_id, embedded_exec) =
                verify_equilibrium_artifact_json_and_digest(&json_val, target_eigen, &m0, policy)?;
            let state_sha = verify_linearization_state_json_and_digest(
                &state_val,
                &eq_sha,
                &eq_id,
                target_eigen,
            )?;
            let completion = completion_from_artifact_or_sidecar(
                session_dir,
                base_rel,
                json_obj,
                &mut used_bytes,
                maximum,
            )?;
            let producer_execution = if let Some(exec) = embedded_exec {
                exec
            } else {
                let (inferred_dev, inferred_engine) = if let Some(ref lane_bytes) = lane_evidence_json
                {
                    let val: Value =
                        decode_unambiguous_json(lane_bytes, "static PBC lane attestation")?;
                    if val.get("execution_engine").and_then(Value::as_str)
                        == Some("fem_native_gpu")
                    {
                        ("gpu", "fem_native_gpu")
                    } else {
                        ("cpu", "fem_cpu_native")
                    }
                } else {
                    ("cpu", "fem_cpu_native")
                };
                ModalExecutionLaneProvenance {
                    requested_execution: ExecutionIntentDescriptor {
                        backend: "fem".into(),
                        device: inferred_dev.into(),
                        precision: "double".into(),
                        mode: "strict".into(),
                    },
                    resolved_execution: ResolvedExecutionDescriptor {
                        backend: "fem".into(),
                        device: inferred_dev.into(),
                        precision: "double".into(),
                        mode: "strict".into(),
                        engine: inferred_engine.into(),
                    },
                }
            };
            let (bound_plan, handoff, mut digests) = build_verified_handoff_from_members(
                &parsed_prov.source_run_id,
                &parsed_prov.source_stage_id,
                &parsed_prov.source_stage_kind,
                &source_fem,
                &completion,
                m0.clone(),
                accepted_fields_json,
                certified_fields_json,
                linearization_certificate_json,
                producer_provenance_json,
                lane_evidence_json.as_deref(),
                &producer_execution,
                target_plan,
                policy,
            )?;
            digests.equilibrium_artifact_sha256 = eq_sha;
            digests.linearization_state_sha256 = state_sha;
            let provenance = HydratedEquilibriumProvenance {
                source_kind: source_kind.to_owned(),
                source_run_id: parsed_prov.source_run_id,
                source_stage_id: parsed_prov.source_stage_id,
                acceptance_policy: policy,
                converged: completion.converged,
                stop_reason: completion.reason,
                handoff_content_sha256: handoff.content_sha256().to_owned(),
                equilibrium_m0_sha256: fullmag_runner::recomputed_fem_equilibrium_content_sha256(
                    &m0,
                ),
                producer_execution,
                consumer_execution,
                digests,
            };
            Ok((bound_plan, handoff, provenance))
        }
        other => bail!(
            "unsupported pre-certified modal equilibrium schema `{other}`; expected FMMRHL01, `{FEM_EQUILIBRIUM_CERTIFICATE_SCHEMA_V1}`, or `equilibrium_artifact.v7/v8`"
        ),
    }
}

fn completion_from_artifact_or_sidecar(
    session_dir: &Path,
    base_rel: &str,
    artifact_obj: &serde_json::Map<String, Value>,
    used_bytes: &mut usize,
    maximum: usize,
) -> Result<StageCompletionIR> {
    let completion_rel = if base_rel.is_empty() {
        "relax_completion.json".to_owned()
    } else {
        format!("{base_rel}/relax_completion.json")
    };
    if session_dir.join(&completion_rel).exists() {
        let bytes = read_bounded_session_companion(
            session_dir,
            base_rel,
            "relax_completion.json",
            used_bytes,
            maximum,
        )?;
        return decode_unambiguous_json(&bytes, "relax_completion.json");
    }
    let acceptance = artifact_obj
        .get("acceptance_certificate")
        .and_then(Value::as_object)
        .context("equilibrium_artifact missing acceptance_certificate")?;
    let reason: Option<StageStopReason> = acceptance
        .get("stop_reason")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .context("decode acceptance_certificate.stop_reason")?;
    let metric: Option<StageMetricKind> = acceptance
        .get("metric_kind")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .context("decode acceptance_certificate.metric_kind")?;
    Ok(StageCompletionIR {
        status: acceptance
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("completed")
            .to_owned(),
        converged: acceptance
            .get("converged")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        reason,
        metric,
        metric_name: acceptance
            .get("metric_kind")
            .and_then(Value::as_str)
            .map(str::to_owned),
        metric_value: acceptance.get("metric_value").and_then(Value::as_f64),
        threshold: acceptance.get("threshold").and_then(Value::as_f64),
    })
}

fn producer_provenance_run_id(fmmrhl01_bytes: &[u8], maximum: usize) -> Result<String> {
    let bundle = decode_fem_relax_stage_handoff(fmmrhl01_bytes, maximum)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    Ok(bundle.source_run_id)
}

fn producer_provenance_stage_id(fmmrhl01_bytes: &[u8], maximum: usize) -> Result<String> {
    let bundle = decode_fem_relax_stage_handoff(fmmrhl01_bytes, maximum)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    Ok(bundle.source_stage_id)
}

fn modal_output_selection(problem: &fullmag_ir::ProblemIR, requested_count: u32) -> (usize, bool) {
    let count = usize::try_from(requested_count).unwrap_or(usize::MAX);
    let fullmag_ir::StudyIR::Eigenmodes { sampling, .. } = &problem.study else {
        return (count, true);
    };
    if sampling.outputs.is_empty() {
        return (count, true);
    }
    let mut all_modes_selected = false;
    let mut branch_selected = false;
    let mut selected_indices = std::collections::BTreeSet::new();
    for output in &sampling.outputs {
        if let fullmag_ir::OutputIR::EigenMode {
            all_modes,
            indices,
            branches,
            ..
        } = output
        {
            if *all_modes {
                all_modes_selected = true;
            } else if !branches.is_empty() {
                branch_selected = true;
            } else {
                for &index in indices {
                    if index < requested_count {
                        selected_indices.insert(index);
                    }
                }
            }
        }
    }
    if all_modes_selected || branch_selected {
        (count, true)
    } else {
        (selected_indices.len(), false)
    }
}

/// Resolves the aggregate `(ModalStorageProfileIR, legacy_export)` across `outputs`,
/// defaulting to `(ModalStorageProfileIR::Scientific, false)` when no `OutputIR::EigenMode`
/// is present and taking highest retention (`Qualification > Scientific > Visualization`)
/// plus logical OR of `legacy_export` across multiple `EigenMode` declarations.
pub(crate) fn resolve_modal_storage_profile(
    outputs: &[OutputIR],
) -> (ModalStorageProfileIR, bool) {
    let mut saw_eigen_mode = false;
    let mut best_profile = ModalStorageProfileIR::Visualization;
    let mut legacy_export = false;
    let rank = |profile: ModalStorageProfileIR| match profile {
        ModalStorageProfileIR::Visualization => 0_u8,
        ModalStorageProfileIR::Scientific => 1_u8,
        ModalStorageProfileIR::Qualification => 2_u8,
    };
    for output in outputs {
        if let OutputIR::EigenMode {
            profile,
            legacy_export: export_flag,
            ..
        } = output
        {
            if !saw_eigen_mode || rank(*profile) > rank(best_profile) {
                best_profile = *profile;
                saw_eigen_mode = true;
            }
            legacy_export |= *export_flag;
        }
    }
    if !saw_eigen_mode {
        (ModalStorageProfileIR::Scientific, false)
    } else {
        (best_profile, legacy_export)
    }
}

pub(crate) fn estimate_modal_generation_bytes(
    node_count: usize,
    element_count: usize,
    sample_count: usize,
    mode_count: usize,
    all_modes: bool,
    profile: ModalStorageProfileIR,
    legacy_export: bool,
) -> u64 {
    // Fixed generation baseline covering mesh, metadata, spectrum, Fourier projection,
    // diagnostics, and shared basis/mass_weights payloads.
    const BASE_GENERATION_OVERHEAD_BYTES: u64 = 64 * 1024 * 1024;
    let nodes = u64::try_from(node_count).unwrap_or(u64::MAX);
    let elements = u64::try_from(element_count).unwrap_or(u64::MAX);
    let samples = u64::try_from(sample_count.max(1)).unwrap_or(u64::MAX);
    let effective_modes = if all_modes {
        mode_count.max(1)
    } else {
        mode_count
    };
    let modes = u64::try_from(effective_modes).unwrap_or(u64::MAX);
    let total_mode_entries = samples.saturating_mul(modes);

    // mode_fields.zarr ([n_nodes, 3, 2] FP64) + Zarr metadata + compact sample_SSSS/mode_MMMM.json.
    let mode_fields_bytes = nodes.saturating_mul(48).saturating_add(24 * 1024);

    // coefficients.zarr (q_complex + phi_reduced_complex + Floquet potential margin + metadata).
    let coefficients_bytes = match profile {
        ModalStorageProfileIR::Visualization => 0,
        ModalStorageProfileIR::Scientific | ModalStorageProfileIR::Qualification => {
            nodes.saturating_mul(64).saturating_add(8 * 1024)
        }
    };

    // Element-level demag payload (demag_element_full.bin) is only retained under Qualification.
    let demag_element_bytes = match profile {
        ModalStorageProfileIR::Qualification => elements.saturating_mul(48),
        ModalStorageProfileIR::Visualization | ModalStorageProfileIR::Scientific => 0,
    };

    // Legacy compatibility export: vector.bin (48 * nodes) + bloated mode_XXXX.json (~320 * nodes).
    let emit_legacy_compat = legacy_export || profile == ModalStorageProfileIR::Qualification;
    let legacy_compat_bytes = if emit_legacy_compat {
        nodes
            .saturating_mul(48)
            .saturating_add(nodes.saturating_mul(320))
            .saturating_add(16 * 1024)
    } else {
        0
    };

    let per_mode_bytes = mode_fields_bytes
        .saturating_add(coefficients_bytes)
        .saturating_add(demag_element_bytes)
        .saturating_add(legacy_compat_bytes);

    BASE_GENERATION_OVERHEAD_BYTES.saturating_add(total_mode_entries.saturating_mul(per_mode_bytes))
}

#[cfg(test)]
fn modal_preflight_headroom_bytes(estimated_generation_bytes: u64) -> u64 {
    const MIN_HEADROOM_BYTES: u64 = 512 * 1024 * 1024;
    MIN_HEADROOM_BYTES.max(estimated_generation_bytes / 20)
}

#[cfg(test)]
fn modal_preflight_required_storage_bytes(
    estimated_generation_bytes: u64,
    estimated_unique_cas_bytes: u64,
) -> u64 {
    let headroom = modal_preflight_headroom_bytes(estimated_generation_bytes);
    estimated_generation_bytes
        .saturating_add(estimated_unique_cas_bytes)
        .saturating_add(headroom)
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum StorageFsKey {
    #[cfg(unix)]
    UnixDev(u64),
    #[cfg(not(unix))]
    Fallback(PathBuf),
}

fn storage_fs_key(existing_dir: &Path) -> Result<StorageFsKey> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let meta = std::fs::metadata(existing_dir).with_context(|| {
            format!(
                "inspect filesystem identity for FEM modal storage at {}",
                existing_dir.display()
            )
        })?;
        Ok(StorageFsKey::UnixDev(meta.dev()))
    }
    #[cfg(not(unix))]
    {
        let canonical = std::fs::canonicalize(existing_dir).unwrap_or_else(|_| existing_dir.to_path_buf());
        let root = canonical
            .components()
            .next()
            .map(|c| PathBuf::from(c.as_os_str()))
            .unwrap_or(canonical);
        Ok(StorageFsKey::Fallback(root))
    }
}

/// Group concurrent storage demands (scratch, CAS, published output copy) by
/// filesystem identity and return `(representative_dir, peak_required_bytes)`
/// for each distinct filesystem, adding `headroom_bytes` per filesystem.
pub(crate) fn aggregate_storage_demands_per_fs(
    demands: &[(&Path, u64)],
    headroom_bytes: u64,
) -> Result<Vec<(PathBuf, u64)>> {
    let mut grouped: std::collections::BTreeMap<StorageFsKey, (PathBuf, u64)> =
        std::collections::BTreeMap::new();
    for (target_path, demand_bytes) in demands {
        let existing = target_path
            .ancestors()
            .find(|ancestor| ancestor.is_dir())
            .with_context(|| {
                format!(
                    "no existing storage ancestor for FEM modal target {}",
                    target_path.display()
                )
            })?;
        let key = storage_fs_key(existing)?;
        grouped
            .entry(key)
            .and_modify(|(_, sum)| *sum = sum.saturating_add(*demand_bytes))
            .or_insert_with(|| (existing.to_path_buf(), *demand_bytes));
    }
    Ok(grouped
        .into_values()
        .map(|(dir, sum)| (dir, sum.saturating_add(headroom_bytes)))
        .collect())
}

#[cfg(test)]
fn preflight_storage_requirements(
    estimated_bytes: u64,
    headroom_bytes: u64,
    demands: &[(&Path, u64)],
) -> Result<()> {
    for (existing, required_free_storage_bytes) in
        aggregate_storage_demands_per_fs(demands, headroom_bytes)?
    {
        let available_bytes =
            fullmag_runtime_control::local_resources::available_storage_bytes(&existing)
                .with_context(|| {
                    format!(
                        "measure FEM modal attempt storage at {}",
                        existing.display()
                    )
                })?;
        if available_bytes < required_free_storage_bytes {
            bail!(
                "FEM modal solve preflight storage check failed at {}: estimated_bytes={}, required_free_storage_bytes={}, available_bytes={}",
                existing.display(),
                estimated_bytes,
                required_free_storage_bytes,
                available_bytes,
            );
        }
    }
    Ok(())
}

#[cfg(test)]
fn preflight_storage_capacity(
    estimated_bytes: u64,
    required_free_storage_bytes: u64,
    target_path: &Path,
) -> Result<()> {
    preflight_storage_requirements(
        estimated_bytes,
        0,
        &[(target_path, required_free_storage_bytes)],
    )
}

pub(crate) enum ModalExecutionProgressEvent {
    Step(fullmag_runner::StepUpdate),
    Publishing,
}

fn bind_modal_producer(
    problem: &mut fullmag_ir::ProblemIR,
    identity: &FrequencyDomainArtifactIdentity,
) -> Result<()> {
    for (key, value) in [
        ("producer_run_id", identity.run_id.as_str()),
        ("producer_stage_id", identity.stage_id.as_str()),
        ("producer_stage_kind", "eigenmodes"),
    ] {
        if problem
            .problem_meta
            .runtime_metadata
            .get(key)
            .is_some_and(|old| old.as_str() != Some(value))
        {
            bail!("accepted modal producer metadata conflicts with the exact task owner");
        }
        problem
            .problem_meta
            .runtime_metadata
            .insert(key.into(), serde_json::json!(value));
    }
    Ok(())
}

pub(crate) fn execute(
    store: &SessionStore,
    prepared: &PreparedModalExecution,
    root: &Path,
    interrupted: Option<&AtomicBool>,
    mut on_progress: impl FnMut(ModalExecutionProgressEvent) -> StepAction + Send,
) -> Result<Option<StudyOutputPayload>> {
    let (mesh, handoff) = match &prepared.input {
        ModalInput::Fem { mesh, relax_handoff } => (Some(&mesh.identity), Some(relax_handoff)),
        ModalInput::Bdmm(_) => (None, None),
    };
    let result = fullmag_runner::run_planned_problem_with_callback_and_artifact_identity(
        &prepared.problem,
        &prepared.plan,
        mesh,
        0.0,
        root,
        1,
        handoff,
        |update| {
            if interrupted.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                StepAction::Stop
            } else {
                on_progress(ModalExecutionProgressEvent::Step(update))
            }
        },
        &prepared.identity,
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
    .context("execute exact accepted modal path")?;
    if result.status == RunStatus::Cancelled
        || interrupted.is_some_and(|flag| flag.load(Ordering::Acquire))
    {
        return Ok(None);
    }
    if result.status != RunStatus::Completed {
        bail!("native modal solve did not complete");
    }
    let _ = on_progress(ModalExecutionProgressEvent::Publishing);
    let context = prepared.publish_context();
    let output = publish_streaming_manifest_v2(store, &context, root, None)?;
    Ok(Some(output))
}

pub(crate) fn checked_immutable_member_path(
    root: &Path,
    generation_id: &str,
    relative: &str,
) -> Result<PathBuf> {
    use fullmag_session::frequency_domain_artifact_generation as fg;
    fg::validate_member_path(relative)?;
    let generation_name = generation_id
        .strip_prefix("sha256:")
        .filter(|value| fg::valid_digest(generation_id) && value.len() == 64)
        .context("immutable generation ID is invalid")?;
    let physical = format!("{}/{generation_name}/{relative}", fg::GENERATION_DIRECTORY);
    fg::checked_path(root, &physical).map_err(Into::into)
}

pub(crate) fn validate_modal_control_json_members(
    identity: &FrequencyDomainArtifactIdentity,
    expected_samples: &[[f64; 3]],
    expected_resolved_device: Option<&str>,
    fem_bdmm_header: Option<&Value>,
    has_member: impl Fn(&str) -> bool,
    read_member: impl FnMut(&str) -> Result<Vec<u8>>,
) -> Result<()> {
    validate_modal_members_for_plan(identity, expected_samples, expected_resolved_device, None, fem_bdmm_header, has_member, read_member)
}

fn validate_modal_members_for_plan(
    identity: &FrequencyDomainArtifactIdentity,
    expected_samples: &[[f64; 3]],
    expected_resolved_device: Option<&str>,
    bdmm_basis: Option<fullmag_ir::BlochBasisIR>,
    fem_bdmm_header: Option<&Value>,
    has_member: impl Fn(&str) -> bool,
    mut read_member: impl FnMut(&str) -> Result<Vec<u8>>,
) -> Result<()> {
    let manifest_bytes = read_member("frequency_domain/manifest.v1.json")?;
    let manifest: Value = serde_json::from_slice(&manifest_bytes)?;
    let requested = &manifest["requested_execution"];
    let method_matches = match (bdmm_basis, fem_bdmm_header) {
        (None, Some(header)) => requested["backend"] == "fem"
            && requested["method"] == "bdmm"
            && requested["operator"] == serde_json::to_value(fullmag_ir::EigenOperatorIR::Bdmm(Default::default()))?
            && requested["device"] == "cpu" && expected_resolved_device == Some("cpu")
            && manifest["resolved_execution"]["device"] == "cpu"
            && manifest["resolved_execution"]["bdmm"] == *header
            && has_member("eigen/path.json") && has_member("eigen/spectrum.v2.json"),
        (Some(_), Some(_)) => false,
        (Some(basis), None) => requested["backend"] == "fdm"
            && requested["operator"] == serde_json::to_value(fullmag_ir::EigenOperatorIR::Bdmm(basis))?
            && requested["device"] == "cpu" && expected_resolved_device == Some("cpu")
            && manifest["resolved_execution"]["device"] == "cpu"
            && manifest["resolved_execution"]["used_gpu"] == false
            && manifest["solver_model"] == "fdm_bdmm"
            && has_member("eigen/bdmm/envelopes.c128") && has_member("eigen/spectrum.v2.json")
            && has_member("eigen/path.json") && has_member("eigen/dispersion.csv"),
        (None, None) => requested["backend"] == "fem" && requested["operator"] == "full_2x2"
            && requested.get("method").is_none_or(|method| method != "bdmm"),
    };
    if manifest["session_id"].as_str() != Some(identity.session_id.as_str())
        || manifest["run_id"].as_str() != Some(identity.run_id.as_str())
        || manifest["stage_id"].as_str() != Some(identity.stage_id.as_str())
        || manifest["stage_kind"].as_str() != Some("eigenmodes")
        || manifest["study_product"].as_str() != Some("modal_eigen")
        || manifest["scope_id"].as_str() != Some("scope:modal-eigen")
        || manifest["runtime_id"].as_str() != Some(identity.runtime_id.as_str())
        || !method_matches
        || !matches!(
            manifest["requested_execution"]["device"].as_str(),
            Some("cpu" | "gpu" | "auto")
        )
        || manifest["requested_execution"]["precision"].as_str() != Some("double")
        || manifest["requested_execution"]["execution_mode"].as_str() != Some("strict")
    {
        bail!("modal result manifest is not bound to the exact passive eigen execution contract");
    }
    if let Some(resolved_dev) = manifest
        .get("resolved_execution")
        .and_then(|value| value.get("device"))
    {
        if !resolved_dev.is_null() {
            let actual = resolved_dev
                .as_str()
                .context("modal manifest resolved_execution.device must be a string")?;
            if !matches!(actual, "cpu" | "gpu")
                || expected_resolved_device.is_some_and(|expected| actual != expected)
            {
                bail!("modal manifest resolved_execution.device differs from leased device");
            }
        }
    }
    let solver_diag_bytes = read_member("eigen/diagnostics/solver.v1.json")?;
    let _: Value =
        serde_json::from_slice(&solver_diag_bytes).context("parse modal solver diagnostics")?;
    let path_bytes = has_member("eigen/path.json")
        .then(|| read_member("eigen/path.json"))
        .transpose()?;
    let spectrum_bytes = if path_bytes.is_none() && has_member("eigen/spectrum.v2.json") {
        Some(read_member("eigen/spectrum.v2.json")?)
    } else {
        None
    };
    let samples_valid = if let Some(path_bytes) = path_bytes.as_deref() {
        let path: Value = serde_json::from_slice(path_bytes)?;
        if let Some(header) = fem_bdmm_header {
            bdmm::validate_fem_bdmm_spectrum(&path, header, expected_samples, false)?;
            let spectrum: Value = serde_json::from_slice(&read_member("eigen/spectrum.v2.json")?)?;
            bdmm::validate_fem_bdmm_spectrum(&spectrum, header, expected_samples, true)?;
            if path["solver_model"] != spectrum["solver_id"] || path["samples"] != spectrum["samples"] {
                bail!("FEM BDMM path and spectrum identity or modal data differs");
            }
        }
        let published = path["samples"]
            .as_array()
            .context("missing modal samples")?;
        published.len() == expected_samples.len()
            && published
                .iter()
                .zip(expected_samples)
                .enumerate()
                .all(|(index, (sample, k))| {
                    sample["sample_index"].as_u64() == u64::try_from(index).ok()
                        && sample["k_vector"].as_array().is_some_and(|vector| {
                            vector.len() == 3
                                && vector
                                    .iter()
                                    .zip(k)
                                    .all(|(actual, expected)| actual.as_f64() == Some(*expected))
                        })
                        && sample["modes"].as_array().is_some_and(|modes| {
                            modes.iter().all(|mode| {
                                mode["residual_relative_l2"]
                                    .as_f64()
                                    .is_some_and(|residual| residual.is_finite() && residual >= 0.0)
                            })
                        })
                })
    } else if let Some(spectrum_bytes) = spectrum_bytes.as_deref() {
        let spectrum: Value = serde_json::from_slice(spectrum_bytes)?;
        let published = spectrum["samples"]
            .as_array()
            .context("missing modal spectrum samples")?;
        expected_samples.len() == 1
            && published.len() == 1
            && published[0]["modes"].as_array().is_some_and(|modes| {
                modes.iter().all(|mode| {
                    mode["residual_relative_l2"]
                        .as_f64()
                        .is_none_or(|residual| residual.is_finite() && residual >= 0.0)
                })
            })
    } else {
        false
    };
    let has_path_dispersion = path_bytes.is_some() && has_member("eigen/dispersion.csv");
    let has_spectrum_or_dispersion =
        has_member("eigen/dispersion.csv") || has_member("eigen/spectrum.v2.json");
    if !samples_valid
        || (!has_path_dispersion && !has_member("eigen/spectrum.v2.json"))
        || !has_spectrum_or_dispersion
    {
        bail!(
            "modal result does not contain the accepted modal spectrum/k-path, residuals, and dispersion"
        );
    }
    Ok(())
}

/// Derive a deterministic, collision-free CAS pin scope ID for a single modal
/// publication attempt so concurrent attempts never share pin files and a
/// restarted attempt can still retire its own scoped pins after durable commit.
pub(crate) fn modal_publish_pin_scope_id(
    session_id: &str,
    run_id: &str,
    stage_id: &str,
    runtime_id: &str,
) -> String {
    let digest = fullmag_session::canonical_json_sha256(&serde_json::json!({
        "kind": "modal_eigen_manifest_v2_pin_scope",
        "session_id": session_id,
        "run_id": run_id,
        "stage_id": stage_id,
        "runtime_id": runtime_id,
    }));
    format!(
        "{}m{}",
        fullmag_session::cas::run_pin_scope_prefix(run_id),
        &digest[..24]
    )
}

/// Retire only the scoped member CAS pins and task-specific catalog v1 pins
/// created for the modal v2 outputs just published by this task attempt,
/// without walking unrelated runs or performing a full-store CAS scan.
pub(crate) fn release_modal_publication_pins_for_outputs(
    store: &SessionStore,
    run_id: &str,
    published_catalog: &fullmag_session::FmsArtifactCatalog,
    task_id: &str,
    attempt_id: &str,
    ownership_epoch: u64,
    outputs: &[StudyOutputPayload],
) -> Result<()> {
    let mut scope_ids = std::collections::BTreeSet::new();
    for output in outputs {
        if output.codec_id != MODAL_EIGEN_MANIFEST_CODEC_ID {
            continue;
        }
        let manifest = decode_modal_eigen_manifest_v2(&output.bytes)
            .context("decode published modal_eigen_manifest@v2 for scoped pin retirement")?;
        scope_ids.insert(modal_publish_pin_scope_id(
            &manifest.owner.session_id,
            &manifest.owner.run_id,
            &manifest.owner.step_id,
            &manifest.owner.runtime_id,
        ));
    }
    if scope_ids.is_empty() {
        return Ok(());
    }
    let task_v1_refs: std::collections::HashSet<String> = published_catalog
        .entries
        .iter()
        .filter(|entry| {
            entry.status == fullmag_session::FmsArtifactStatus::Published
                && entry.task_id == task_id
                && entry.attempt_id == attempt_id
                && entry.ownership_epoch == ownership_epoch
        })
        .filter_map(|entry| entry.object_ref.clone())
        .collect();
    for (index, scope_id) in scope_ids.iter().enumerate() {
        let refs = if index == 0 {
            &task_v1_refs
        } else {
            &std::collections::HashSet::new()
        };
        store.release_scoped_publication_pins(scope_id, run_id, refs)?;
    }
    Ok(())
}

/// Release temporary attempt-scoped CAS pins created by `publish_streaming_manifest_v2`
/// when a modal attempt terminates without durable publication (e.g. `Stopped` or
/// pre-commit failure after `pin_scope.disarm()`). Only removes pins belonging to
/// this exact attempt's scope_id, leaving other concurrent attempts untouched.
pub(crate) fn release_unpublished_modal_publication_pins_for_outputs(
    store: &SessionStore,
    outputs: &[StudyOutputPayload],
) -> Result<usize> {
    let mut scope_ids = std::collections::BTreeSet::new();
    for output in outputs {
        if output.codec_id != MODAL_EIGEN_MANIFEST_CODEC_ID {
            continue;
        }
        let manifest = decode_modal_eigen_manifest_v2(&output.bytes)
            .context("decode unpublished modal_eigen_manifest@v2 for scoped pin cleanup")?;
        scope_ids.insert(modal_publish_pin_scope_id(
            &manifest.owner.session_id,
            &manifest.owner.run_id,
            &manifest.owner.step_id,
            &manifest.owner.runtime_id,
        ));
    }
    if scope_ids.is_empty() {
        return Ok(0);
    }
    let _lease = store.write_transaction()?;
    let mut removed = 0usize;
    for scope_id in scope_ids {
        removed += store.cas().release_pin_scope(&scope_id)?;
    }
    Ok(removed)
}

/// Stream an immutable modal generation into CAS via `put_verified_cas_file`
/// and emit a compact `fullmag.study.modal_eigen_manifest@v2` payload.
/// Uses an attempt-scoped CAS pin namespace and rolls back only its own scoped
/// pins on error.
pub(crate) fn publish_streaming_manifest_v2(
    store: &SessionStore,
    context: &ModalManifestPublishContext,
    root: &Path,
    recovery: Option<ModalEigenManifestRecovery>,
) -> Result<StudyOutputPayload> {
    let scope_id = modal_publish_pin_scope_id(
        &context.identity.session_id,
        &context.identity.run_id,
        &context.identity.stage_id,
        &context.identity.runtime_id,
    );
    let mut pin_scope = store.cas().pin_scope_with_id(scope_id)?;
    match publish_streaming_manifest_v2_in_scope(store, context, root, recovery, &mut pin_scope) {
        Ok(output) => {
            pin_scope.disarm();
            Ok(output)
        }
        Err(err) => {
            let _ = pin_scope.release_pins();
            Err(err)
        }
    }
}

pub(crate) fn publish_streaming_manifest_v2_in_scope(
    store: &SessionStore,
    context: &ModalManifestPublishContext,
    root: &Path,
    recovery: Option<ModalEigenManifestRecovery>,
    pin_scope: &mut fullmag_session::CasPinScope<'_>,
) -> Result<StudyOutputPayload> {
    context.identity.validate()?;
    let capture = artifact_generation::capture(root)?
        .context("completed FEM modal solver has no artifact generation")?;
    if !capture.is_immutable() {
        bail!("accepted FEM modal execution requires an immutable artifact generation");
    }
    let producer = capture
        .commit
        .content
        .producer
        .as_ref()
        .context("immutable modal generation is missing producer owner")?;
    if producer.run_id != context.identity.run_id
        || producer.stage_id != context.identity.stage_id
        || !matches!(producer.stage_kind.as_str(), "eigenmodes" | "flat_eigenmodes")
    {
        bail!("modal generation producer differs from the exact task owner");
    }
    if capture.commit.content.members.is_empty()
        || capture.commit.content.members.len() > MODAL_EIGEN_MANIFEST_MAX_MEMBERS
    {
        bail!("modal generation member count is empty or exceeds Stage 1 limit");
    }

    let mut members = BTreeMap::new();
    let mut unique_objects: BTreeMap<String, (&str, u64)> = BTreeMap::new();
    let mut duplicate_members: Vec<(&str, &str, u64)> = Vec::new();
    let mut logical_bytes = 0_u64;
    let mut unique_cas_bytes = 0_u64;
    for (relative, member) in &capture.commit.content.members {
        let object_ref = member
            .sha256
            .strip_prefix("sha256:")
            .filter(|hex| {
                hex.len() == 64
                    && hex
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            })
            .with_context(|| format!("invalid modal generation digest for `{relative}`"))?;
        logical_bytes = logical_bytes
            .checked_add(member.byte_length)
            .context("modal generation logical_bytes overflow")?;
        members.insert(
            relative.clone(),
            ModalEigenManifestMember {
                object_ref: object_ref.to_owned(),
                byte_length: member.byte_length,
            },
        );
        match unique_objects.get(object_ref) {
            Some(&(_, existing_len)) if existing_len != member.byte_length => {
                bail!("conflicting byte_length for shared modal object `{object_ref}`");
            }
            Some(_) => {
                duplicate_members.push((relative.as_str(), object_ref, member.byte_length));
            }
            None => {
                unique_objects.insert(object_ref.to_owned(), (relative.as_str(), member.byte_length));
                unique_cas_bytes = unique_cas_bytes
                    .checked_add(member.byte_length)
                    .context("modal generation unique_cas_bytes overflow")?;
            }
        }
    }

    // Read and validate only the bounded control JSON members before touching CAS.
    let max_meta = u64::try_from(MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES)?;
    validate_modal_members_for_plan(
        &context.identity,
        &context.samples,
        context.resolved_device.as_deref(),
        context.bdmm_basis,
        context.fem_bdmm_header.as_ref(),
        |relative| capture.commit.content.members.contains_key(relative),
        |relative| {
            capture
                .read_member_bounded_unchecked_current(root, relative, max_meta)
                .map_err(Into::into)
        },
    )?;

    // Stream each distinct member once directly from disk into CAS.
    for (object_ref, (relative, byte_length)) in &unique_objects {
        let source_path =
            checked_immutable_member_path(root, &capture.commit.generation_id, relative)?;
        let stored_ref = fullmag_runtime_control::retry_worker_store_transient(|| {
            pin_scope.put_file(&source_path, object_ref, *byte_length)
        })?;
        if stored_ref != *object_ref {
            bail!("CAS stored object_ref differs from expected generation member digest");
        }
    }
    if recovery.is_some() {
        for (relative, object_ref, byte_length) in duplicate_members {
            let source_path =
                checked_immutable_member_path(root, &capture.commit.generation_id, relative)?;
            let measured =
                fullmag_session::frequency_domain_artifact_generation::hash_file_with_budget(
                    &source_path,
                    byte_length,
                )?;
            if measured.byte_length != byte_length
                || measured.sha256.strip_prefix("sha256:") != Some(object_ref)
            {
                bail!("duplicate modal generation member `{relative}` changed or was tampered");
            }
        }
    }
    capture.ensure_current(root)?;

    let manifest = ModalEigenManifestV2 {
        schema_version: MODAL_EIGEN_MANIFEST_SCHEMA_V2.into(),
        generation_id: capture.commit.generation_id.clone(),
        commit: serde_json::to_value(&capture.commit)?,
        owner: ModalEigenManifestOwner {
            session_id: context.identity.session_id.clone(),
            run_id: context.identity.run_id.clone(),
            step_id: context.identity.stage_id.clone(),
            stage_kind: producer.stage_kind.clone(),
            task_id: context.task_id.clone(),
            attempt_id: context.attempt_id.clone(),
            ownership_epoch: context.ownership_epoch,
            runtime_id: context.identity.runtime_id.clone(),
        },
        logical_bytes,
        unique_cas_bytes,
        member_count: members.len(),
        members,
        recovery,
    };
    let bytes = encode_modal_eigen_manifest_v2(&manifest)?;
    let output = StudyOutputPayload {
        port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
        case_id: context.case_id.clone(),
        codec_id: MODAL_EIGEN_MANIFEST_CODEC_ID.into(),
        codec_version: MODAL_EIGEN_MANIFEST_CODEC_VERSION.into(),
        bytes,
    };
    validate_manifest_v2_output(store, &output, context)?;
    Ok(output)
}

/// Validate a `modal_eigen_manifest@v2` output payload, its owner binding,
/// CAS existence/length of every unique member, and control JSON bindings.
pub(crate) fn validate_manifest_v2_output(
    store: &SessionStore,
    output: &StudyOutputPayload,
    context: &ModalManifestPublishContext,
) -> Result<ModalEigenManifestV2> {
    context.identity.validate()?;
    if output.port_id != MODAL_EIGEN_OUTPUT_PORT
        || output.case_id != context.case_id
        || output.codec_id != MODAL_EIGEN_MANIFEST_CODEC_ID
        || output.codec_version != MODAL_EIGEN_MANIFEST_CODEC_VERSION
    {
        bail!("modal completion has another output port, case, or codec");
    }
    let manifest = decode_modal_eigen_manifest_v2(&output.bytes)?;
    if manifest.owner.session_id != context.identity.session_id
        || manifest.owner.run_id != context.identity.run_id
        || manifest.owner.step_id != context.identity.stage_id
        || manifest.owner.task_id != context.task_id
        || manifest.owner.attempt_id != context.attempt_id
        || manifest.owner.ownership_epoch != context.ownership_epoch
        || manifest.owner.runtime_id != context.identity.runtime_id
    {
        bail!("modal manifest v2 owner differs from the exact task attempt");
    }

    let mut verified_refs = BTreeMap::new();
    for member in manifest.members.values() {
        if let Some(prev_len) = verified_refs.insert(member.object_ref.as_str(), member.byte_length)
        {
            if prev_len != member.byte_length {
                bail!("modal manifest v2 has conflicting byte_length for shared CAS object");
            }
            continue;
        }
        let actual_len = store
            .cas()
            .verified_length(&member.object_ref)?
            .with_context(|| {
                format!(
                    "modal manifest v2 member CAS object `{}` is missing",
                    member.object_ref
                )
            })?;
        if actual_len != member.byte_length {
            bail!(
                "modal manifest v2 member CAS object `{}` length mismatch: expected {}, found {}",
                member.object_ref,
                member.byte_length,
                actual_len
            );
        }
    }

    let max_meta = u64::try_from(MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES)?;
    validate_modal_members_for_plan(
        &context.identity,
        &context.samples,
        context.resolved_device.as_deref(),
        context.bdmm_basis,
        context.fem_bdmm_header.as_ref(),
        |relative| manifest.members.contains_key(relative),
        |relative| {
            let member = manifest
                .members
                .get(relative)
                .with_context(|| format!("missing required modal member `{relative}`"))?;
            if member.byte_length > max_meta {
                bail!("modal control member `{relative}` exceeds metadata read budget");
            }
            let bytes = store
                .cas()
                .get_bounded(&member.object_ref, max_meta)?
                .with_context(|| {
                    format!(
                        "modal control CAS object `{}` is missing",
                        member.object_ref
                    )
                })?;
            if u64::try_from(bytes.len())? != member.byte_length {
                bail!("modal control member `{relative}` byte length mismatch in CAS");
            }
            Ok(bytes)
        },
    )?;

    Ok(manifest)
}

fn validate_output(
    output: &StudyOutputPayload,
    prepared: &PreparedModalExecution,
) -> Result<ModalEigenBundle> {
    if output.port_id != MODAL_EIGEN_OUTPUT_PORT
        || output.case_id != prepared.case_id
        || output.codec_id != MODAL_EIGEN_BUNDLE_CODEC_ID
        || output.codec_version != MODAL_EIGEN_BUNDLE_CODEC_VERSION
    {
        bail!("modal completion has another output port, case, or codec");
    }
    let bundle = decode_modal_eigen_bundle(&output.bytes, MODAL_EIGEN_BUNDLE_MAX_BYTES)?;
    let identity = &prepared.identity;
    if bundle.run_id != identity.run_id || bundle.stage_id != identity.stage_id {
        bail!("modal result belongs to another run or stage");
    }
    let context = prepared.publish_context();
    validate_modal_members_for_plan(
        identity,
        &prepared.samples,
        Some(prepared.resolved_device.as_str()),
        context.bdmm_basis,
        prepared.fem_bdmm_header.as_ref(),
        |relative| bundle.payloads.contains_key(relative),
        |relative| {
            bundle
                .payloads
                .get(relative)
                .cloned()
                .with_context(|| format!("missing modal control member `{relative}`"))
        },
    )?;
    Ok(bundle)
}

pub(crate) fn restore_published_closure(
    output: &StudyOutputPayload,
    prepared: &PreparedModalExecution,
    destination: &Path,
) -> Result<GenerationCommit> {
    let bundle = validate_output(output, prepared)?;
    let expected: GenerationCommit = serde_json::from_slice(&bundle.commit_bytes)?;
    let owner = PublicationOwner {
        run_id: bundle.run_id,
        stage_id: bundle.stage_id,
        stage_kind: "eigenmodes".into(),
    };
    let actual = artifact_generation::publish_immutable(destination, Some(owner), bundle.payloads)?;
    if actual != expected {
        bail!("restored modal artifact generation differs from its accepted result");
    }
    Ok(actual)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modal_prepare_does_not_cap_output_by_2gib_or_memory_div_8_or_lease_storage_div_2() {
        const MIB: u64 = 1024 * 1024;
        const GIB: u64 = 1024 * MIB;
        let lease_storage_bytes: u64 = 7 * GIB;
        let lease_memory_bytes: u64 = 16 * GIB;
        assert_eq!(lease_memory_bytes / 8, 2 * GIB);
        assert_eq!(lease_storage_bytes / 2, (7 * GIB) / 2);

        let estimated = estimate_modal_generation_bytes(
            41_020,
            232_116,
            1,
            160,
            true,
            ModalStorageProfileIR::Qualification,
            true,
        );
        assert!(
            estimated > 4 * GIB,
            "160 modes on 41,020 nodes should estimate > 4 GiB, got {estimated}"
        );

        let required = modal_preflight_required_storage_bytes(estimated, estimated);
        let expected_headroom = (512 * MIB).max(estimated / 20);
        assert_eq!(required, estimated + estimated + expected_headroom);

        // Minimum headroom floor of 512 MiB applies when 5% of estimated is smaller.
        let small_required = modal_preflight_required_storage_bytes(1024, 1024);
        assert_eq!(small_required, 1024 + 1024 + 512 * MIB);

        // Lean scientific/visualization estimation is strictly smaller than qualification+legacy.
        let lean_estimated = estimate_modal_generation_bytes(
            41_020,
            232_116,
            1,
            160,
            true,
            ModalStorageProfileIR::Scientific,
            false,
        );
        assert!(lean_estimated < 1024 * MIB, "lean estimate {lean_estimated} should fit under 1 GiB");
        assert!(lean_estimated < estimated);

        // Preflight error formatting exposes exact estimated_bytes, required_free_storage_bytes,
        // available_bytes, and target path.
        let dir = tempfile::tempdir().unwrap();
        let err = preflight_storage_capacity(estimated, u64::MAX, dir.path())
            .unwrap_err()
            .to_string();
        assert!(err.contains(&format!("estimated_bytes={estimated}")), "{err}");
        assert!(
            err.contains(&format!("required_free_storage_bytes={}", u64::MAX)),
            "{err}"
        );
        assert!(err.contains("available_bytes="), "{err}");
        assert!(err.contains(&dir.path().display().to_string()), "{err}");

        // Same-filesystem (store, scratch, output) demands peak 3x generation + headroom
        // so ProjectStorageLease::publish_directory cannot hit ENOSPC after CAS ingest.
        let store_sub = dir.path().join("store");
        let scratch_sub = dir.path().join("scratch");
        let output_sub = dir.path().join("output");
        std::fs::create_dir_all(&store_sub).unwrap();
        std::fs::create_dir_all(&scratch_sub).unwrap();
        std::fs::create_dir_all(&output_sub).unwrap();
        let headroom = modal_preflight_headroom_bytes(lean_estimated);
        let grouped = aggregate_storage_demands_per_fs(
            &[
                (store_sub.as_path(), lean_estimated),
                (scratch_sub.as_path(), lean_estimated),
                (output_sub.as_path(), lean_estimated),
            ],
            headroom,
        )
        .unwrap();
        assert_eq!(grouped.len(), 1, "all three dirs share one filesystem");
        assert_eq!(
            grouped[0].1,
            lean_estimated
                .saturating_mul(3)
                .saturating_add(headroom),
            "peak same-FS budget must include scratch + CAS + publish_directory output copy + headroom"
        );

        // Modal output selection respects all_modes vs explicit mode indices.
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        if let fullmag_ir::StudyIR::TimeEvolution { dynamics, sampling, .. } = problem.study.clone() {
            let mut sampling_all = sampling.clone();
            sampling_all.outputs = vec![fullmag_ir::OutputIR::EigenMode {
                field: "mode".into(),
                all_modes: true,
                indices: Vec::new(),
                branches: Vec::new(),
                sample_selector: None,
                profile: fullmag_ir::ModalStorageProfileIR::Scientific,
                legacy_export: false,
            }];
            problem.study = fullmag_ir::StudyIR::Eigenmodes {
                dynamics: dynamics.clone(),
                operator: fullmag_ir::EigenOperatorConfigIR {
                    kind: fullmag_ir::EigenOperatorIR::Full2x2,
                    include_demag: true,
                },
                count: 160,
                target: fullmag_ir::EigenTargetIR::Lowest,
                equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
                k_sampling: None,
                bias_field_sweep: None,
                normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
                damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
                spin_wave_bc: Default::default(),
                magnetostatic_bc: Default::default(),
                mode_tracking: None,
                include_mechanics: false,
                equilibrium_mechanics: None,
                mechanical_damping_policy: None,
                sampling: sampling_all,
            };
            assert_eq!(modal_output_selection(&problem, 160), (160, true));

            if let fullmag_ir::StudyIR::Eigenmodes { sampling, .. } = &mut problem.study {
                sampling.outputs = vec![fullmag_ir::OutputIR::EigenMode {
                    field: "mode".into(),
                    all_modes: false,
                    indices: vec![0, 2, 5, 200],
                    branches: Vec::new(),
                    sample_selector: None,
                    profile: fullmag_ir::ModalStorageProfileIR::Scientific,
                    legacy_export: false,
                }];
            }
            assert_eq!(modal_output_selection(&problem, 160), (3, false));
        }
    }

    #[test]
    fn publish_streaming_manifest_v2_validates_k_path_and_rejects_tampering() {
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().join("store")).unwrap();
        let run_id = "run-modal-kpath";
        let step_id = "eigen";
        let task_id = "task-eigen";
        let attempt_id = "attempt-1";
        let epoch = 1_u64;
        let session_id = "sim-kpath";
        let runtime_id = "runtime:modal:attempt-1:epoch-1";
        let context = ModalManifestPublishContext {
            bdmm_basis: None,
            fem_bdmm_header: None,
            identity: FrequencyDomainArtifactIdentity::try_new(
                session_id,
                run_id,
                step_id,
                runtime_id,
            )
            .unwrap(),
            task_id: task_id.into(),
            attempt_id: attempt_id.into(),
            ownership_epoch: epoch,
            case_id: "default".into(),
            samples: vec![[0.0, 0.0, 0.0], [1.0e6, 0.0, 0.0]],
            resolved_device: Some("cpu".into()),
        };
        let owner = PublicationOwner {
            run_id: run_id.into(),
            stage_id: step_id.into(),
            stage_kind: "eigenmodes".into(),
        };

        let manifest_bytes = serde_json::to_vec(&json!({
            "schema_version": "frequency_domain_manifest.v1",
            "study_product": "modal_eigen",
            "scope_id": "scope:modal-eigen",
            "session_id": session_id,
            "run_id": run_id,
            "stage_id": step_id,
            "stage_kind": "eigenmodes",
            "runtime_id": runtime_id,
            "requested_execution": {
                "backend": "fem",
                "device": "cpu",
                "precision": "double",
                "operator": "full_2x2",
                "execution_mode": "strict",
            },
            "resolved_execution": {
                "device": "cpu",
            },
        }))
        .unwrap();
        let path_bytes = serde_json::to_vec(&json!({
            "schema_version": "eigen_path.v2",
            "samples": [
                {
                    "sample_index": 0,
                    "k_vector": [0.0, 0.0, 0.0],
                    "modes": [{"mode_index": 0, "residual_relative_l2": 1.0e-10}]
                },
                {
                    "sample_index": 1,
                    "k_vector": [1.0e6, 0.0, 0.0],
                    "modes": [{"mode_index": 0, "residual_relative_l2": 2.0e-10}]
                }
            ]
        }))
        .unwrap();
        let solver_bytes = br#"{"schema_version":"eigen_solver_diagnostics.v1"}"#.to_vec();
        let dispersion_bytes = b"sample_index,k_x,freq_hz\n0,0,1e9\n1,1e6,2e9\n".to_vec();

        // 1. Happy path for multi-k path + dispersion.csv.
        let kpath_root = dir.path().join("kpath");
        let commit = artifact_generation::publish_immutable(
            &kpath_root,
            Some(owner.clone()),
            vec![
                ("frequency_domain/manifest.v1.json".into(), manifest_bytes.clone()),
                ("eigen/diagnostics/solver.v1.json".into(), solver_bytes.clone()),
                ("eigen/path.json".into(), path_bytes.clone()),
                ("eigen/dispersion.csv".into(), dispersion_bytes.clone()),
                ("eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0".into(), vec![7_u8; 512]),
            ],
        )
        .unwrap();
        let output = publish_streaming_manifest_v2(&store, &context, &kpath_root, None).unwrap();
        let decoded = validate_manifest_v2_output(&store, &output, &context).unwrap();
        assert_eq!(decoded.generation_id, commit.generation_id);
        assert_eq!(decoded.member_count, 5);

        // 2. Tampering a binary member file on disk after generation.v2.json fails ingestion
        //    and leaves zero newly leaked CAS pins while preserving pre-existing pins.
        let preexisting_pin = store.cas().put(b"preexisting-active-pin").unwrap();
        let gen_hex = commit.generation_id.strip_prefix("sha256:").unwrap();
        let zarr_member = kpath_root
            .join("frequency_domain/generations")
            .join(gen_hex)
            .join("eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0");
        std::fs::write(&zarr_member, vec![9_u8; 512]).unwrap();
        let dir2 = tempfile::tempdir().unwrap();
        let isolated_store = SessionStore::open(dir2.path().join("store")).unwrap();
        let unrelated_pin = isolated_store.cas().put(b"other-op-active-pin").unwrap();
        let tamper_err = publish_streaming_manifest_v2(&isolated_store, &context, &kpath_root, None)
            .unwrap_err()
            .to_string();
        assert!(
            tamper_err.contains("mismatch") || tamper_err.contains("CAS"),
            "expected tamper rejection error, got: {tamper_err}"
        );
        let isolated_pins: std::collections::BTreeSet<String> =
            std::fs::read_dir(isolated_store.root().join("objects/pins"))
                .unwrap()
                .map(|entry| {
                    entry
                        .unwrap()
                        .file_name()
                        .into_string()
                        .unwrap()
                        .strip_suffix(".json")
                        .unwrap()
                        .to_owned()
                })
                .collect();
        assert_eq!(
            isolated_pins,
            std::collections::BTreeSet::from([unrelated_pin]),
            "mid-stream CAS ingestion failure must release newly created pins without stripping pre-existing pins"
        );
        assert!(store.root().join("objects/pins").join(format!("{preexisting_pin}.json")).exists());

        // 3. Legacy mutable generation.v1.json is rejected by v2 streaming publisher.
        let v1_root = dir.path().join("legacy-v1");
        std::fs::create_dir_all(v1_root.join("frequency_domain")).unwrap();
        std::fs::create_dir_all(v1_root.join("eigen/diagnostics")).unwrap();
        std::fs::write(v1_root.join("frequency_domain/manifest.v1.json"), &manifest_bytes).unwrap();
        std::fs::write(v1_root.join("eigen/diagnostics/solver.v1.json"), &solver_bytes).unwrap();
        std::fs::write(v1_root.join("eigen/path.json"), &path_bytes).unwrap();
        std::fs::write(v1_root.join("eigen/dispersion.csv"), &dispersion_bytes).unwrap();
        let v1_body = fullmag_session::frequency_domain_artifact_generation::GenerationBody {
            schema_version: fullmag_session::frequency_domain_artifact_generation::SCHEMA.into(),
            producer: Some(owner),
            members: BTreeMap::from([
                (
                    "frequency_domain/manifest.v1.json".into(),
                    fullmag_session::frequency_domain_artifact_generation::GenerationMember {
                        byte_length: manifest_bytes.len() as u64,
                        sha256: fullmag_session::frequency_domain_artifact_generation::digest(
                            &manifest_bytes,
                        ),
                    },
                ),
                (
                    "eigen/diagnostics/solver.v1.json".into(),
                    fullmag_session::frequency_domain_artifact_generation::GenerationMember {
                        byte_length: solver_bytes.len() as u64,
                        sha256: fullmag_session::frequency_domain_artifact_generation::digest(
                            &solver_bytes,
                        ),
                    },
                ),
                (
                    "eigen/path.json".into(),
                    fullmag_session::frequency_domain_artifact_generation::GenerationMember {
                        byte_length: path_bytes.len() as u64,
                        sha256: fullmag_session::frequency_domain_artifact_generation::digest(
                            &path_bytes,
                        ),
                    },
                ),
                (
                    "eigen/dispersion.csv".into(),
                    fullmag_session::frequency_domain_artifact_generation::GenerationMember {
                        byte_length: dispersion_bytes.len() as u64,
                        sha256: fullmag_session::frequency_domain_artifact_generation::digest(
                            &dispersion_bytes,
                        ),
                    },
                ),
            ]),
        };
        let v1_commit = GenerationCommit {
            generation_id: fullmag_session::frequency_domain_artifact_generation::generation_id(
                &v1_body,
            )
            .unwrap(),
            content: v1_body,
        };
        std::fs::write(
            v1_root.join(artifact_generation::COMMIT_PATH),
            serde_json::to_vec_pretty(&v1_commit).unwrap(),
        )
        .unwrap();
        let v1_err = publish_streaming_manifest_v2(&store, &context, &v1_root, None)
            .unwrap_err()
            .to_string();
        assert!(
            v1_err.contains("immutable"),
            "expected immutable generation requirement error, got: {v1_err}"
        );

        // 4. validate_manifest_v2_output rejects owner mismatch.
        let mut wrong_owner = context.clone();
        wrong_owner.attempt_id = "other-attempt".into();
        assert!(validate_manifest_v2_output(&store, &output, &wrong_owner).is_err());
    }

    #[test]
    fn preflight_estimate_reflects_profile_storage_reduction() {
        use fullmag_ir::ModalStorageProfileIR;
        const MIB: u64 = 1024 * 1024;

        let vis = estimate_modal_generation_bytes(
            41_020,
            232_116,
            1,
            160,
            true,
            ModalStorageProfileIR::Visualization,
            false,
        );
        let sci = estimate_modal_generation_bytes(
            41_020,
            232_116,
            1,
            160,
            true,
            ModalStorageProfileIR::Scientific,
            false,
        );
        let qual_false = estimate_modal_generation_bytes(
            41_020,
            232_116,
            1,
            160,
            true,
            ModalStorageProfileIR::Qualification,
            false,
        );
        let qual_true = estimate_modal_generation_bytes(
            41_020,
            232_116,
            1,
            160,
            true,
            ModalStorageProfileIR::Qualification,
            true,
        );
        let sci_legacy = estimate_modal_generation_bytes(
            41_020,
            232_116,
            1,
            160,
            true,
            ModalStorageProfileIR::Scientific,
            true,
        );
        let vis_legacy = estimate_modal_generation_bytes(
            41_020,
            232_116,
            1,
            160,
            true,
            ModalStorageProfileIR::Visualization,
            true,
        );
        let subset_sci = estimate_modal_generation_bytes(
            41_020,
            232_116,
            1,
            10,
            false,
            ModalStorageProfileIR::Scientific,
            false,
        );
        let zero_subset = estimate_modal_generation_bytes(
            41_020,
            232_116,
            1,
            0,
            false,
            ModalStorageProfileIR::Scientific,
            false,
        );

        eprintln!(
            "CoFeB benchmark estimates: vis={vis}, sci={sci}, qual_false={qual_false}, qual_true={qual_true}, sci_legacy={sci_legacy}"
        );
        assert!(vis < 500 * MIB, "vis={vis}");
        assert!(sci > vis && sci < 1_200 * MIB, "vis={vis}, sci={sci}");
        assert!(qual_true > 3_500 * MIB, "qual_true={qual_true}");
        assert!(qual_false > 3_500 * MIB, "qual_false={qual_false}");
        assert_eq!(qual_false, qual_true);
        assert!(sci_legacy > sci, "sci={sci}, sci_legacy={sci_legacy}");
        assert!(
            vis_legacy > vis && vis_legacy < sci_legacy,
            "vis={vis}, vis_legacy={vis_legacy}, sci_legacy={sci_legacy}"
        );
        assert!(subset_sci < sci, "subset_sci={subset_sci}, sci={sci}");
        assert_eq!(zero_subset, 64 * MIB);
    }

    #[test]
    fn modal_storage_profile_resolution_uses_highest_retention_and_or_legacy_export() {
        use fullmag_ir::{ModalStorageProfileIR, OutputIR};

        let eigen_mode = |profile: ModalStorageProfileIR, legacy_export: bool| OutputIR::EigenMode {
            field: "mode".into(),
            all_modes: true,
            indices: Vec::new(),
            branches: Vec::new(),
            sample_selector: None,
            profile,
            legacy_export,
        };

        assert_eq!(
            resolve_modal_storage_profile(&[]),
            (ModalStorageProfileIR::Scientific, false)
        );
        assert_eq!(
            resolve_modal_storage_profile(&[OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".into(),
                scope: None,
                fourier_projection: None,
            }]),
            (ModalStorageProfileIR::Scientific, false)
        );
        assert_eq!(
            resolve_modal_storage_profile(&[eigen_mode(ModalStorageProfileIR::Visualization, false)]),
            (ModalStorageProfileIR::Visualization, false)
        );
        assert_eq!(
            resolve_modal_storage_profile(&[
                eigen_mode(ModalStorageProfileIR::Visualization, false),
                eigen_mode(ModalStorageProfileIR::Qualification, false),
            ]),
            (ModalStorageProfileIR::Qualification, false)
        );
        assert_eq!(
            resolve_modal_storage_profile(&[
                eigen_mode(ModalStorageProfileIR::Visualization, true),
                eigen_mode(ModalStorageProfileIR::Scientific, false),
            ]),
            (ModalStorageProfileIR::Scientific, true)
        );
    }

    mod precertified_hydration_tests {
        use super::*;
        use crate::accepted_study_worker::AcceptedFemRuntime;
        use fullmag_application::{
            encode_fem_relax_stage_handoff, study_task_input_fingerprint,
            AcceptedPreparationReceipt, AcceptedRunPreparationSource, FemRelaxStageHandoffProducer,
            PreparationReceipt, ProjectId, ProjectSnapshot, RequestedExecution,
            RequestedResourceBudget, ResolvedInput, ResolvedStudyArtifact, ResourceBudget,
            ResourceKind, ResourceLease, RunSpecification, StudyId, StudyReference, TaskId,
            TaskRecord,
        };
        use fullmag_authoring::{StudyPlan, STUDY_PLAN_SCHEMA_VERSION};
        use fullmag_ir::ProblemIR;
        use fullmag_plan::{
            NativeFemMeshSpaceEvidence, PreparationMaterialization, PreparationPlanSource,
            StudyProblemCatalog, StudyProblemCatalogEntry,
        };
        use fullmag_runner::{
            fem_relax_equilibrium_identity_signatures, recomputed_fem_equilibrium_content_sha256,
            recomputed_fem_linearization_certificate_sha256, FemRelaxationProducerBuildIdentity,
            FemRelaxationProducerPayloadRef, FemRelaxationProducerPayloads,
            FemRelaxationProducerPlanSnapshot, FEM_RELAXATION_PRODUCER_PLAN_NAMESPACE_V1,
            FEM_RELAXATION_PRODUCER_PROVENANCE_V1,
        };
        use fullmag_session::{
            FmsRunCatalog, FmsRunIntent, FmsTaskCatalogEntry, FmsTaskLifecycle,
            FmsTaskPreparationReceipt, FmsTaskReadiness, FMS_RUN_CATALOG_SCHEMA,
        };
        use serde_json::json;

        fn complete_test_airbox_boundaries(mesh: &mut fullmag_ir::MeshIR) {
            let mut topology: BTreeMap<[u32; 3], Vec<bool>> = BTreeMap::new();
            for (index, element) in mesh.require_tet4_elements().unwrap().iter().enumerate() {
                let is_air = mesh.element_markers.get(index).copied().unwrap_or(1) == 0;
                for mut face in [
                    [element[0], element[1], element[2]],
                    [element[0], element[1], element[3]],
                    [element[0], element[2], element[3]],
                    [element[1], element[2], element[3]],
                ] {
                    face.sort_unstable();
                    topology.entry(face).or_default().push(is_air);
                }
            }
            let existing = mesh
                .require_tri3_boundary_faces()
                .unwrap()
                .iter()
                .map(|face| {
                    let mut key = *face;
                    key.sort_unstable();
                    key
                })
                .collect::<std::collections::BTreeSet<_>>();
            let mut next_marker = mesh.boundary_markers.iter().copied().max().unwrap_or(0) + 1;
            let outer_marker = next_marker;
            next_marker += 1;
            let magnetic_marker = next_marker;
            next_marker += 1;
            let interface_marker = next_marker;
            for (face, adjacent) in topology {
                if existing.contains(&face) {
                    continue;
                }
                let marker = match adjacent.as_slice() {
                    [is_air] if *is_air => outer_marker,
                    [is_air] if !*is_air => magnetic_marker,
                    [first, second] if first != second => interface_marker,
                    _ => continue,
                };
                mesh.push_tri3_facet(face).unwrap();
                mesh.boundary_markers.push(marker);
            }
        }

        fn build_shared_domain_mesh(node_shift_x: f64, swap_magnetic_cell_order: bool) -> fullmag_ir::MeshIR {
            let mag_tet = if swap_magnetic_cell_order {
                [1, 2, 0, 3]
            } else {
                [0, 1, 2, 3]
            };
            let mut mesh = fullmag_ir::MeshIR {
                quadratic_geometry: None,
                mesh_name: "strip_air_open".to_string(),
                nodes: vec![
                    [0.0 + node_shift_x, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [-2.0, -2.0, -2.0],
                    [2.0, -2.0, -2.0],
                    [-2.0, 2.0, -2.0],
                    [-2.0, -2.0, 2.0],
                ],
                cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![mag_tet, [4, 5, 6, 7]]),
                element_markers: vec![1, 0],
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![]),
                boundary_markers: vec![],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            };
            complete_test_airbox_boundaries(&mut mesh);
            mesh
        }

        fn shared_domain_base_problem(
            mesh: fullmag_ir::MeshIR,
            bias_field_t: Option<[f64; 3]>,
        ) -> ProblemIR {
            let mut ir = ProblemIR::bootstrap_example();
            ir.backend_policy.requested_backend = BackendTarget::Fem;
            ir.backend_policy.execution_precision = ExecutionPrecision::Double;
            ir.validation_profile.execution_mode = ExecutionMode::Strict;
            ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
                fdm: None,
                fem: Some(fullmag_ir::FemHintsIR {
                    geometry_order: None,
                    p2_formulation: None,
                    gpu_bb_preconditioner: None,
                    order: 1,
                    hmax: 2e-9,
                    mesh: Some("meshes/unit_tet.msh".to_string()),
                    demag_solver_policy: None,
                }),
                hybrid: None,
            });
            ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
                fdm_grid_assets: vec![],
                fem_mesh_assets: vec![],
                fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
                    mesh_source: Some("meshes/unit_tet.msh".to_string()),
                    mesh: Some(mesh),
                    region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                        geometry_name: "strip".to_string(),
                        marker: 1,
                    }],
                    object_region_markers: Vec::new(),
                    build_report: None,
                }),
            });
            ir.energy_terms = vec![
                fullmag_ir::EnergyTermIR::Exchange,
                fullmag_ir::EnergyTermIR::Demag {
                    realization: fullmag_ir::RequestedFemDemagIR::Auto,
                },
            ];
            if let Some(b) = bias_field_t {
                ir.energy_terms.push(fullmag_ir::EnergyTermIR::Zeeman { b });
            }
            ir
        }

        fn relax_producer_problem(
            mesh: fullmag_ir::MeshIR,
            bias_field_t: Option<[f64; 3]>,
        ) -> ProblemIR {
            let mut ir = shared_domain_base_problem(mesh, bias_field_t);
            ir.study = StudyIR::Relaxation {
                algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
                dynamics: Some(ir.study.dynamics().clone()),
                stop: fullmag_ir::RelaxStopIR {
                    torque_tolerance_apm: Some(1e-3),
                    energy_tolerance_j: Some(1e-12),
                    max_steps: Some(250),
                    max_relaxation_time_s: None,
                },
                sampling: ir.study.sampling().clone(),
                mechanics: None,
            };
            ir
        }

        fn standalone_eigen_problem(
            mesh: fullmag_ir::MeshIR,
            equilibrium: EquilibriumSourceIR,
            runtime_selection_device: Option<&str>,
            bias_field_t: Option<[f64; 3]>,
        ) -> ProblemIR {
            let mut ir = shared_domain_base_problem(mesh, bias_field_t);
            if let Some(dev) = runtime_selection_device {
                ir.problem_meta
                    .runtime_metadata
                    .insert("runtime_selection".into(), json!({ "device": dev }));
            }
            ir.study = StudyIR::Eigenmodes {
                dynamics: ir.study.dynamics().clone(),
                operator: fullmag_ir::EigenOperatorConfigIR {
                    kind: fullmag_ir::EigenOperatorIR::Full2x2,
                    include_demag: true,
                },
                count: 2,
                target: fullmag_ir::EigenTargetIR::FrequencyWindow {
                    frequency_min_hz: 0.0,
                    frequency_max_hz: 20.0e9,
                },
                equilibrium,
                k_sampling: Some(KSamplingIR::Single {
                    k_vector: [0.0, 0.0, 0.0],
                }),
                bias_field_sweep: None,
                normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
                damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
                spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
                magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0,
                mode_tracking: None,
                include_mechanics: false,
                equilibrium_mechanics: None,
                mechanical_damping_policy: None,
                sampling: fullmag_ir::SamplingIR {
                    table_autosave: None,
                    stage_autosave: None,
                    outputs: vec![
                        OutputIR::EigenSpectrum {
                            quantity: "eigenfrequency".to_string(),
                            scope: None,
                            fourier_projection: None,
                        },
                        OutputIR::EigenMode {
                            field: "mode".to_string(),
                            all_modes: true,
                            indices: vec![],
                            branches: vec![],
                            sample_selector: None,
                            profile: ModalStorageProfileIR::Scientific,
                            legacy_export: false,
                        },
                    ],
                },
            };
            ir
        }

        fn native_fem_evidence_for_mesh(
            mesh: &fullmag_ir::MeshIR,
            fe_order: u32,
        ) -> NativeFemMeshSpaceEvidence {
            let fp = |hex: char| format!("sha256:{}", hex.to_string().repeat(64));
            NativeFemMeshSpaceEvidence {
                abi_version: fullmag_plan::preparation::NATIVE_FEM_MESH_SPACE_ABI_VERSION,
                producer_id: fullmag_plan::preparation::NATIVE_FEM_MESH_SPACE_PRODUCER_ID.into(),
                schema_version: fullmag_plan::preparation::NATIVE_FEM_MESH_SPACE_SCHEMA_VERSION
                    .into(),
                producer_version: fullmag_plan::preparation::NATIVE_FEM_MESH_SPACE_PRODUCER_VERSION
                    .into(),
                mesh_matches_canonical_input: true,
                canonical_mesh_fingerprint: mesh.topology_fingerprint_v6(),
                topology_fingerprint: fp('8'),
                marker_map_fingerprint: fp('9'),
                quality_fingerprint: fp('a'),
                space_fingerprint: fp('b'),
                mesh_dimension: 3,
                fe_family: "H1".into(),
                fe_order,
                node_count: mesh.nodes.len() as u64,
                cell_count: mesh.cells.types.len() as u64,
                boundary_element_count: mesh.facets.len() as u64,
                local_dof_count: mesh.nodes.len() as u64,
                true_dof_count: mesh.nodes.len() as u64,
                quality_sample_count: 4,
                invalid_cell_count: 0,
                min_jacobian_determinant: 1.0e-27,
                max_jacobian_determinant: 2.0e-27,
            }
        }

        fn framed_sha256(namespace: &str, bytes: &[u8]) -> String {
            let mut preimage = Vec::new();
            preimage.extend_from_slice(namespace.as_bytes());
            preimage.push(0);
            preimage.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            preimage.extend_from_slice(bytes);
            prefixed_sha256_bytes(&preimage)
        }

        struct ProducerBundleArtifacts {
            fmmrhl01_bytes: Vec<u8>,
            handoff_bundle: FemRelaxStageHandoff,
            equilibrium_m0: Vec<[f64; 3]>,
            equilibrium_artifact_v7: Value,
            equilibrium_artifact_sha256: String,
            linearization_state_v6: Value,
            linearization_state_sha256: String,
            certified_fields_sha256: String,
            recomputed_cert_sha256: String,
            material_sig: String,
            physics_sig: String,
            boundary_sig: String,
        }

        const PRECERTIFIED_TEST_STACK_BYTES: usize = 32 * 1024 * 1024;

        fn run_with_large_stack<F>(test_name: &str, f: F)
        where
            F: FnOnce() + Send + 'static,
        {
            std::thread::Builder::new()
                .name(format!("precertified-{test_name}"))
                .stack_size(PRECERTIFIED_TEST_STACK_BYTES)
                .spawn(f)
                .expect("spawn large-stack precertified hydration test thread")
                .join()
                .expect("precertified hydration test thread panicked");
        }

        #[inline(never)]
        fn build_producer_relax_bundle(
            mesh: fullmag_ir::MeshIR,
            bias_field_t: Option<[f64; 3]>,
            completion: StageCompletionIR,
            producer_resource_id: &str,
            producer_notes: Vec<String>,
        ) -> ProducerBundleArtifacts {
            let relax_ir = relax_producer_problem(mesh, bias_field_t);
            let mut relax_plan = fullmag_plan::plan(&relax_ir).unwrap();
            relax_plan.provenance.notes.extend(producer_notes);
            let BackendPlanIR::Fem(ref source_fem) = relax_plan.backend_plan else {
                panic!("expected FEM relax plan");
            };
            let source_mesh = FemMeshPayload::from(source_fem);
            let node_count = source_mesh.nodes.len();
            let equilibrium_m0 = vec![[1.0, 0.0, 0.0]; node_count];
            let zeros = vec![[0.0, 0.0, 0.0]; node_count];
            let h_ext = vec![source_fem.external_field.unwrap_or([0.0; 3]); node_count];
            let accepted_fields = CertifiedFemEquilibriumFields::from_fields(
                zeros.clone(),
                zeros.clone(),
                h_ext.clone(),
                h_ext,
                vec![0.0; node_count],
            )
            .unwrap();
            let certified_fields = accepted_fields.clone();
            let sigs = fem_relax_equilibrium_identity_signatures(source_fem).unwrap();
            let mut cert = RecomputedFemLinearizationCertificateV1 {
                schema_version: "RecomputedFemLinearizationCertificate.v1".into(),
                status: "matched".into(),
                recompute_provider: "native_fem_final_state_refresh.v1".into(),
                node_count,
                equilibrium_content_sha256: recomputed_fem_equilibrium_content_sha256(
                    &equilibrium_m0,
                ),
                mesh_topology_sha256: fullmag_runner::fem_mesh_topology_fingerprint(&source_mesh),
                equilibrium_material_signature: sigs[0].clone(),
                equilibrium_static_physics_signature: sigs[1].clone(),
                equilibrium_boundary_signature: sigs[2].clone(),
                accepted_fields_content_sha256: accepted_fields.content_sha256.clone(),
                recomputed_fields_content_sha256: certified_fields.content_sha256.clone(),
                max_h_ex_difference_a_per_m: 0.0,
                max_h_demag_difference_a_per_m: 0.0,
                max_h_ext_difference_a_per_m: 0.0,
                max_h_anisotropy_difference_a_per_m: None,
                max_h_mtj_difference_a_per_m: None,
                max_h_eff_difference_a_per_m: 0.0,
                max_phi_difference_a: 0.0,
                field_absolute_tolerance_a_per_m: 1.0e-6,
                field_relative_tolerance: 1.0e-8,
                phi_absolute_tolerance_a: 1.0e-12,
                content_sha256: String::new(),
            };
            cert.content_sha256 = recomputed_fem_linearization_certificate_sha256(&cert).unwrap();

            let accepted_fields_json = serde_json::to_vec(&accepted_fields).unwrap();
            let certified_fields_json = serde_json::to_vec_pretty(&certified_fields).unwrap();
            let cert_json = serde_json::to_vec_pretty(&cert).unwrap();
            let (certified_path, cert_path) =
                CertifiedFemEquilibriumFields::artifact_paths_for_material(&source_fem.material);
            let accepted_path =
                CertifiedFemEquilibriumFields::accepted_artifact_path_for_material(
                    &source_fem.material,
                );
            let source_plan_bytes = serde_json::to_vec(source_fem).unwrap();
            let source_run_id = "run-local-relax-producer";
            let source_stage_id = "relax-point-0001";
            let provenance = FemRelaxationProducerProvenance {
                schema_version: FEM_RELAXATION_PRODUCER_PROVENANCE_V1.into(),
                source_run_id: source_run_id.into(),
                source_stage_id: source_stage_id.into(),
                source_stage_kind: "relaxation".into(),
                producer_build_identity: FemRelaxationProducerBuildIdentity {
                    built_at_utc: "2026-12-15T00:00:00Z".into(),
                    git_commit: "microlab-precertified-test".into(),
                    worktree_state: "clean".into(),
                    source_snapshot_sha256: "a".repeat(64),
                },
                producer_plan_snapshot: FemRelaxationProducerPlanSnapshot {
                    namespace: FEM_RELAXATION_PRODUCER_PLAN_NAMESPACE_V1.into(),
                    encoding: "utf-8-json-bytes".into(),
                    preimage_json: String::from_utf8(source_plan_bytes.clone()).unwrap(),
                    raw_sha256: prefixed_sha256_bytes(&source_plan_bytes),
                    framed_sha256: framed_sha256(
                        FEM_RELAXATION_PRODUCER_PLAN_NAMESPACE_V1,
                        &source_plan_bytes,
                    ),
                },
                source_mesh_topology_sha256: cert.mesh_topology_sha256.clone(),
                equilibrium_content_sha256: cert.equilibrium_content_sha256.clone(),
                equilibrium_material_signature: sigs[0].clone(),
                equilibrium_static_physics_signature: sigs[1].clone(),
                equilibrium_boundary_signature: sigs[2].clone(),
                payloads: FemRelaxationProducerPayloads {
                    accepted_fields: FemRelaxationProducerPayloadRef {
                        path: accepted_path.into(),
                        schema_version: accepted_fields.schema_version.clone(),
                        raw_bytes_sha256: prefixed_sha256_bytes(&accepted_fields_json),
                        content_sha256: accepted_fields.content_sha256.clone(),
                    },
                    certified_fields: FemRelaxationProducerPayloadRef {
                        path: certified_path.into(),
                        schema_version: certified_fields.schema_version.clone(),
                        raw_bytes_sha256: prefixed_sha256_bytes(&certified_fields_json),
                        content_sha256: certified_fields.content_sha256.clone(),
                    },
                    recomputed_certificate: FemRelaxationProducerPayloadRef {
                        path: cert_path.into(),
                        schema_version: cert.schema_version.clone(),
                        raw_bytes_sha256: prefixed_sha256_bytes(&cert_json),
                        content_sha256: cert.content_sha256.clone(),
                    },
                },
                cross_build_policy: "same_source_snapshot_required".into(),
            };
            let producer_provenance_json = serde_json::to_vec_pretty(&provenance).unwrap();
            let handoff_bundle = FemRelaxStageHandoff {
                producer: FemRelaxStageHandoffProducer {
                    run_id: source_run_id.into(),
                    step_id: source_stage_id.into(),
                    task_id: "task-local-relax-1".into(),
                    attempt_id: "attempt-local-relax-1".into(),
                    ownership_epoch: 1,
                    resource_id: producer_resource_id.into(),
                    lease_token_sha256: prefixed_sha256_bytes(b"producer-lease-token"),
                },
                source_run_id: source_run_id.into(),
                source_stage_id: source_stage_id.into(),
                source_stage_kind: "relaxation".into(),
                prepared_execution_plan_json: serde_json::to_vec(&relax_plan).unwrap(),
                relax_completion_json: serde_json::to_vec(&completion).unwrap(),
                equilibrium_m0_json: serde_json::to_vec(&equilibrium_m0).unwrap(),
                lane_evidence_json: None,
                accepted_fields_json,
                certified_fields_json,
                linearization_certificate_json: cert_json,
                producer_provenance_json,
            };
            let fmmrhl01_bytes =
                encode_fem_relax_stage_handoff(&handoff_bundle, FEM_RELAX_STAGE_HANDOFF_MAX_BYTES)
                    .unwrap();

            let completion_sha = canonical_json_prefixed_sha256("completion", &completion).unwrap();
            let stop_reason_val = completion
                .reason
                .map(|r| serde_json::to_value(r).unwrap())
                .unwrap_or(json!("torque"));
            let metric_kind_val = completion
                .metric
                .map(|m| serde_json::to_value(m).unwrap())
                .unwrap_or(json!("max_torque_apm"));
            let mut eq_v7 = json!({
                "schema_version": "equilibrium_artifact.v7",
                "accepted_for_linearization": completion.converged,
                "acceptance_certificate": {
                    "criterion": "torque",
                    "status": completion.status,
                    "converged": completion.converged,
                    "stop_reason": stop_reason_val,
                    "metric_kind": metric_kind_val,
                    "unit": "A/m",
                    "metric_value": completion.metric_value.unwrap_or(5.0e-5),
                    "threshold": completion.threshold.unwrap_or(1.0e-4),
                    "completion_sha256": completion_sha,
                },
                "completion_sha256": completion_sha,
                "producer_run_id": source_run_id,
                "mesh_signature": source_fem.mesh.topology_fingerprint_v6(),
                "material_signature": sigs[0],
                "physics_signature": sigs[1],
                "boundary_signature": sigs[2],
                "static_demag_signature": prefixed_sha256_bytes(b"static-demag-v7"),
                "m0": equilibrium_m0,
                "h_eff0_a_per_m": certified_fields.h_eff_a_per_m,
                "h_demag0_a_per_m": certified_fields.h_demag_a_per_m,
                "phi0_requirement": "required_for_restart_or_provenance",
                "phi0_a": certified_fields.phi_a,
            });
            let eq_sha = canonical_json_prefixed_sha256("equilibrium_artifact.v7", &eq_v7).unwrap();
            let eq_id = format!(
                "equilibrium_artifact.v7:{}",
                eq_sha.strip_prefix("sha256:").unwrap()
            );
            eq_v7["content_sha256"] = json!(eq_sha);
            eq_v7["equilibrium_id"] = json!(eq_id);

            let mut lin_v6 = json!({
                "schema_version": "LinearizationState.v6",
                "source_equilibrium_artifact": eq_sha,
                "source_equilibrium_id": eq_id,
                "operator_dictionary": "FrequencyOperatorDictionary.v1",
                "accepted_for_frequency_operator": true,
                "mesh_signature": source_fem.mesh.topology_fingerprint_v6(),
                "material_signature": sigs[0],
                "physics_signature": sigs[1],
                "boundary_signature": sigs[2],
            });
            let lin_sha = canonical_json_prefixed_sha256("LinearizationState.v6", &lin_v6).unwrap();
            let lin_id = format!(
                "LinearizationState.v6:{}",
                lin_sha.strip_prefix("sha256:").unwrap()
            );
            lin_v6["content_sha256"] = json!(lin_sha);
            lin_v6["linearization_state_id"] = json!(lin_id);

            ProducerBundleArtifacts {
                fmmrhl01_bytes,
                handoff_bundle,
                equilibrium_m0,
                equilibrium_artifact_v7: eq_v7,
                equilibrium_artifact_sha256: eq_sha,
                linearization_state_v6: lin_v6,
                linearization_state_sha256: lin_sha,
                certified_fields_sha256: certified_fields.content_sha256,
                recomputed_cert_sha256: cert.content_sha256,
                material_sig: sigs[0].clone(),
                physics_sig: sigs[1].clone(),
                boundary_sig: sigs[2].clone(),
            }
        }

        fn converged_completion() -> StageCompletionIR {
            StageCompletionIR {
                status: "completed".into(),
                converged: true,
                reason: Some(StageStopReason::Torque),
                metric: Some(StageMetricKind::MaxTorqueApm),
                metric_name: Some("max_torque_apm".into()),
                metric_value: Some(5.0e-5),
                threshold: Some(1.0e-4),
            }
        }

        fn budget_exhausted_completion(reason: StageStopReason) -> StageCompletionIR {
            let metric = match reason {
                StageStopReason::MaxSteps => StageMetricKind::Steps,
                _ => StageMetricKind::RelaxationTimeS,
            };
            StageCompletionIR {
                status: "completed".into(),
                converged: false,
                reason: Some(reason),
                metric: Some(metric),
                metric_name: None,
                metric_value: Some(250.0),
                threshold: Some(250.0),
            }
        }

        #[inline(never)]
        #[allow(clippy::too_many_arguments)]
        fn setup_standalone_eigen_worker_step(
            store: &SessionStore,
            session_id: &str,
            eigen_problem: ProblemIR,
            study_inputs_json: Value,
            requested_device: &str,
            resolved_gpu: bool,
            resolved_inputs: BTreeMap<String, ResolvedInput>,
        ) -> (
            AcceptedStudySnapshot,
            AcceptedWorkerStep,
            fullmag_authoring::StudyStep,
            AcceptedFemRuntime,
            FrequencyDomainArtifactIdentity,
        ) {
            let step_id = "eigen";
            let study: StudyPlan = serde_json::from_value(json!({
                "schema_version": STUDY_PLAN_SCHEMA_VERSION,
                "study_id": "standalone-microlab-eigen",
                "revision": 1,
                "steps": [{
                    "step_id": step_id,
                    "label": step_id,
                    "kind": {"kind": "primitive", "stage_kind": "eigenmodes"},
                    "model": {"model_id": "m", "version": "v1"},
                    "solver_config": {"preset_id": "s", "version": "v1"},
                    "discretization": {"recipe_id": "d", "version": "v1"},
                    "execution_profile": {"profile_id": "e", "version": "v1"},
                    "inputs": study_inputs_json,
                    "outputs": [{"port_id": MODAL_EIGEN_OUTPUT_PORT, "data_kind": "artifact"}],
                    "acceptance": {"kind": "any"},
                    "acquisition": "exclusive",
                    "completion_dependencies": []
                }]
            }))
            .unwrap();
            let catalog = StudyProblemCatalog::from_entries(
                &study,
                vec![StudyProblemCatalogEntry::from_step(
                    &study.steps[0],
                    eigen_problem.clone(),
                )],
            )
            .unwrap();
            let definition_ref = store.cas().put(b"{}").unwrap();
            let study_ref = store
                .cas()
                .put(&study.canonical_json_bytes().unwrap())
                .unwrap();
            let catalog_ref = store
                .cas()
                .put(&fullmag_session::canonical_json_bytes(
                    &serde_json::to_value(&catalog).unwrap(),
                ))
                .unwrap();
            let gpu_mem = if requested_device == "gpu" {
                256 * 1024 * 1024
            } else {
                0
            };
            let specification = RunSpecification::new(
                ProjectSnapshot {
                    project_id: ProjectId::new(),
                    definition_revision: 1,
                    definition_sha256: definition_ref.clone(),
                },
                StudyReference {
                    study_id: StudyId::parse("standalone-microlab-eigen").unwrap(),
                    plan_version: STUDY_PLAN_SCHEMA_VERSION.into(),
                    plan_sha256: study_ref.clone(),
                },
                catalog_ref.clone(),
                json!({
                    "live_workspace": {
                        "api_instance_id": "microlab-worker-1",
                        "session_id": session_id,
                        "session_epoch": 1,
                        "scene_revision": 1,
                    }
                }),
                RequestedExecution {
                    backend: "fem".into(),
                    device: requested_device.into(),
                    precision: "double".into(),
                    mode: "strict".into(),
                    minimum_resources: Some(RequestedResourceBudget {
                        cpu_millis: 1000,
                        memory_bytes: 512 * 1024 * 1024,
                        gpu_memory_bytes: gpu_mem,
                        storage_bytes: 512 * 1024 * 1024,
                    }),
                },
            );
            let run_id = specification.run_id.as_str().to_owned();
            let mut intent = FmsRunIntent::new(
                &run_id,
                "standalone-microlab-eigen-fixture",
                serde_json::to_value(&specification).unwrap(),
            );
            intent.definition_object_ref = Some(definition_ref);
            intent.study_object_ref = Some(study_ref);
            intent.study_catalog_object_ref = Some(catalog_ref);
            store.commit_run_intent(&intent).unwrap();

            let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
                store,
                &specification.run_id,
                &specification.snapshot.project_id,
            )
            .unwrap();
            let lowered = &accepted.lowered.steps[0];
            let plan = lowered.execution_plan.clone().unwrap();
            let BackendPlanIR::FemEigen(ref fem_eigen) = plan.backend_plan else {
                panic!("expected FemEigen plan");
            };

            let mut task = TaskRecord::new(
                specification.run_id.clone(),
                study_task_input_fingerprint(&specification, lowered).unwrap(),
            )
            .unwrap();
            task.task_id =
                TaskId::parse(fullmag_session::task_id_for_study_step(&run_id, step_id).unwrap())
                    .unwrap();
            task.queue().unwrap();
            let claim = task
                .claim(
                    ResourceLease::new(
                        if resolved_gpu { "gpu-0" } else { "cpu-0" },
                        if resolved_gpu {
                            ResourceKind::Gpu
                        } else {
                            ResourceKind::Cpu
                        },
                        ResourceBudget {
                            cpu_millis: 1000,
                            memory_bytes: 512 * 1024 * 1024,
                            gpu_memory_bytes: if resolved_gpu { 256 * 1024 * 1024 } else { 0 },
                            storage_bytes: 512 * 1024 * 1024,
                        },
                    )
                    .unwrap(),
                )
                .unwrap();

            store
                .commit_run_catalog(&FmsRunCatalog {
                    schema_version: FMS_RUN_CATALOG_SCHEMA.into(),
                    run_id: run_id.clone(),
                    revision: 1,
                    updated_at: chrono::Utc::now(),
                    tasks: vec![FmsTaskCatalogEntry {
                        task_id: task.task_id.as_str().into(),
                        input_fingerprint: task.input_fingerprint.clone(),
                        lifecycle: FmsTaskLifecycle::Accepted,
                        readiness: FmsTaskReadiness::Blocked {
                            reason: fullmag_session::FMS_TASK_AWAITING_PREPARATION_REASON.into(),
                        },
                        observation: None,
                        attempt_id: Some(claim.attempt_id.as_str().into()),
                        ownership_epoch: Some(claim.ownership_epoch.value()),
                        resolved_input_fingerprint: None,
                        artifact_ids: vec![],
                        resource_id: Some(claim.lease.resource_id.clone()),
                        coordinator_watermark: None,
                        coordinator_genesis: None,
                    }],
                })
                .unwrap();

            // Build native FEM mesh/space preparation receipt bound to the exact
            // accepted ProblemIR (works for RelaxedInitialState, Artifact, and Provided).
            let native = native_fem_evidence_for_mesh(&fem_eigen.mesh, fem_eigen.fe_order);
            let problem_fp = format!(
                "sha256:{}",
                fullmag_session::canonical_json_sha256(
                    &serde_json::to_value(&eigen_problem).unwrap()
                )
            );
            let accepted_source = AcceptedRunPreparationSource::for_study_step(
                &specification,
                step_id,
                problem_fp.clone(),
            )
            .unwrap();
            let plan_source = PreparationPlanSource::accepted_run_step(
                accepted_source.run_id.as_str(),
                accepted_source.specification_fingerprint.clone(),
                step_id,
            )
            .unwrap();
            let normalized_plan = normalize_eigen_plan_for_handoff_binding(&plan).unwrap();
            let materialization =
                PreparationMaterialization::from_fem_eigen_execution_plan_for_accepted_run(
                    problem_fp,
                    plan_source,
                    BackendTarget::Fem,
                    &normalized_plan,
                    format!("sha256:{}", "c".repeat(64)),
                    format!("sha256:{}", "d".repeat(64)),
                    &native,
                )
                .unwrap();
            let preparation = PreparationReceipt::ready_for_accepted_run(
                format!("prep-{}", claim.task_id.as_str()),
                materialization.plan,
                materialization.certificates,
                Vec::new(),
                &specification,
                step_id,
            )
            .unwrap();

            store
                .commit_task_preparation_receipt(
                    &FmsTaskPreparationReceipt::new(
                        &run_id,
                        step_id,
                        task.input_fingerprint.clone(),
                        preparation.preparation_id.clone(),
                        preparation.plan_fingerprint.clone(),
                        AcceptedPreparationReceipt::Solver(preparation.clone())
                            .payload()
                            .unwrap(),
                    )
                    .unwrap(),
                )
                .unwrap();

            store
                .commit_run_catalog(&FmsRunCatalog {
                    schema_version: FMS_RUN_CATALOG_SCHEMA.into(),
                    run_id: run_id.clone(),
                    revision: 2,
                    updated_at: chrono::Utc::now(),
                    tasks: vec![FmsTaskCatalogEntry {
                        task_id: task.task_id.as_str().into(),
                        input_fingerprint: task.input_fingerprint.clone(),
                        lifecycle: FmsTaskLifecycle::Accepted,
                        readiness: FmsTaskReadiness::Ready,
                        observation: None,
                        attempt_id: Some(claim.attempt_id.as_str().into()),
                        ownership_epoch: Some(claim.ownership_epoch.value()),
                        resolved_input_fingerprint: None,
                        artifact_ids: vec![],
                        resource_id: Some(claim.lease.resource_id.clone()),
                        coordinator_watermark: None,
                        coordinator_genesis: None,
                    }],
                })
                .unwrap();

            let resolved_task_input = task
                .resolved_study_input(
                    &claim,
                    &specification,
                    lowered,
                    &eigen_problem,
                    &preparation,
                    resolved_inputs,
                )
                .unwrap();
            let worker_step = AcceptedWorkerStep {
                claim: claim.clone(),
                step_id: step_id.into(),
                study_inputs: study.steps[0].inputs.clone(),
                initial_state_overlay: None,
                problem: eigen_problem,
                execution_plan: plan,
                until_seconds: None,
                resolved_input: resolved_task_input,
            };
            let runtime = AcceptedFemRuntime {
                resolved_device: if resolved_gpu {
                    "gpu".into()
                } else {
                    "cpu".into()
                },
                gpu_uuid: resolved_gpu.then(|| "GPU-11111111-2222-3333-4444-555555555555".into()),
            };
            let identity = FrequencyDomainArtifactIdentity::try_new(
                session_id,
                &run_id,
                step_id,
                format!(
                    "runtime:modal:{}:epoch-{}",
                    claim.attempt_id.as_str(),
                    claim.ownership_epoch.value()
                ),
            )
            .unwrap();
            (
                accepted,
                worker_step,
                study.steps[0].clone(),
                runtime,
                identity,
            )
        }

        #[test]
        fn precertified_pinned_fmmrhl01_hydrates_standalone_fem_eigen_and_preserves_auto_and_gpu_provenance()
        {
            run_with_large_stack("pinned-fmmrhl01", precertified_pinned_fmmrhl01_inner);
        }

        #[inline(never)]
        fn precertified_pinned_fmmrhl01_inner() {
            let dir = tempfile::tempdir().unwrap();
            let store = SessionStore::open(dir.path().join("store")).unwrap();
            let mesh = build_shared_domain_mesh(0.0, false);
            let bundle = build_producer_relax_bundle(
                mesh.clone(),
                Some([0.05, 0.0, 0.0]),
                converged_completion(),
                "gpu-relax-0",
                vec!["requested_device=auto".into()],
            );
            let cas_hex = store.cas().put(&bundle.fmmrhl01_bytes).unwrap();

            // 1. Standalone FemEigen with requested_execution.device = "auto" (no runtime_selection
            //    override) resolved onto CPU lease preserves `auto` on BOTH producer and consumer!
            let eigen_auto = standalone_eigen_problem(
                mesh.clone(),
                EquilibriumSourceIR::RelaxedInitialState,
                None,
                Some([0.05, 0.0, 0.0]),
            );
            let mut resolved_inputs = BTreeMap::new();
            resolved_inputs.insert(
                FEM_RELAX_STAGE_HANDOFF_PORT_ID.into(),
                ResolvedInput {
                    source: "precertified-relax-0".into(),
                    content_sha256: cas_hex.clone(),
                    study_artifact: Some(ResolvedStudyArtifact {
                        artifact_id: "precertified-relax-0".into(),
                        object_ref: cas_hex.clone(),
                        data_kind: "artifact".into(),
                        codec_id: FEM_RELAX_STAGE_HANDOFF_CODEC_ID.into(),
                        codec_version: FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION.into(),
                    }),
                },
            );
            let (accepted, step, study_step, runtime, identity) =
                setup_standalone_eigen_worker_step(
                    &store,
                    "sim-pinned-auto",
                    eigen_auto,
                    json!([{
                        "port_id": FEM_RELAX_STAGE_HANDOFF_PORT_ID,
                        "data_kind": "artifact",
                        "required": true,
                        "source": {
                            "kind": "pinned_artifact",
                            "artifact_id": "precertified-relax-0",
                            "content_sha256": cas_hex,
                        }
                    }]),
                    "auto",
                    false,
                    resolved_inputs,
                );
            let prepared = prepare(
                &store,
                &accepted,
                &step,
                &study_step,
                "default",
                &runtime,
                identity,
            )
            .unwrap();
            assert_eq!(prepared.requested_device(), "auto");
            assert_eq!(prepared.resolved_device(), "cpu");
            let prov = prepared
                .hydration_provenance()
                .expect("standalone hydration must record provenance");
            assert_eq!(prov.source_kind, "pinned_cas_artifact");
            assert!(prov.converged);
            assert_eq!(prov.stop_reason, Some(StageStopReason::Torque));
            assert_eq!(prov.producer_execution.requested_execution.device, "auto");
            assert_eq!(prov.producer_execution.resolved_execution.device, "gpu");
            assert_eq!(prov.consumer_execution.requested_execution.device, "auto");
            assert_eq!(prov.consumer_execution.resolved_execution.device, "cpu");
            assert_eq!(
                prov.digests.equilibrium_artifact_sha256,
                bundle.certified_fields_sha256
            );
            assert_eq!(
                prov.digests.linearization_state_sha256,
                bundle.recomputed_cert_sha256
            );
            let BackendPlanIR::FemEigen(ref bound_eigen) = prepared.plan.backend_plan else {
                panic!("expected bound FemEigen plan");
            };
            assert_eq!(bound_eigen.equilibrium_magnetization, bundle.equilibrium_m0);

            // 2. Standalone GPU FemEigen with requested="gpu" -> resolved="gpu" succeeds,
            //    while a CPU lease for requested="gpu" fails closed without fallback!
            let store_gpu = SessionStore::open(dir.path().join("store-gpu")).unwrap();
            let cas_hex_gpu = store_gpu.cas().put(&bundle.fmmrhl01_bytes).unwrap();
            let eigen_gpu = standalone_eigen_problem(
                mesh.clone(),
                EquilibriumSourceIR::RelaxedInitialState,
                Some("gpu"),
                Some([0.05, 0.0, 0.0]),
            );
            let (accepted_gpu, step_gpu, study_step_gpu, runtime_gpu, identity_gpu) =
                setup_standalone_eigen_worker_step(
                    &store_gpu,
                    "sim-pinned-gpu",
                    eigen_gpu,
                    json!([{
                        "port_id": FEM_RELAX_STAGE_HANDOFF_PORT_ID,
                        "data_kind": "artifact",
                        "required": true,
                        "source": {
                            "kind": "pinned_artifact",
                            "artifact_id": "precertified-relax-gpu",
                            "content_sha256": cas_hex_gpu,
                        }
                    }]),
                    "gpu",
                    true,
                    BTreeMap::new(),
                );
            let prepared_gpu = prepare(
                &store_gpu,
                &accepted_gpu,
                &step_gpu,
                &study_step_gpu,
                "default",
                &runtime_gpu,
                identity_gpu.clone(),
            )
            .unwrap();
            assert_eq!(prepared_gpu.requested_device(), "gpu");
            assert_eq!(prepared_gpu.resolved_device(), "gpu");
            assert_eq!(
                prepared_gpu
                    .hydration_provenance()
                    .unwrap()
                    .consumer_execution
                    .resolved_execution
                    .device,
                "gpu"
            );

            // Attempt silent GPU -> CPU fallback with a CPU runtime lease: MUST fail closed!
            let cpu_fallback_runtime = AcceptedFemRuntime {
                resolved_device: "cpu".into(),
                gpu_uuid: None,
            };
            let fallback_err = prepare(
                &store_gpu,
                &accepted_gpu,
                &step_gpu,
                &study_step_gpu,
                "default",
                &cpu_fallback_runtime,
                identity_gpu,
            )
            .err()
            .unwrap()
            .to_string();
            assert!(
                fallback_err.contains("matching CPU or GPU lease"),
                "expected strict GPU->CPU lease rejection, got: {fallback_err}"
            );
        }

        #[test]
        fn uploaded_session_workspace_equilibrium_bundles_hydrate_standalone_artifact_and_reject_escape_or_bare_m0()
        {
            run_with_large_stack(
                "uploaded-session-workspace",
                uploaded_session_workspace_equilibrium_bundles_inner,
            );
        }

        #[inline(never)]
        fn uploaded_session_workspace_equilibrium_bundles_inner() {
            let dir = tempfile::tempdir().unwrap();
            let store = SessionStore::open(dir.path().join("store")).unwrap();
            let session_id = "sim-microlab-upload-01";
            let session_dir = dir
                .path()
                .join("sessions")
                .join(modal_session_folder_key(session_id));
            std::fs::create_dir_all(&session_dir).unwrap();

            let mesh = build_shared_domain_mesh(0.0, false);
            let bundle = build_producer_relax_bundle(
                mesh.clone(),
                Some([0.08, 0.0, 0.0]),
                converged_completion(),
                "cpu-relax-0",
                vec![],
            );

            // A. Upload FMMRHL01 binary bundle (`point_01/relax_handoff.fmrhl`) into `<session_dir>`
            //    as `/v2/sessions/current/files/upload` does, and hydrate via EquilibriumSourceIR::Artifact.
            let point_dir = session_dir.join("point_01");
            std::fs::create_dir_all(&point_dir).unwrap();
            let uploaded_fmrhl_path = point_dir.join("relax_handoff.fmrhl");
            std::fs::write(&uploaded_fmrhl_path, &bundle.fmmrhl01_bytes).unwrap();

            let eigen_rel = standalone_eigen_problem(
                mesh.clone(),
                EquilibriumSourceIR::Artifact {
                    path: "point_01/relax_handoff.fmrhl".into(),
                },
                Some("cpu"),
                Some([0.08, 0.0, 0.0]),
            );
            let (accepted_rel, step_rel, study_step_rel, runtime_rel, identity_rel) =
                setup_standalone_eigen_worker_step(
                    &store,
                    session_id,
                    eigen_rel,
                    json!([]),
                    "cpu",
                    false,
                    BTreeMap::new(),
                );
            let prepared_rel = prepare(
                &store,
                &accepted_rel,
                &step_rel,
                &study_step_rel,
                "default",
                &runtime_rel,
                identity_rel,
            )
            .unwrap();
            assert_eq!(
                prepared_rel.hydration_provenance().unwrap().source_kind,
                "uploaded_session_workspace"
            );

            // B. Upload `equilibrium_source="artifact"` JSON files (`equilibrium_artifact.v7.json`
            //    + `linearization_state.v6.json` + exact Relax producer certificate sidecars)
            //    without any FMMRHL01 binary file, referenced via confined absolute path!
            let store_art = SessionStore::open(dir.path().join("store-art")).unwrap();
            let art_dir = session_dir.join("artifact_v7_dir");
            std::fs::create_dir_all(&art_dir).unwrap();
            let eq_v7_path = art_dir.join("equilibrium_artifact.v7.json");
            std::fs::write(
                &eq_v7_path,
                serde_json::to_vec_pretty(&bundle.equilibrium_artifact_v7).unwrap(),
            )
            .unwrap();
            std::fs::write(
                art_dir.join("linearization_state.v6.json"),
                serde_json::to_vec_pretty(&bundle.linearization_state_v6).unwrap(),
            )
            .unwrap();
            std::fs::write(
                art_dir.join("accepted_fem_equilibrium_fields.v1.json"),
                &bundle.handoff_bundle.accepted_fields_json,
            )
            .unwrap();
            std::fs::write(
                art_dir.join("certified_fem_equilibrium_fields.v1.json"),
                &bundle.handoff_bundle.certified_fields_json,
            )
            .unwrap();
            std::fs::write(
                art_dir.join("recomputed_fem_linearization_certificate.v1.json"),
                &bundle.handoff_bundle.linearization_certificate_json,
            )
            .unwrap();
            std::fs::write(
                art_dir.join("producer_provenance.v1.json"),
                &bundle.handoff_bundle.producer_provenance_json,
            )
            .unwrap();

            let eigen_art = standalone_eigen_problem(
                mesh.clone(),
                EquilibriumSourceIR::Artifact {
                    path: eq_v7_path.to_string_lossy().into_owned(),
                },
                Some("cpu"),
                Some([0.08, 0.0, 0.0]),
            );
            let (accepted_art, step_art, study_step_art, runtime_art, identity_art) =
                setup_standalone_eigen_worker_step(
                    &store_art,
                    session_id,
                    eigen_art,
                    json!([]),
                    "cpu",
                    false,
                    BTreeMap::new(),
                );
            let prepared_art = prepare(
                &store_art,
                &accepted_art,
                &step_art,
                &study_step_art,
                "default",
                &runtime_art,
                identity_art,
            )
            .unwrap();
            let art_prov = prepared_art.hydration_provenance().unwrap();
            assert_eq!(
                art_prov.digests.equilibrium_artifact_sha256,
                bundle.equilibrium_artifact_sha256
            );
            assert_eq!(
                art_prov.digests.linearization_state_sha256,
                bundle.linearization_state_sha256
            );

            // C. Reject bare uncertified `EquilibriumSourceIR::Provided` m0 without certificate!
            let store_bare = SessionStore::open(dir.path().join("store-bare")).unwrap();
            let eigen_bare = standalone_eigen_problem(
                mesh.clone(),
                EquilibriumSourceIR::Provided,
                Some("cpu"),
                Some([0.08, 0.0, 0.0]),
            );
            let (accepted_bare, step_bare, study_step_bare, runtime_bare, identity_bare) =
                setup_standalone_eigen_worker_step(
                    &store_bare,
                    session_id,
                    eigen_bare,
                    json!([]),
                    "cpu",
                    false,
                    BTreeMap::new(),
                );
            let bare_err = prepare(
                &store_bare,
                &accepted_bare,
                &step_bare,
                &study_step_bare,
                "default",
                &runtime_bare,
                identity_bare,
            )
            .err()
            .unwrap()
            .to_string();
            assert!(
                bare_err.contains("uncertified_provided_equilibrium"),
                "expected uncertified Provided m0 rejection, got: {bare_err}"
            );

            // D. Reject raw JSON m0 vector array uploaded into `<session_dir>`!
            let raw_m0_file = session_dir.join("raw_m0.json");
            std::fs::write(
                &raw_m0_file,
                serde_json::to_vec(&bundle.equilibrium_m0).unwrap(),
            )
            .unwrap();
            let store_raw = SessionStore::open(dir.path().join("store-raw")).unwrap();
            let eigen_raw = standalone_eigen_problem(
                mesh.clone(),
                EquilibriumSourceIR::Artifact {
                    path: "raw_m0.json".into(),
                },
                Some("cpu"),
                Some([0.08, 0.0, 0.0]),
            );
            let (accepted_raw, step_raw, study_step_raw, runtime_raw, identity_raw) =
                setup_standalone_eigen_worker_step(
                    &store_raw,
                    session_id,
                    eigen_raw,
                    json!([]),
                    "cpu",
                    false,
                    BTreeMap::new(),
                );
            let raw_err = format!(
                "{:#}",
                prepare(
                    &store_raw,
                    &accepted_raw,
                    &step_raw,
                    &study_step_raw,
                    "default",
                    &runtime_raw,
                    identity_raw,
                )
                .err()
                .unwrap()
            );
            assert!(
                raw_err.contains("uncertified_equilibrium_payload"),
                "expected raw m0 vector array rejection, got: {raw_err}"
            );

            // E. Reject path outside `<session_dir>` (e.g. outside or belonging to another session)!
            let outside_path = dir.path().join("outside_handoff.fmrhl");
            std::fs::write(&outside_path, &bundle.fmmrhl01_bytes).unwrap();
            let store_escape = SessionStore::open(dir.path().join("store-escape")).unwrap();
            let eigen_escape = standalone_eigen_problem(
                mesh,
                EquilibriumSourceIR::Artifact {
                    path: outside_path.to_string_lossy().into_owned(),
                },
                Some("cpu"),
                Some([0.08, 0.0, 0.0]),
            );
            let (accepted_esc, step_esc, study_step_esc, runtime_esc, identity_esc) =
                setup_standalone_eigen_worker_step(
                    &store_escape,
                    session_id,
                    eigen_escape,
                    json!([]),
                    "cpu",
                    false,
                    BTreeMap::new(),
                );
            let esc_err = prepare(
                &store_escape,
                &accepted_esc,
                &step_esc,
                &study_step_esc,
                "default",
                &runtime_esc,
                identity_esc,
            )
            .err()
            .unwrap()
            .to_string();
            assert!(
                esc_err.contains("outside the isolated session workspace"),
                "expected session workspace confinement failure, got: {esc_err}"
            );
        }

        #[test]
        fn precertified_handoff_rejects_unconverged_budget_exhaustion_unless_force_requested() {
            run_with_large_stack(
                "budget-exhaustion",
                precertified_handoff_rejects_unconverged_budget_exhaustion_inner,
            );
        }

        #[inline(never)]
        fn precertified_handoff_rejects_unconverged_budget_exhaustion_inner() {
            let dir = tempfile::tempdir().unwrap();
            let mesh = build_shared_domain_mesh(0.0, false);

            for reason in [
                StageStopReason::MaxSteps,
                StageStopReason::MaxPseudotime,
                StageStopReason::MaxPhysicalTime,
            ] {
                let store =
                    SessionStore::open(dir.path().join(format!("store-{reason:?}"))).unwrap();
                let unconverged_bundle = build_producer_relax_bundle(
                    mesh.clone(),
                    Some([0.05, 0.0, 0.0]),
                    budget_exhausted_completion(reason),
                    "cpu-relax-0",
                    vec![],
                );
                let cas_hex = store.cas().put(&unconverged_bundle.fmmrhl01_bytes).unwrap();
                let eigen = standalone_eigen_problem(
                    mesh.clone(),
                    EquilibriumSourceIR::RelaxedInitialState,
                    Some("cpu"),
                    Some([0.05, 0.0, 0.0]),
                );
                let (accepted, step, study_step, runtime, identity) =
                    setup_standalone_eigen_worker_step(
                        &store,
                        "sim-unconverged",
                        eigen,
                        json!([{
                            "port_id": FEM_RELAX_STAGE_HANDOFF_PORT_ID,
                            "data_kind": "artifact",
                            "required": true,
                            "source": {
                                "kind": "pinned_artifact",
                                "artifact_id": "unconverged-relax",
                                "content_sha256": cas_hex,
                            }
                        }]),
                        "cpu",
                        false,
                        BTreeMap::new(),
                    );
                let err = prepare(
                    &store,
                    &accepted,
                    &step,
                    &study_step,
                    "default",
                    &runtime,
                    identity,
                )
                .err()
                .expect("unconverged budget exhaustion must fail closed");
                let formatted = format!("{err:#}");
                assert!(
                    err.chain()
                        .any(|cause| cause.is::<PrecertifiedRelaxHandoffBudgetExhausted>()),
                    "expected PrecertifiedRelaxHandoffBudgetExhausted cause, got: {formatted}"
                );
                assert!(
                    formatted.contains("RelaxHandoffBudgetExhausted"),
                    "expected RelaxHandoffBudgetExhausted diagnostic, got: {formatted}"
                );
            }

            // Explicit diagnostic `modal_equilibrium_acceptance = "force"` accepts the
            // non-converged handoff and records `converged = false` + `stop_reason = MaxSteps`.
            let store_force = SessionStore::open(dir.path().join("store-force")).unwrap();
            let forced_bundle = build_producer_relax_bundle(
                mesh.clone(),
                Some([0.05, 0.0, 0.0]),
                budget_exhausted_completion(StageStopReason::MaxSteps),
                "cpu-relax-0",
                vec![],
            );
            let cas_hex_force = store_force
                .cas()
                .put(&forced_bundle.fmmrhl01_bytes)
                .unwrap();
            let mut eigen_force = standalone_eigen_problem(
                mesh,
                EquilibriumSourceIR::RelaxedInitialState,
                Some("cpu"),
                Some([0.05, 0.0, 0.0]),
            );
            eigen_force.problem_meta.runtime_metadata.insert(
                "modal_equilibrium_acceptance".into(),
                json!("force"),
            );
            let (accepted_f, step_f, study_step_f, runtime_f, identity_f) =
                setup_standalone_eigen_worker_step(
                    &store_force,
                    "sim-forced",
                    eigen_force,
                    json!([{
                        "port_id": FEM_RELAX_STAGE_HANDOFF_PORT_ID,
                        "data_kind": "artifact",
                        "required": true,
                        "source": {
                            "kind": "pinned_artifact",
                            "artifact_id": "forced-relax",
                            "content_sha256": cas_hex_force,
                        }
                    }]),
                    "cpu",
                    false,
                    BTreeMap::new(),
                );
            let prepared_force = prepare(
                &store_force,
                &accepted_f,
                &step_f,
                &study_step_f,
                "default",
                &runtime_f,
                identity_f,
            )
            .unwrap();
            let prov = prepared_force.hydration_provenance().unwrap();
            assert_eq!(prov.acceptance_policy, ModalEquilibriumAcceptancePolicy::Force);
            assert!(!prov.converged);
            assert_eq!(prov.stop_reason, Some(StageStopReason::MaxSteps));
        }

        #[test]
        fn precertified_handoff_rejects_mesh_node_indexing_operator_and_certificate_sha256_mismatches()
        {
            run_with_large_stack(
                "digest-mismatches",
                precertified_handoff_rejects_mismatches_inner,
            );
        }

        #[inline(never)]
        fn precertified_handoff_rejects_mismatches_inner() {
            let dir = tempfile::tempdir().unwrap();
            let producer_mesh = build_shared_domain_mesh(0.0, false);
            let bundle = build_producer_relax_bundle(
                producer_mesh.clone(),
                Some([0.05, 0.0, 0.0]),
                converged_completion(),
                "cpu-relax-0",
                vec![],
            );

            // 1. Same 8-node count, 1 coordinate perturbed by 1e-6 -> mesh_content_sha256 mismatch!
            let store_mesh_mismatch =
                SessionStore::open(dir.path().join("store-mesh-mismatch")).unwrap();
            let cas_hex_1 = store_mesh_mismatch
                .cas()
                .put(&bundle.fmmrhl01_bytes)
                .unwrap();
            let perturbed_mesh = build_shared_domain_mesh(1.0e-6, false);
            assert_eq!(producer_mesh.nodes.len(), perturbed_mesh.nodes.len());
            let eigen_perturbed = standalone_eigen_problem(
                perturbed_mesh,
                EquilibriumSourceIR::RelaxedInitialState,
                Some("cpu"),
                Some([0.05, 0.0, 0.0]),
            );
            let (acc_1, step_1, sstep_1, rt_1, id_1) = setup_standalone_eigen_worker_step(
                &store_mesh_mismatch,
                "sim-mesh-mismatch",
                eigen_perturbed,
                json!([{
                    "port_id": FEM_RELAX_STAGE_HANDOFF_PORT_ID,
                    "data_kind": "artifact",
                    "required": true,
                    "source": {
                        "kind": "pinned_artifact",
                        "artifact_id": "relax-1",
                        "content_sha256": cas_hex_1,
                    }
                }]),
                "cpu",
                false,
                BTreeMap::new(),
            );
            let err_1 = format!(
                "{:#}",
                prepare(&store_mesh_mismatch, &acc_1, &step_1, &sstep_1, "default", &rt_1, id_1)
                    .err()
                    .expect("perturbed mesh with identical node_count must fail closed")
            );
            assert!(
                err_1.contains("mesh_content_sha256 mismatch"),
                "expected mesh_content_sha256 mismatch, got: {err_1}"
            );

            // 2. Same 8 node coordinates, permuted element node indexing -> mesh/node_indexing mismatch!
            let store_idx_mismatch =
                SessionStore::open(dir.path().join("store-idx-mismatch")).unwrap();
            let cas_hex_2 = store_idx_mismatch
                .cas()
                .put(&bundle.fmmrhl01_bytes)
                .unwrap();
            let reindexed_mesh = build_shared_domain_mesh(0.0, true);
            assert_eq!(producer_mesh.nodes, reindexed_mesh.nodes);
            assert_ne!(
                compute_modal_node_indexing_sha256(&FemMeshPayload::from(
                    match &fullmag_plan::plan(&relax_producer_problem(
                        producer_mesh.clone(),
                        Some([0.05, 0.0, 0.0]),
                    ))
                    .unwrap()
                    .backend_plan
                    {
                        BackendPlanIR::Fem(fem) => fem,
                        _ => unreachable!(),
                    }
                ))
                .unwrap(),
                compute_modal_node_indexing_sha256(&FemMeshPayload::from(
                    match &fullmag_plan::plan(&relax_producer_problem(
                        reindexed_mesh.clone(),
                        Some([0.05, 0.0, 0.0]),
                    ))
                    .unwrap()
                    .backend_plan
                    {
                        BackendPlanIR::Fem(fem) => fem,
                        _ => unreachable!(),
                    }
                ))
                .unwrap()
            );
            let eigen_reindexed = standalone_eigen_problem(
                reindexed_mesh,
                EquilibriumSourceIR::RelaxedInitialState,
                Some("cpu"),
                Some([0.05, 0.0, 0.0]),
            );
            let (acc_2, step_2, sstep_2, rt_2, id_2) = setup_standalone_eigen_worker_step(
                &store_idx_mismatch,
                "sim-idx-mismatch",
                eigen_reindexed,
                json!([{
                    "port_id": FEM_RELAX_STAGE_HANDOFF_PORT_ID,
                    "data_kind": "artifact",
                    "required": true,
                    "source": {
                        "kind": "pinned_artifact",
                        "artifact_id": "relax-2",
                        "content_sha256": cas_hex_2,
                    }
                }]),
                "cpu",
                false,
                BTreeMap::new(),
            );
            let err_2 = format!(
                "{:#}",
                prepare(&store_idx_mismatch, &acc_2, &step_2, &sstep_2, "default", &rt_2, id_2)
                    .err()
                    .expect("permuted node indexing must fail closed")
            );
            assert!(
                err_2.contains("mesh_content_sha256 mismatch")
                    || err_2.contains("node_indexing_sha256 mismatch"),
                "expected mesh/node_indexing digest mismatch, got: {err_2}"
            );

            // 3. Same mesh, different static external bias field B_ext (0.05 T vs 0.12 T) ->
            //    static physics / operator signature mismatch!
            let store_op_mismatch =
                SessionStore::open(dir.path().join("store-op-mismatch")).unwrap();
            let cas_hex_3 = store_op_mismatch
                .cas()
                .put(&bundle.fmmrhl01_bytes)
                .unwrap();
            let eigen_wrong_b = standalone_eigen_problem(
                producer_mesh.clone(),
                EquilibriumSourceIR::RelaxedInitialState,
                Some("cpu"),
                Some([0.12, 0.0, 0.0]),
            );
            let (acc_3, step_3, sstep_3, rt_3, id_3) = setup_standalone_eigen_worker_step(
                &store_op_mismatch,
                "sim-op-mismatch",
                eigen_wrong_b,
                json!([{
                    "port_id": FEM_RELAX_STAGE_HANDOFF_PORT_ID,
                    "data_kind": "artifact",
                    "required": true,
                    "source": {
                        "kind": "pinned_artifact",
                        "artifact_id": "relax-3",
                        "content_sha256": cas_hex_3,
                    }
                }]),
                "cpu",
                false,
                BTreeMap::new(),
            );
            let err_3 = format!(
                "{:#}",
                prepare(&store_op_mismatch, &acc_3, &step_3, &sstep_3, "default", &rt_3, id_3)
                    .err()
                    .expect("mismatched external bias field B_ext must fail closed")
            );
            assert!(
                err_3.contains("equilibrium_static_physics_signature_mismatch"),
                "expected static physics signature rejection, got: {err_3}"
            );

            // 4. `FemEquilibriumCertificateV1` envelope: valid hydration succeeds, while tampering
            //    `operator_input_signature_sha256`, `equilibrium_artifact_sha256`,
            //    `linearization_state_sha256`, or producer `gpu -> cpu` provenance fails closed!
            let eigen_valid = standalone_eigen_problem(
                producer_mesh,
                EquilibriumSourceIR::RelaxedInitialState,
                Some("cpu"),
                Some([0.05, 0.0, 0.0]),
            );
            let valid_plan = fullmag_plan::plan(&eigen_valid).unwrap();
            let BackendPlanIR::FemEigen(ref valid_fem_eigen) = valid_plan.backend_plan else {
                unreachable!()
            };
            let valid_mesh_payload = FemMeshPayload::from(valid_fem_eigen);
            let eq_content_sha = format!(
                "sha256:{}",
                {
                    // Exact `AcceptedFemRelaxStageHandoff.m0.v1` digest computed by the verified handoff
                    let mut h = Sha256::new();
                    h.update(b"AcceptedFemRelaxStageHandoff.m0.v1\0");
                    h.update((bundle.equilibrium_m0.len() as u64).to_le_bytes());
                    for vec3 in &bundle.equilibrium_m0 {
                        for c in vec3 {
                            h.update(c.to_bits().to_le_bytes());
                        }
                    }
                    format!("{:x}", h.finalize())
                }
            );
            let valid_op_sig = compute_modal_operator_input_signature_sha256(
                valid_fem_eigen,
                &valid_mesh_payload,
                &eq_content_sha,
                &bundle.certified_fields_sha256,
                &bundle.material_sig,
                &bundle.physics_sig,
                &bundle.boundary_sig,
            )
            .unwrap();
            let base_cert = FemEquilibriumCertificateV1 {
                schema_version: FEM_EQUILIBRIUM_CERTIFICATE_SCHEMA_V1.into(),
                producer_execution: ModalExecutionLaneProvenance {
                    requested_execution: ExecutionIntentDescriptor {
                        backend: "fem".into(),
                        device: "auto".into(),
                        precision: "double".into(),
                        mode: "strict".into(),
                    },
                    resolved_execution: ResolvedExecutionDescriptor {
                        backend: "fem".into(),
                        device: "cpu".into(),
                        precision: "double".into(),
                        mode: "strict".into(),
                        engine: "fem_cpu_native".into(),
                    },
                },
                digests: HydratedEquilibriumCertificateDigests {
                    equilibrium_artifact_sha256: bundle.equilibrium_artifact_sha256.clone(),
                    linearization_state_sha256: bundle.linearization_state_sha256.clone(),
                    operator_input_signature_sha256: valid_op_sig,
                    mesh_content_sha256: compute_modal_mesh_content_sha256(&valid_mesh_payload),
                    node_indexing_sha256: compute_modal_node_indexing_sha256(&valid_mesh_payload)
                        .unwrap(),
                    part_registry_sha256: compute_modal_part_registry_sha256(&valid_mesh_payload)
                        .unwrap(),
                },
                equilibrium_artifact: Some(bundle.equilibrium_artifact_v7.clone()),
                equilibrium_artifact_path: None,
                linearization_state: Some(bundle.linearization_state_v6.clone()),
                linearization_state_path: None,
                operator_input_signature: None,
                relax_handoff_base64: Some(BASE64_STANDARD.encode(&bundle.fmmrhl01_bytes)),
                relax_handoff_path: None,
                relax_handoff_sha256: Some(prefixed_sha256_bytes(&bundle.fmmrhl01_bytes)),
            };

            let run_cert_case = |label: &str, cert: &FemEquilibriumCertificateV1| -> Result<()> {
                let st = SessionStore::open(dir.path().join(format!("store-cert-{label}"))).unwrap();
                let cert_bytes = serde_json::to_vec(cert).unwrap();
                let hex = st.cas().put(&cert_bytes).unwrap();
                let (acc, stp, sstp, rt, id) = setup_standalone_eigen_worker_step(
                    &st,
                    "sim-cert-case",
                    eigen_valid.clone(),
                    json!([{
                        "port_id": FEM_EQUILIBRIUM_CERTIFICATE_PORT_ID,
                        "data_kind": "artifact",
                        "required": true,
                        "source": {
                            "kind": "pinned_artifact",
                            "artifact_id": "cert-case",
                            "content_sha256": hex,
                        }
                    }]),
                    "cpu",
                    false,
                    BTreeMap::new(),
                );
                prepare(&st, &acc, &stp, &sstp, "default", &rt, id).map(|_| ())
            };

            run_cert_case("valid", &base_cert).expect("valid FemEquilibriumCertificateV1 must pass");

            let bogus_sha = format!("sha256:{}", "f".repeat(64));

            let mut bad_op = base_cert.clone();
            bad_op.digests.operator_input_signature_sha256 = bogus_sha.clone();
            let err_op = format!("{:#}", run_cert_case("bad-op", &bad_op).unwrap_err());
            assert!(err_op.contains("operator_input_signature_sha256 mismatch"), "{err_op}");

            let mut bad_eq = base_cert.clone();
            bad_eq.digests.equilibrium_artifact_sha256 = bogus_sha.clone();
            let err_eq = format!("{:#}", run_cert_case("bad-eq", &bad_eq).unwrap_err());
            assert!(err_eq.contains("equilibrium_artifact_sha256 mismatch"), "{err_eq}");

            let mut bad_lin = base_cert.clone();
            bad_lin.digests.linearization_state_sha256 = bogus_sha.clone();
            let err_lin = format!("{:#}", run_cert_case("bad-lin", &bad_lin).unwrap_err());
            assert!(err_lin.contains("linearization_state_sha256 mismatch"), "{err_lin}");

            let mut bad_idx = base_cert.clone();
            bad_idx.digests.node_indexing_sha256 = bogus_sha;
            let err_idx = format!("{:#}", run_cert_case("bad-idx", &bad_idx).unwrap_err());
            assert!(err_idx.contains("node_indexing_sha256 mismatch"), "{err_idx}");

            let mut bad_lane = base_cert;
            bad_lane.producer_execution.requested_execution.device = "gpu".into();
            bad_lane.producer_execution.resolved_execution.device = "cpu".into();
            let err_lane = format!("{:#}", run_cert_case("bad-lane", &bad_lane).unwrap_err());
            assert!(err_lane.contains("execution lane violation"), "{err_lane}");
        }
    }
}
