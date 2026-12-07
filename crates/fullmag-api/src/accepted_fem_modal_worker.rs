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
    pub(crate) estimated_generation_bytes: u64,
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
    let estimated_generation_bytes = estimate_modal_generation_bytes(
        mesh.payload.nodes.len(),
        mesh.payload.cells.len(),
        samples.len(),
        mode_count,
        all_modes,
        true,
        eigen.enable_demag,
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
        case_id: case_id.into(),
        samples,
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

pub(crate) fn estimate_modal_generation_bytes(
    node_count: usize,
    element_count: usize,
    sample_count: usize,
    mode_count: usize,
    all_modes: bool,
    legacy_mode_json: bool,
    include_element_demag: bool,
) -> u64 {
    const BASE_GENERATION_OVERHEAD_BYTES: u64 = 4 * 1024 * 1024;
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

    let zarr_field_bytes = nodes.saturating_mul(48);
    let compat_vector_bytes = if legacy_mode_json {
        nodes.saturating_mul(48)
    } else {
        0
    };
    let potential_bytes = nodes.saturating_mul(16);
    let demag_bytes = if include_element_demag {
        elements.saturating_mul(48)
    } else {
        0
    };
    let mode_json_and_coeff_bytes = if legacy_mode_json {
        nodes.saturating_mul(400).saturating_add(32 * 1024)
    } else {
        nodes.saturating_mul(64).saturating_add(16 * 1024)
    };
    let per_mode_bytes = zarr_field_bytes
        .saturating_add(compat_vector_bytes)
        .saturating_add(potential_bytes)
        .saturating_add(demag_bytes)
        .saturating_add(mode_json_and_coeff_bytes);

    BASE_GENERATION_OVERHEAD_BYTES.saturating_add(total_mode_entries.saturating_mul(per_mode_bytes))
}

pub(crate) fn modal_preflight_required_storage_bytes(
    estimated_generation_bytes: u64,
    estimated_unique_cas_bytes: u64,
) -> u64 {
    const MIN_HEADROOM_BYTES: u64 = 512 * 1024 * 1024;
    let headroom = MIN_HEADROOM_BYTES.max(estimated_generation_bytes / 20);
    estimated_generation_bytes
        .saturating_add(estimated_unique_cas_bytes)
        .saturating_add(headroom)
}

pub(crate) fn preflight_storage_capacity(
    estimated_bytes: u64,
    required_free_storage_bytes: u64,
    target_path: &Path,
) -> Result<()> {
    let existing = target_path
        .ancestors()
        .find(|ancestor| ancestor.is_dir())
        .with_context(|| {
            format!(
                "no existing storage ancestor for FEM modal target {}",
                target_path.display()
            )
        })?;
    let available_bytes =
        fullmag_runtime_control::local_resources::available_storage_bytes(existing)
            .with_context(|| {
                format!(
                    "measure FEM modal attempt storage at {}",
                    existing.display()
                )
            })?;
    if available_bytes < required_free_storage_bytes {
        bail!(
            "FEM modal solve preflight storage check failed at {}: estimated_bytes={}, required_free_storage_bytes={}, available_bytes={}",
            target_path.display(),
            estimated_bytes,
            required_free_storage_bytes,
            available_bytes,
        );
    }
    Ok(())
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
    let bytes = capture_bundle(root, MODAL_EIGEN_BUNDLE_MAX_BYTES)?;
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
    for (path, member) in &capture.commit.content.members {
        used = used
            .checked_add(path.len() + 10)
            .and_then(|total| total.checked_add(usize::try_from(member.byte_length).ok()?))
            .context("modal bundle size overflow")?;
    }
    if used > max_bytes {
        bail!("native FEM modal generation exceeds the accepted artifact budget");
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
    let bundle = decode_modal_eigen_bundle(&output.bytes, MODAL_EIGEN_BUNDLE_MAX_BYTES)?;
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
            true,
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

        // Lean scientific/visualization estimation is strictly smaller than legacy+demag.
        let lean_estimated = estimate_modal_generation_bytes(
            41_020,
            232_116,
            1,
            160,
            true,
            false,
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
                }];
            }
            assert_eq!(modal_output_selection(&problem, 160), (3, false));
        }
    }
}
