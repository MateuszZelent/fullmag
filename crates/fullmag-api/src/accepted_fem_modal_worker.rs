//! Accepted FEM CPU modal adapter. The accepted worker owns scheduling and leases.

use anyhow::{bail, Context, Result};
use fullmag_application::{
    decode_modal_eigen_bundle, encode_modal_eigen_bundle, ModalEigenBundle, PreparationBinding,
    MODAL_EIGEN_BUNDLE_CODEC_ID, MODAL_EIGEN_BUNDLE_CODEC_VERSION, MODAL_EIGEN_BUNDLE_MAX_BYTES,
    MODAL_EIGEN_OUTPUT_PORT,
};
use fullmag_authoring::{StudyOutputPort, StudyPortDataKind};
use fullmag_ir::{BackendTarget, KSamplingIR};
use fullmag_runner::artifact_generation::{self, GenerationCommit, PublicationOwner};
use fullmag_runner::eigen::{expand_k_sampling, FrequencyDomainArtifactIdentity};
use fullmag_runner::{RunStatus, StageFemMeshAsset, StepAction};
use fullmag_runtime_control::{AcceptedStudySnapshot, AcceptedWorkerStep, StudyOutputPayload};
use fullmag_session::SessionStore;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct PreparedModalExecution {
    pub(crate) problem: fullmag_ir::ProblemIR,
    plan: fullmag_ir::ExecutionPlanIR,
    mesh: StageFemMeshAsset,
    pub(crate) identity: FrequencyDomainArtifactIdentity,
    relax_handoff: fullmag_runner::AcceptedFemRelaxStageHandoff,
    case_id: String,
    samples: Vec<[f64; 3]>,
    max_bytes: usize,
    pub(crate) storage_bytes: u64,
    pub(crate) required_free_storage_bytes: u64,
}

impl PreparedModalExecution {
    pub(crate) fn sample_count(&self) -> usize {
        self.samples.len()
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
        || request.mode != "strict"
    {
        bail!("accepted FEM modal execution requires strict FP64 FEM and a matching CPU or GPU lease");
    }
    identity.validate()?;
    let preparation = accepted.read_task_preparation_receipt(store, step.claim.task_id.as_str())?;
    if PreparationBinding::from_receipt(&preparation)? != step.resolved_input.preparation {
        bail!("modal worker preparation differs from the accepted input binding");
    }
    let declared_plan = &step.execution_plan;
    let eigen =
        fullmag_plan::accepted_fem_eigen_preparation_plan(BackendTarget::Fem, declared_plan)
            .context("validate the accepted FEM CPU modal plan")?;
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
    let samples = expand_k_sampling(eigen.k_sampling.as_ref())
        .map_err(anyhow::Error::msg)?
        .into_iter()
        .map(|sample| sample.k_vector)
        .collect();
    let (plan, relax_handoff) = crate::accepted_relax_equilibrium::prepare_modal_handoff(
        store,
        accepted,
        step,
        declared_plan,
    )
    .context("bind exact accepted Relax-to-Eigen equilibrium")?;
    let mut problem = step.problem.clone();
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
    let resolved = fullmag_runner::resolve_planned_runtime_engine(&problem, &plan)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if resolved.backend_family != "fem_eigen" || resolved.accelerator != runtime.resolved_device {
        bail!("accepted modal runtime no longer matches the planned FEM modal backend");
    }
    let mesh = StageFemMeshAsset::build_from_backend_plan(&plan.backend_plan)
        .context("accepted modal plan is missing the exact stage mesh identity")?;
    let storage_bytes = step.claim.lease.budget.storage_bytes;
    let max_bytes =
        usize::try_from((storage_bytes / 2).min(step.claim.lease.budget.memory_bytes / 8))
            .unwrap_or(usize::MAX)
            .min(MODAL_EIGEN_BUNDLE_MAX_BYTES);
    if max_bytes == 0 {
        bail!("accepted modal execution has no bounded artifact budget");
    }
    Ok(PreparedModalExecution {
        problem,
        plan,
        mesh,
        identity,
        relax_handoff,
        case_id: case_id.into(),
        samples,
        max_bytes,
        storage_bytes,
        required_free_storage_bytes: (max_bytes as u64).saturating_mul(2),
    })
}

pub(crate) fn execute(
    prepared: &PreparedModalExecution,
    root: &Path,
    interrupted: Option<&AtomicBool>,
) -> Result<Option<StudyOutputPayload>> {
    let result = fullmag_runner::run_planned_problem_with_callback_and_artifact_identity(
        &prepared.problem,
        &prepared.plan,
        Some(&prepared.mesh.identity),
        0.0,
        root,
        1,
        Some(&prepared.relax_handoff),
        |_| {
            if interrupted.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                StepAction::Stop
            } else {
                StepAction::Continue
            }
        },
        &prepared.identity,
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
    .context("execute exact accepted FEM modal path")?;
    if result.status == RunStatus::Cancelled
        || interrupted.is_some_and(|flag| flag.load(Ordering::Acquire))
    {
        return Ok(None);
    }
    if result.status != RunStatus::Completed {
        bail!("native modal solve did not complete");
    }
    let bytes = capture_bundle(root, prepared.max_bytes)?;
    let output = StudyOutputPayload {
        port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
        case_id: prepared.case_id.clone(),
        codec_id: MODAL_EIGEN_BUNDLE_CODEC_ID.into(),
        codec_version: MODAL_EIGEN_BUNDLE_CODEC_VERSION.into(),
        bytes,
    };
    validate_output(&output, prepared)?;
    Ok(Some(output))
}

fn capture_bundle(root: &Path, max_bytes: usize) -> Result<Vec<u8>> {
    let capture = artifact_generation::capture(root)?
        .context("completed FEM modal solver has no artifact generation")?;
    if !capture.is_immutable() {
        bail!("accepted FEM modal execution requires an immutable artifact generation");
    }
    let commit = serde_json::to_vec_pretty(&capture.commit)?;
    let mut used = commit
        .len()
        .checked_add(20)
        .context("modal bundle size overflow")?;
    let mut family_bytes: BTreeMap<String, usize> = BTreeMap::new();
    for (path, member) in &capture.commit.content.members {
        let entry_bytes = usize::try_from(member.byte_length).context("modal bundle size overflow")?;
        used = used
            .checked_add(path.len() + 10)
            .and_then(|total| total.checked_add(entry_bytes))
            .context("modal bundle size overflow")?;
        let family = {
            let mut parts = path.split('/');
            match (parts.next(), parts.next()) {
                (Some(a), Some(b)) => format!("{a}/{b}"),
                (Some(a), None) => a.to_string(),
                _ => path.clone(),
            }
        };
        *family_bytes.entry(family).or_insert(0) += entry_bytes;
    }
    if used > max_bytes {
        let mut ranked: Vec<(String, usize)> = family_bytes.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let top_families = ranked
            .into_iter()
            .take(5)
            .map(|(k, v)| format!("{k}={:.2} MiB", v as f64 / (1024.0 * 1024.0)))
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "native FEM modal generation exceeds the accepted artifact budget \
             (used_bytes={used} [{:.2} MiB] > max_bytes={max_bytes} [{:.2} MiB]; \
             top families: {top_families}; reduce saved mode field indices or omit all_modes=True)",
            used as f64 / (1024.0 * 1024.0),
            max_bytes as f64 / (1024.0 * 1024.0),
        );
    }
    let mut payloads = BTreeMap::new();
    for (path, member) in &capture.commit.content.members {
        payloads.insert(
            path.clone(),
            capture.read_member_bounded(root, path, member.byte_length)?,
        );
    }
    capture.ensure_current(root)?;
    encode_modal_eigen_bundle(&commit, &payloads, max_bytes).map_err(Into::into)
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
    let bundle = decode_modal_eigen_bundle(&output.bytes, prepared.max_bytes)?;
    let identity = &prepared.identity;
    if bundle.run_id != identity.run_id || bundle.stage_id != identity.stage_id {
        bail!("modal result belongs to another run or stage");
    }
    let manifest: Value = serde_json::from_slice(
        bundle
            .payloads
            .get("frequency_domain/manifest.v1.json")
            .context("missing modal manifest")?,
    )?;
    if manifest["session_id"].as_str() != Some(identity.session_id.as_str())
        || manifest["runtime_id"].as_str() != Some(identity.runtime_id.as_str())
    {
        bail!("modal result belongs to another session or worker attempt");
    }
    let samples_valid = if let Some(path_bytes) = bundle.payloads.get("eigen/path.json") {
        let path: Value = serde_json::from_slice(path_bytes)?;
        let published = path["samples"]
            .as_array()
            .context("missing modal samples")?;
        published.len() == prepared.samples.len()
            && published
                .iter()
                .zip(&prepared.samples)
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
    } else if let Some(spectrum_bytes) = bundle.payloads.get("eigen/spectrum.v2.json") {
        let spectrum: Value = serde_json::from_slice(spectrum_bytes)?;
        let published = spectrum["samples"]
            .as_array()
            .context("missing modal spectrum samples")?;
        prepared.samples.len() == 1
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
    let has_path_dispersion = bundle.payloads.contains_key("eigen/path.json")
        && bundle.payloads.contains_key("eigen/dispersion.csv");
    let has_single_k_spectrum = bundle.payloads.contains_key("eigen/spectrum.v2.json");
    if !samples_valid
        || (!has_path_dispersion && !has_single_k_spectrum)
        || !bundle
            .payloads
            .contains_key("eigen/diagnostics/solver.v1.json")
    {
        bail!("modal result does not contain the accepted modal spectrum/k-path, residuals, and dispersion");
    }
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
