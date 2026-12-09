//! Accepted FEM CPU modal adapter. The accepted worker owns scheduling and leases.

use anyhow::{bail, Context, Result};
use fullmag_application::{
    decode_modal_eigen_bundle, decode_modal_eigen_manifest_v2, encode_modal_eigen_manifest_v2,
    ModalEigenBundle, ModalEigenManifestMember, ModalEigenManifestOwner,
    ModalEigenManifestRecovery, ModalEigenManifestV2, PreparationBinding,
    MODAL_EIGEN_BUNDLE_CODEC_ID, MODAL_EIGEN_BUNDLE_CODEC_VERSION, MODAL_EIGEN_BUNDLE_MAX_BYTES,
    MODAL_EIGEN_MANIFEST_CODEC_ID, MODAL_EIGEN_MANIFEST_CODEC_VERSION,
    MODAL_EIGEN_MANIFEST_MAX_MEMBERS, MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES,
    MODAL_EIGEN_MANIFEST_SCHEMA_V2, MODAL_EIGEN_OUTPUT_PORT,
};
use fullmag_authoring::{StudyOutputPort, StudyPortDataKind};
use fullmag_ir::{BackendTarget, KSamplingIR, ModalStorageProfileIR, OutputIR};
use fullmag_runner::artifact_generation::{self, GenerationCommit, PublicationOwner};
use fullmag_runner::eigen::{expand_k_sampling, FrequencyDomainArtifactIdentity};
use fullmag_runner::{RunStatus, StageFemMeshAsset, StepAction};
use fullmag_runtime_control::{AcceptedStudySnapshot, AcceptedWorkerStep, StudyOutputPayload};
use fullmag_session::SessionStore;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug)]
pub(crate) struct ModalManifestPublishContext {
    pub(crate) identity: FrequencyDomainArtifactIdentity,
    pub(crate) task_id: String,
    pub(crate) attempt_id: String,
    pub(crate) ownership_epoch: u64,
    pub(crate) case_id: String,
    pub(crate) samples: Vec<[f64; 3]>,
    pub(crate) resolved_device: Option<String>,
}

pub(crate) struct PreparedModalExecution {
    pub(crate) problem: fullmag_ir::ProblemIR,
    plan: fullmag_ir::ExecutionPlanIR,
    mesh: StageFemMeshAsset,
    pub(crate) identity: FrequencyDomainArtifactIdentity,
    relax_handoff: fullmag_runner::AcceptedFemRelaxStageHandoff,
    task_id: String,
    attempt_id: String,
    ownership_epoch: u64,
    case_id: String,
    samples: Vec<[f64; 3]>,
    resolved_device: String,
    pub(crate) estimated_generation_bytes: u64,
    pub(crate) storage_bytes: u64,
    pub(crate) required_free_storage_bytes: u64,
}

impl PreparedModalExecution {
    pub(crate) fn sample_count(&self) -> usize {
        self.samples.len()
    }

    pub(crate) fn resolved_device(&self) -> &str {
        &self.resolved_device
    }

    pub(crate) fn requested_modes(&self) -> u64 {
        match &self.problem.study {
            fullmag_ir::StudyIR::Eigenmodes { count, .. } => u64::from(*count),
            _ => 0,
        }
    }

    pub(crate) fn publish_context(&self) -> ModalManifestPublishContext {
        ModalManifestPublishContext {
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
    let samples: Vec<[f64; 3]> = expand_k_sampling(eigen.k_sampling.as_ref())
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
    let required_free_storage_bytes = modal_preflight_required_storage_bytes(
        estimated_generation_bytes,
        estimated_generation_bytes,
    );
    Ok(PreparedModalExecution {
        problem,
        plan,
        mesh,
        identity,
        relax_handoff,
        task_id: step.claim.task_id.as_str().into(),
        attempt_id: step.claim.attempt_id.as_str().into(),
        ownership_epoch: step.claim.ownership_epoch.value(),
        case_id: case_id.into(),
        samples,
        resolved_device: runtime.resolved_device.clone(),
        estimated_generation_bytes,
        storage_bytes,
        required_free_storage_bytes,
    })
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

pub(crate) fn modal_preflight_headroom_bytes(estimated_generation_bytes: u64) -> u64 {
    const MIN_HEADROOM_BYTES: u64 = 512 * 1024 * 1024;
    MIN_HEADROOM_BYTES.max(estimated_generation_bytes / 20)
}

pub(crate) fn modal_preflight_required_storage_bytes(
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

pub(crate) fn preflight_storage_requirements(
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

pub(crate) fn preflight_storage_capacity(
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

pub(crate) fn execute(
    store: &SessionStore,
    prepared: &PreparedModalExecution,
    root: &Path,
    interrupted: Option<&AtomicBool>,
    mut on_progress: impl FnMut(ModalExecutionProgressEvent) -> StepAction + Send,
) -> Result<Option<StudyOutputPayload>> {
    let result = fullmag_runner::run_planned_problem_with_callback_and_artifact_identity(
        &prepared.problem,
        &prepared.plan,
        Some(&prepared.mesh.identity),
        0.0,
        root,
        1,
        Some(&prepared.relax_handoff),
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
    .context("execute exact accepted FEM modal path")?;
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
    has_member: impl Fn(&str) -> bool,
    mut read_member: impl FnMut(&str) -> Result<Vec<u8>>,
) -> Result<()> {
    let manifest_bytes = read_member("frequency_domain/manifest.v1.json")?;
    let manifest: Value = serde_json::from_slice(&manifest_bytes)?;
    if manifest["session_id"].as_str() != Some(identity.session_id.as_str())
        || manifest["run_id"].as_str() != Some(identity.run_id.as_str())
        || manifest["stage_id"].as_str() != Some(identity.stage_id.as_str())
        || manifest["stage_kind"].as_str() != Some("eigenmodes")
        || manifest["study_product"].as_str() != Some("modal_eigen")
        || manifest["scope_id"].as_str() != Some("scope:modal-eigen")
        || manifest["runtime_id"].as_str() != Some(identity.runtime_id.as_str())
        || manifest["requested_execution"]["backend"].as_str() != Some("fem")
        || !matches!(
            manifest["requested_execution"]["device"].as_str(),
            Some("cpu" | "gpu" | "auto")
        )
        || manifest["requested_execution"]["precision"].as_str() != Some("double")
        || manifest["requested_execution"]["operator"].as_str() != Some("full_2x2")
        || manifest["requested_execution"]["execution_mode"].as_str() != Some("strict")
    {
        bail!("modal result manifest is not bound to the exact passive FEM eigen execution contract");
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
    validate_modal_control_json_members(
        &context.identity,
        &context.samples,
        context.resolved_device.as_deref(),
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
    validate_modal_control_json_members(
        &context.identity,
        &context.samples,
        context.resolved_device.as_deref(),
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
    validate_modal_control_json_members(
        identity,
        &prepared.samples,
        Some(prepared.resolved_device.as_str()),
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
}
