use super::eigen_capability::native_gpu_modal_window_has_floquet_dynamic_demag_path;
use super::eigen_certificate::{modal_participation_for_mode, modal_participation_mesh_context};
use super::eigen_constants::{
    NATIVE_CPU_MODAL_WINDOW_SOLVER_KIND, NATIVE_GPU_K0_KITTEL_SOLVER_KIND,
    NATIVE_GPU_MODAL_SHARED_DOMAIN_SOLVER_KIND,
};
use super::eigen_equilibrium_contract::{
    AcceptedFemEigenEquilibriumHandoff, AcceptedFemRelaxStageHandoff,
};
use super::eigen_native_result::NativeModalEigenpair;
use super::eigen_nonshared_domain::NonSharedFloquetProvenance;
use super::eigen_output::{
    classify_polarization, damping_policy_label, demag_realization_label, dispersion_csv,
    dispersion_v2_csv, equilibrium_source_json, floquet_potential_payload_bytes,
    floquet_potential_payload_path, json_artifact, k_vector_json, modal_sample_id,
    modal_tangent_transport_diagnostics, normalization_label,
    requested_mode_indices_for_result, resolve_modal_storage_profile, solver_kind_label,
    spin_wave_bc_json, spin_wave_bc_label, write_eigen_v2_bundle_typed,
    StreamingFourierProjector, TypedModalEmissionMode, WrittenTypedEigenV2Bundle,
};
use super::eigen_policy::resolved_demag_realization;
use super::eigen_projection::project_complex_2x2_mode_to_tangent_basis_with_periodic_map;
use super::eigen_reduction::ReductionMap;
use super::eigen_solve::mode_tangent_leakage;
use super::eigen_types::SharedDomainLinearizationState;
use crate::eigen::diagnostic_artifact::{
    build_eigen_diagnostics_v2, canonical_mass_orthogonality_rows, common_transport_metadata,
    sample_transport_metadata, EigenDiagnosticModeRecord, EigenDiagnosticSampleRecord,
};
use crate::eigen::output_selection::eigen_diagnostics_request;
use crate::native_fem;
use crate::types::AuxiliaryArtifact;
use crate::types::RunError;
use crate::ExecutionProvenance;
use fullmag_engine::Vector3;
use fullmag_engine::MU0;
use fullmag_ir::FemEigenPlanIR;
use fullmag_ir::OutputIR;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

const FLOQUET_GPU_CUDSS_ADAPTER: &str = "floquet_airbox_gpu_augmented_cudss";

pub(super) fn native_shared_domain_k0_artifact_capability(
    demag_kind: Option<&str>,
) -> Option<&'static str> {
    match demag_kind {
        Some("open_airbox_k0") => Some("open_airbox_k0"),
        Some("periodic_airbox_k0") => Some("k0_periodic_airbox"),
        _ => None,
    }
}

pub(super) fn native_modal_block_residuals(
    mode: &NativeModalEigenpair,
    solver_adapter: Option<&str>,
) -> serde_json::Value {
    let floquet = matches!(
        solver_adapter,
        Some("floquet_airbox_cpu_schur_slepc" | FLOQUET_GPU_CUDSS_ADAPTER)
    );
    let reduced_ok = [
        mode.block_residual_q,
        mode.block_residual_phi,
        mode.residual_relative_l2,
    ]
    .iter()
    .all(|value| value.is_finite() && (0.0..=1.0e-8).contains(value));
    let gauge_residual_ok = mode.block_residual_gauge.map_or(true, |value| {
        value.is_finite() && (0.0..=1.0e-8).contains(&value)
    });
    let full_residual = match (
        mode.floquet_full_magnetic_relative_residual,
        mode.floquet_full_potential_relative_residual,
    ) {
        (Some(magnetic), Some(potential)) => Some(magnetic.max(potential)),
        _ => None,
    };
    let reduced_residual = mode
        .block_residual_q
        .max(mode.block_residual_phi)
        .max(mode.block_residual_gauge.unwrap_or(0.0));
    let floquet_full_descriptor_certified = floquet
        && mode.floquet_descriptor_certified
        && mode.floquet_full_descriptor_certified
        && mode.floquet_seam_frame_certified
        && mode.floquet_gauge_policy_satisfied
        && gauge_residual_ok
        && full_residual.is_some_and(|value| value.is_finite() && (0.0..=1.0e-8).contains(&value));
    let full_descriptor_certified = if floquet {
        floquet_full_descriptor_certified
    } else {
        reduced_ok && gauge_residual_ok
    };
    let certified = full_descriptor_certified && reduced_ok && gauge_residual_ok;
    serde_json::json!({
        "eps_q": mode.block_residual_q,
        "eps_phi": mode.block_residual_phi,
        "eps_gauge": mode.block_residual_gauge,
        "eps_full": if floquet { full_residual } else { Some(mode.residual_relative_l2) },
        "eps_reduced": floquet.then_some(reduced_residual),
        "scope": if floquet_full_descriptor_certified {
            "full_projected_weak_form_and_periodic_seams"
        } else if floquet {
            "reduced_original_blocks_only"
        } else {
            "native_descriptor"
        },
        "backend_reported_residual": mode.backend_reported_residual,
        "certification_tolerance": 1.0e-8,
        "certified": certified,
        "reduced_pencil_certified": floquet && reduced_ok && gauge_residual_ok,
        "full_descriptor_certified": full_descriptor_certified,
        "floquet_seam_frame_certified": mode.floquet_seam_frame_certified,
        "floquet_gauge_policy_satisfied": mode.floquet_gauge_policy_satisfied,
        "floquet_full_magnetic_relative_residual": mode.floquet_full_magnetic_relative_residual,
        "floquet_full_potential_relative_residual": mode.floquet_full_potential_relative_residual,
        "floquet_scalar_phase_seam_relative_residual": mode.floquet_scalar_phase_seam_relative_residual,
        "floquet_tangent_frame_seam_relative_residual": mode.floquet_tangent_frame_seam_relative_residual,
        "floquet_cartesian_magnetic_seam_relative_residual": mode.floquet_cartesian_magnetic_seam_relative_residual,
        "floquet_equilibrium_pair_relative_residual": mode.floquet_equilibrium_pair_relative_residual,
    })
}

fn floquet_certificate_summary(
    mode: &NativeModalEigenpair,
) -> Result<Option<serde_json::Value>, RunError> {
    if mode.floquet_potential_representation.as_deref() == Some("complex_coefficients") {
        if mode.floquet_geometric_bc_certified || !mode.floquet_potential_real_split.is_empty() {
            return Err(RunError {
                message: "physical Floquet potential has an incompatible certificate flag or real-split payload".to_string(),
            });
        }
        if mode.floquet_descriptor_certified != mode.floquet_full_descriptor_certified {
            return Err(RunError {
                message: "physical Floquet descriptor certification flags disagree".to_string(),
            });
        }
        if mode.floquet_full_descriptor_certified {
            let residuals = [
                mode.floquet_full_magnetic_relative_residual,
                mode.floquet_full_potential_relative_residual,
                mode.floquet_scalar_phase_seam_relative_residual,
                mode.floquet_tangent_frame_seam_relative_residual,
                mode.floquet_cartesian_magnetic_seam_relative_residual,
                mode.floquet_equilibrium_pair_relative_residual,
            ];
            if !mode.floquet_seam_frame_certified
                || !mode.floquet_gauge_policy_satisfied
                || residuals.into_iter().any(|value| {
                    !value.is_some_and(|value| value.is_finite() && (0.0..=1.0e-8).contains(&value))
                })
            {
                return Err(RunError {
                    message: "physical Floquet full-descriptor certificate is missing a finite in-tolerance weak-form, seam, or gauge-policy proof".to_string(),
                });
            }
        }
        if mode.phi_vector.is_empty() {
            return Err(RunError {
                message: "physical Floquet certificate summary requires the reconstructed scalar potential".to_string(),
            });
        }
        return Ok(Some(serde_json::json!({
            "floquet_descriptor_certified": mode.floquet_descriptor_certified,
            "floquet_full_descriptor_certified": mode.floquet_full_descriptor_certified,
            "floquet_seam_frame_certified": mode.floquet_seam_frame_certified,
            "floquet_gauge_policy_satisfied": mode.floquet_gauge_policy_satisfied,
            "floquet_geometric_bc_certified": false,
            "potential_representation": "complex_coefficients",
            "gauge_constraint_backward_error": mode.block_residual_gauge,
            "gauge_constraint_policy": "nonzero_k_poisson_without_mean_constraint",
            "poisson_boundary_kind": mode.floquet_poisson_boundary_kind,
            "poisson_gauge_policy": mode.floquet_poisson_gauge_policy,
            "magnetic_relative_residual": mode.floquet_magnetic_relative_residual,
            "potential_relative_residual": mode.floquet_potential_relative_residual,
            "floquet_full_magnetic_relative_residual": mode.floquet_full_magnetic_relative_residual,
            "floquet_full_potential_relative_residual": mode.floquet_full_potential_relative_residual,
            "floquet_scalar_phase_seam_relative_residual": mode.floquet_scalar_phase_seam_relative_residual,
            "floquet_tangent_frame_seam_relative_residual": mode.floquet_tangent_frame_seam_relative_residual,
            "floquet_cartesian_magnetic_seam_relative_residual": mode.floquet_cartesian_magnetic_seam_relative_residual,
            "floquet_equilibrium_pair_relative_residual": mode.floquet_equilibrium_pair_relative_residual,
            "potential_dof_count": mode.phi_vector.len(),
        })));
    }
    if !mode.floquet_descriptor_certified {
        if mode.floquet_geometric_bc_certified
            || mode.floquet_potential_representation.is_some()
            || mode.floquet_magnetic_relative_residual.is_some()
            || mode.floquet_potential_relative_residual.is_some()
            || !mode.floquet_potential_real_split.is_empty()
        {
            return Err(RunError {
                message:
                    "non-certified native Floquet mode carries certificate metadata or potential payload"
                        .to_string(),
            });
        }
        return Ok(None);
    }
    if mode.floquet_geometric_bc_certified {
        return Err(RunError {
            message:
                "native Floquet descriptor certificate cannot claim geometric BC certification"
                    .to_string(),
        });
    }
    if mode.floquet_potential_representation.as_deref()
        != Some("doubled_real_split_complex_coefficients")
    {
        return Err(RunError {
            message:
                "native Floquet descriptor certificate has unsupported potential representation"
                    .to_string(),
        });
    }
    let magnetic_relative_residual = mode
        .floquet_magnetic_relative_residual
        .filter(|value| value.is_finite() && (0.0..=1.0e-8).contains(value))
        .ok_or_else(|| RunError {
            message: "native Floquet descriptor certificate has invalid magnetic relative residual"
                .to_string(),
        })?;
    let potential_relative_residual = mode
        .floquet_potential_relative_residual
        .filter(|value| value.is_finite() && (0.0..=1.0e-8).contains(value))
        .ok_or_else(|| RunError {
            message:
                "native Floquet descriptor certificate has invalid potential relative residual"
                    .to_string(),
        })?;
    if mode.floquet_potential_real_split.is_empty()
        || mode.floquet_potential_real_split.len() % 2 != 0
        || mode
            .floquet_potential_real_split
            .iter()
            .any(|value| !value.re.is_finite() || !value.im.is_finite())
    {
        return Err(RunError {
            message:
                "native Floquet descriptor certificate has an invalid doubled real-split potential payload"
                    .to_string(),
        });
    }
    Ok(Some(serde_json::json!({
        "floquet_descriptor_certified": true,
        "floquet_geometric_bc_certified": false,
        "potential_representation": "doubled_real_split_complex_coefficients",
        "magnetic_relative_residual": magnetic_relative_residual,
        "potential_relative_residual": potential_relative_residual,
        "potential_dof_count": mode.floquet_potential_real_split.len(),
    })))
}

fn merge_object_fields(target: &mut serde_json::Value, fields: &serde_json::Value) {
    let (Some(target), Some(fields)) = (target.as_object_mut(), fields.as_object()) else {
        return;
    };
    for (key, value) in fields {
        target.insert(key.clone(), value.clone());
    }
}

fn append_exact_signed_sidecar(
    artifacts: &mut Vec<AuxiliaryArtifact>,
    relative_path: &str,
    bytes: Vec<u8>,
) -> Result<(), RunError> {
    if let Some(existing) = artifacts
        .iter()
        .find(|artifact| artifact.relative_path == relative_path)
    {
        if existing.bytes == bytes {
            return Ok(());
        }
        return Err(RunError {
            message: format!(
                "linearization_identity_signed_sidecar_conflict: {relative_path}"
            ),
        });
    }
    artifacts.push(AuxiliaryArtifact {
        relative_path: relative_path.to_string(),
        bytes,
    });
    Ok(())
}

fn state_artifact_paths(
    state: &SharedDomainLinearizationState,
    state_artifact_sample_index: Option<usize>,
) -> Result<(String, String), RunError> {
    let (equilibrium_filename, linearization_filename) =
        super::eigen_equilibrium_contract::certified_equilibrium_artifact_filenames(
            state.equilibrium_artifact["schema_version"].as_str(),
            state.linearization_state["schema_version"].as_str(),
        )?;
    let prefix = state_artifact_sample_index
        .map(|sample| format!("eigen/metadata/sample_{sample:04}/"))
        .unwrap_or_else(|| "eigen/metadata/".to_string());
    Ok((
        format!("{prefix}{equilibrium_filename}"),
        format!("{prefix}{linearization_filename}"),
    ))
}

pub(super) fn native_modal_artifacts(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    equilibrium: &[Vector3],
    reduction: &ReductionMap,
    bases: &[(Vector3, Vector3)],
    modes: &[NativeModalEigenpair],
    node_mass_weights: Option<&[f64]>,
    solver_diagnostics: serde_json::Value,
    relaxation_steps: u64,
    linearization_state: Option<&SharedDomainLinearizationState>,
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
    relax_to_eigen_handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    nonshared_floquet_provenance: Option<&NonSharedFloquetProvenance>,
    sample_index: usize,
    state_artifact_sample_index: Option<usize>,
) -> Result<Vec<AuxiliaryArtifact>, RunError> {
    native_modal_artifacts_with_selection_binding(
        plan,
        outputs,
        equilibrium,
        reduction,
        bases,
        modes,
        node_mass_weights,
        solver_diagnostics,
        relaxation_steps,
        linearization_state,
        source_relax_handoff,
        relax_to_eigen_handoff,
        nonshared_floquet_provenance,
        sample_index,
        state_artifact_sample_index,
        false,
    )
}

pub(super) fn native_modal_artifacts_with_selection_binding(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    equilibrium: &[Vector3],
    reduction: &ReductionMap,
    bases: &[(Vector3, Vector3)],
    modes: &[NativeModalEigenpair],
    node_mass_weights: Option<&[f64]>,
    solver_diagnostics: serde_json::Value,
    relaxation_steps: u64,
    linearization_state: Option<&SharedDomainLinearizationState>,
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
    relax_to_eigen_handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    nonshared_floquet_provenance: Option<&NonSharedFloquetProvenance>,
    sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    defer_mode_output_selection_binding: bool,
) -> Result<Vec<AuxiliaryArtifact>, RunError> {
    native_modal_artifacts_with_typed_bundle(
        plan,
        outputs,
        equilibrium,
        reduction,
        bases,
        modes,
        node_mass_weights,
        solver_diagnostics,
        relaxation_steps,
        linearization_state,
        source_relax_handoff,
        relax_to_eigen_handoff,
        nonshared_floquet_provenance,
        sample_index,
        state_artifact_sample_index,
        defer_mode_output_selection_binding,
    )
    .map(|(artifacts, _bundle)| artifacts)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn native_modal_artifacts_with_typed_bundle(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    equilibrium: &[Vector3],
    reduction: &ReductionMap,
    bases: &[(Vector3, Vector3)],
    modes: &[NativeModalEigenpair],
    node_mass_weights: Option<&[f64]>,
    solver_diagnostics: serde_json::Value,
    relaxation_steps: u64,
    linearization_state: Option<&SharedDomainLinearizationState>,
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
    relax_to_eigen_handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    nonshared_floquet_provenance: Option<&NonSharedFloquetProvenance>,
    sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    defer_mode_output_selection_binding: bool,
) -> Result<(Vec<AuxiliaryArtifact>, WrittenTypedEigenV2Bundle), RunError> {
    if let Some(state_sample_index) = state_artifact_sample_index {
        if state_sample_index != sample_index {
            return Err(RunError {
                message: format!(
                    "linearization_state_artifact_sample_index_mismatch: state={}, modal={}",
                    state_sample_index, sample_index
                ),
            });
        }
    }
    let requested_modes = requested_mode_indices_for_result(outputs, modes.len())?;
    let wants_spectrum = outputs
        .iter()
        .any(|output| matches!(output, OutputIR::EigenSpectrum { .. }));
    let wants_dispersion = outputs
        .iter()
        .any(|output| matches!(output, OutputIR::DispersionCurve { .. }));
    let diagnostics_request = eigen_diagnostics_request(outputs);
    let gamma0_rad_s_per_a_m = crate::eigen::artifacts::validated_modal_gamma0(plan.gyromagnetic_ratio)
        .map_err(|error| RunError { message: error.to_string() })?;
    let gamma_rad_s_t = gamma0_rad_s_per_a_m / MU0;
    let mu0_t_m_per_a = MU0;
    let mut auxiliary_artifacts = Vec::new();
    let mut solver_diagnostics = solver_diagnostics;
    let published_state_artifact_paths = linearization_state
        .map(|state| state_artifact_paths(state, state_artifact_sample_index))
        .transpose()?;
    let modal_source_mesh_topology =
        plan.mesh
            .mixed_topology_fingerprint_v3()
            .map_err(|error| RunError {
                message: format!("modal source mesh identity is invalid: {error}"),
            })?;
    let (linearization_identity_v2, consumer_plan_snapshot_bytes) =
        match (linearization_state, source_relax_handoff) {
            (Some(state), Some(handoff)) => {
                let (equilibrium_artifact_path, linearization_state_path) =
                    published_state_artifact_paths.as_ref().ok_or_else(|| RunError {
                        message: "linearization_identity_state_artifact_paths_missing".to_string(),
                    })?;
                let (identity, consumer_plan_snapshot_bytes) =
                    handoff.build_linearization_identity_v2(
                        plan,
                        state,
                        sample_index,
                        equilibrium_artifact_path.clone(),
                        linearization_state_path.clone(),
                        modal_source_mesh_topology.clone(),
                        crate::artifacts::build_identity_json(),
                    )?;
                (Some(identity), Some(consumer_plan_snapshot_bytes))
            }
            _ => (None, None),
        };
    if let Some(object) = solver_diagnostics.as_object_mut() {
        // The native diagnostics payload reports candidate/accepted counts,
        // while artifacts-v2 needs the exact number of modes that survived
        // native reconstruction and are about to be published.  This applies
        // to nearest-target solves as well as frequency-window solves.
        object.insert("mode_count".to_string(), serde_json::json!(modes.len()));
        object.insert(
            "requested_mode_count".to_string(),
            serde_json::json!(plan.count),
        );
    }
    if let Some(state) = linearization_state {
        if let Some(object) = solver_diagnostics.as_object_mut() {
            object.insert(
                "equilibrium_artifact_sha256".to_string(),
                serde_json::json!(state.equilibrium_artifact_digest),
            );
            object.insert(
                "linearization_state_sha256".to_string(),
                serde_json::json!(state.linearization_state_digest),
            );
            object.insert(
                "periodic_mesh_certificate_sha256".to_string(),
                serde_json::json!(state.periodic_mesh_certificate_digest),
            );
            object.insert(
                "linearization_handoff".to_string(),
                serde_json::json!({
                    "equilibrium_artifact_schema": state.equilibrium_artifact["schema_version"],
                    "linearization_state_schema": state.linearization_state["schema_version"],
                    "accepted_for_frequency_operator": true,
                }),
            );
            if let Some(identity) = linearization_identity_v2.as_ref() {
                object.insert(
                    "linearization_identity_sha256".to_string(),
                    serde_json::json!(identity.content_sha256),
                );
            }
        }
    }
    if let Some(handoff) = relax_to_eigen_handoff {
        if let Some(object) = solver_diagnostics.as_object_mut() {
            object.insert(
                "relax_to_eigen_handoff_sha256".to_string(),
                serde_json::json!(handoff.content_sha256()),
            );
            object.insert(
                "relax_to_eigen_source_mesh_topology_sha256".to_string(),
                serde_json::json!(handoff.source_mesh_topology_sha256()),
            );
            object.insert(
                "relax_to_eigen_handoff".to_string(),
                handoff.provenance_json(),
            );
        }
    }
    if let Some(provenance) = nonshared_floquet_provenance {
        if let Some(object) = solver_diagnostics.as_object_mut() {
            if let Some(fields) = provenance.artifact_diagnostics().as_object() {
                for (key, value) in fields {
                    object.insert(key.clone(), value.clone());
                }
            }
            object.insert(
                "nonshared_floquet_operator_identity".to_string(),
                provenance.operator_identity.clone(),
            );
            object.insert(
                "nonshared_floquet_source_state".to_string(),
                provenance.source_state.clone(),
            );
        }
    }
    // The modal payload is indexed in the exact mesh carried by this plan.
    // Bind the public source identity to that mesh for every lane.  A
    // relax-to-eigen handoff is retained as a separate provenance record: its
    // source identity describes the accepted handoff, while this identity
    // describes the mesh on which the published modal field is stored.  The
    // distinction matters when a stage adapter rebuilds an equivalent plan
    // before artifact publication.
    if let Some(object) = solver_diagnostics.as_object_mut() {
        object.insert(
            "source_mesh_topology_sha256".to_string(),
            serde_json::json!(modal_source_mesh_topology.clone()),
        );
    }
    let sample_diagnostics = solver_diagnostics.clone();
    if let Some(object) = solver_diagnostics.as_object_mut() {
        if !object.contains_key("sample_solver_diagnostics") {
            object.insert(
                "sample_solver_diagnostics".to_string(),
                serde_json::json!([{
                    "sample_index": sample_index,
                    "diagnostics": sample_diagnostics,
                }]),
            );
        }
        if !object.contains_key("sample_count") {
            let inferred_count = object
                .get("sample_solver_diagnostics")
                .and_then(serde_json::Value::as_array)
                .map_or(1, Vec::len);
            object.insert("sample_count".to_string(), serde_json::json!(inferred_count));
        }
    }
    // The top-level diagnostics are also the source of the per-sample
    // provenance records consumed by artifacts-v2 validators.  Keep the
    // modal source identity at v3 in those records, while carrying the
    // accepted relax-to-eigen source identity separately at v6.
    if let Some(state) = linearization_state {
        if let Some(samples) = solver_diagnostics
            .get_mut("sample_solver_diagnostics")
            .and_then(serde_json::Value::as_array_mut)
        {
            for sample in samples {
                let matches_sample = sample
                    .get("sample_index")
                    .and_then(serde_json::Value::as_u64)
                    .is_some_and(|index| index == sample_index as u64);
                if !matches_sample {
                    continue;
                }
                if let Some(nested) = sample
                    .get_mut("diagnostics")
                    .and_then(serde_json::Value::as_object_mut)
                {
                    nested.insert(
                        "source_mesh_topology_sha256".to_string(),
                        serde_json::json!(modal_source_mesh_topology.clone()),
                    );
                    nested.insert(
                        "equilibrium_artifact_sha256".to_string(),
                        serde_json::json!(state.equilibrium_artifact_digest),
                    );
                    nested.insert(
                        "linearization_state_sha256".to_string(),
                        serde_json::json!(state.linearization_state_digest),
                    );
                    nested.insert(
                        "periodic_mesh_certificate_sha256".to_string(),
                        serde_json::json!(state.periodic_mesh_certificate_digest),
                    );
                }
            }
        }
    }
    if let Some(handoff) = relax_to_eigen_handoff {
        if let Some(samples) = solver_diagnostics
            .get_mut("sample_solver_diagnostics")
            .and_then(serde_json::Value::as_array_mut)
        {
            for sample in samples {
                let matches_sample = sample
                    .get("sample_index")
                    .and_then(serde_json::Value::as_u64)
                    .is_some_and(|index| index == sample_index as u64);
                if !matches_sample {
                    continue;
                }
                if let Some(nested) = sample
                    .get_mut("diagnostics")
                    .and_then(serde_json::Value::as_object_mut)
                {
                    nested.insert(
                        "source_mesh_topology_sha256".to_string(),
                        serde_json::json!(modal_source_mesh_topology.clone()),
                    );
                    nested.insert(
                        "relax_to_eigen_handoff_sha256".to_string(),
                        serde_json::json!(handoff.content_sha256()),
                    );
                    nested.insert(
                        "relax_to_eigen_source_mesh_topology_sha256".to_string(),
                        serde_json::json!(handoff.source_mesh_topology_sha256()),
                    );
                }
            }
        }
    }
    let mut modes_summary = Vec::with_capacity(modes.len());
    let mut diagnostic_modes = Vec::with_capacity(modes.len());
    let (storage_profile, legacy_export) = resolve_modal_storage_profile(outputs);
    let emit_legacy_compat =
        legacy_export || storage_profile == fullmag_ir::ModalStorageProfileIR::Qualification;
    struct PreparedTypedModalMode {
        raw_mode_index: u64,
        mode_index: usize,
        real: Vec<[f64; 3]>,
        imag: Vec<[f64; 3]>,
        amplitude: Vec<f64>,
        legacy_payload_if_requested: Option<serde_json::Value>,
    }
    let mut prepared_typed_modes = Vec::with_capacity(requested_modes.len());
    let solver_backend = solver_diagnostics
        .get("solver_backend")
        .and_then(|value| value.as_str())
        .unwrap_or("native_fem_modal_eigen");
    let solver_kind = solver_diagnostics
        .get("solver_model")
        .or_else(|| solver_diagnostics.get("solver_kind"))
        .and_then(|value| value.as_str())
        .unwrap_or("contour_interval_production_cpu_dense");
    let spectral_transform = solver_diagnostics
        .get("spectral_transform")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let execution_lane = solver_diagnostics
        .get("execution_lane")
        .and_then(|value| value.as_str())
        .unwrap_or("production_cpu");
    let participation_context = modal_participation_mesh_context(plan);
    let participation_solver_device = if execution_lane.contains("gpu") {
        "gpu"
    } else {
        "cpu"
    };
    let resolved_solver_family = solver_diagnostics
        .get("resolved_solver_family")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown");
    let solver_adapter_name = solver_diagnostics
        .get("solver_adapter")
        .and_then(|value| value.as_str());
    let pa_e2_cpu_shared_domain_k0 = matches!(
        solver_adapter_name,
        Some("k0_poisson_airbox_cpu_full_coupled_slepc")
            | Some("k0_poisson_airbox_cpu_schur_slepc")
    );
    let pa_e2_gpu_shared_domain_adapter = matches!(
        solver_adapter_name,
        Some("k0_poisson_airbox_gpu_petsc_slepc")
            | Some("k0_poisson_airbox_gpu_modal_device_krylov")
            | Some("k0_poisson_airbox_gpu_augmented_cudss")
    );
    let demag_kind = solver_diagnostics
        .get("demag_kind")
        .and_then(|value| value.as_str());
    let shared_domain_k0_capability =
        native_shared_domain_k0_artifact_capability(demag_kind);
    let open_airbox_k0 = shared_domain_k0_capability == Some("open_airbox_k0");
    let periodic_airbox_k0 = shared_domain_k0_capability == Some("k0_periodic_airbox");
    let pa_e2_cpu_periodic_airbox_k0 =
        pa_e2_cpu_shared_domain_k0 && periodic_airbox_k0;
    let pa_e2_gpu_periodic_airbox_k0 =
        pa_e2_gpu_shared_domain_adapter && periodic_airbox_k0;
    let pa_e2_cpu_open_airbox_k0 = pa_e2_cpu_shared_domain_k0 && open_airbox_k0;
    let pa_e2_gpu_open_airbox_k0 = pa_e2_gpu_shared_domain_adapter && open_airbox_k0;
    let pa_e2_gpu_shared_domain_k0 =
        pa_e2_gpu_periodic_airbox_k0 || pa_e2_gpu_open_airbox_k0;
    let pa_e2_shared_domain_k0 = pa_e2_cpu_periodic_airbox_k0
        || pa_e2_gpu_periodic_airbox_k0
        || pa_e2_cpu_open_airbox_k0
        || pa_e2_gpu_open_airbox_k0;
    if pa_e2_cpu_shared_domain_k0 || pa_e2_gpu_shared_domain_adapter {
        let valid_fe_mass = node_mass_weights.is_some_and(|weights| {
            weights.len() == reduction.active_nodes.len()
                && weights
                    .iter()
                    .all(|weight| weight.is_finite() && *weight > 0.0)
        });
        if !valid_fe_mass {
            return Err(RunError {
                message: "production K0 mode artifacts require one positive FE mass weight per active magnetic node"
                    .to_string(),
            });
        }
    }
    let gpu_scalable_selected_spectrum = solver_diagnostics
        .get("scalable_selected_spectrum")
        .and_then(|value| value.as_bool())
        .unwrap_or(pa_e2_gpu_shared_domain_k0);
    let mode_phasor_convention = if pa_e2_cpu_periodic_airbox_k0 {
        "exp_plus_i_omega_t"
    } else {
        "exp_plus_i_omega_t"
    };
    let mode_eigenvalue_mapping = if pa_e2_shared_domain_k0 {
        "lambda_imag_positive_frequency"
    } else {
        "lambda_eq_i_omega"
    };
    let shift_invert_backend =
        spectral_transform == "shift_invert" || resolved_solver_family == "shift_invert";
    // The Floquet adapter ID is shared by sparse execution and bounded dense
    // compatibility routes, so classify storage from the executed ABI payload.
    let operator_payload_is_dense = match solver_diagnostics
        .get("mfem_operator_payload")
        .and_then(|value| value.as_str())
    {
        Some("dense_gyrotropic_matrix") => Some(true),
        Some("sparse_csr" | "floquet_shared_domain_sparse_matshell") => Some(false),
        _ => None,
    };
    let gpu_cudss_floquet = execution_lane == "production_gpu"
        && solver_adapter_name == Some(FLOQUET_GPU_CUDSS_ADAPTER);
    let gpu_k0_backend = pa_e2_gpu_shared_domain_k0
        || (execution_lane == "production_gpu" && solver_kind == NATIVE_GPU_K0_KITTEL_SOLVER_KIND);
    let gpu_shared_domain_backend = pa_e2_gpu_shared_domain_k0;
    let shared_domain_k0_capability = shared_domain_k0_capability.unwrap_or("k0_periodic_airbox");
    let solver_notes = if gpu_cudss_floquet {
        "native FEM production GPU single-k Floquet eigensolver using device-resident cuDSS augmented shift-invert"
    } else if pa_e2_gpu_open_airbox_k0
        && solver_adapter_name == Some("k0_poisson_airbox_gpu_augmented_cudss")
    {
        "native FEM production GPU open-airbox K0 eigensolver using device-resident cuDSS augmented shift-invert"
    } else if gpu_k0_backend {
        if gpu_shared_domain_backend {
            if gpu_scalable_selected_spectrum {
                if open_airbox_k0 {
                    "native FEM production GPU open-airbox K0 shared-domain demag modal eigensolver using device-resident Arnoldi/Ritz shift-invert"
                } else {
                    "native FEM production GPU K0 shared-domain demag modal eigensolver using device-resident Arnoldi/Ritz shift-invert"
                }
            } else {
                if open_airbox_k0 {
                    "native FEM GPU open-airbox K0 bounded dense device validation path; scalable selected-spectrum qualification is unavailable"
                } else {
                    "native FEM GPU K0 bounded dense device validation path; scalable selected-spectrum qualification is unavailable"
                }
            }
        } else {
            "native FEM production GPU K0 macrospin modal eigensolver using cuSolverDN dense generalized solve"
        }
    } else if shift_invert_backend {
        "native FEM production CPU modal eigensolver using SLEPc shift-invert"
    } else {
        "native FEM production CPU modal eigensolver using dense contour interval search"
    };
    let solver_capabilities: Vec<&'static str> =
        if gpu_cudss_floquet {
            vec![
                "native_modal_eigen",
                "production_gpu",
                "device_resident_krylov",
                "shared_domain_dynamic_demag",
                "floquet_airbox",
            ]
        } else if gpu_shared_domain_backend && gpu_scalable_selected_spectrum {
            vec![
                "native_modal_eigen",
                "production_gpu",
                "device_resident_krylov",
                "shared_domain_dynamic_demag",
                shared_domain_k0_capability,
            ]
        } else if gpu_shared_domain_backend {
            vec![
                "native_modal_eigen",
                "gpu_device_validation",
                "shared_domain_dynamic_demag",
                shared_domain_k0_capability,
            ]
        } else if gpu_k0_backend {
            vec![
                "native_modal_eigen",
                "production_gpu",
                "cusolverdn_dense",
                "k0_macrospin_validation",
            ]
        } else if shift_invert_backend {
            vec![
                "native_modal_eigen",
                "production_cpu",
                "shift_invert",
                "frequency_window_filter",
            ]
        } else {
            vec![
                "native_modal_eigen",
                "production_cpu",
                "contour_interval",
                "frequency_window_filter",
            ]
        };
    let solver_limitations: Vec<&'static str> =
        if gpu_cudss_floquet {
            vec![
                "single_nonzero_k",
                "nearest_frequency",
                "uniform_alpha_zero_scope",
                "anisotropy_and_dmi_tangent_terms_not_certified",
            ]
        } else if gpu_shared_domain_backend && gpu_scalable_selected_spectrum {
            let mut limitations = vec![
                "k0_only",
                "uniform_alpha_zero_scope",
                "anisotropy_and_dmi_tangent_terms_not_certified",
            ];
            let window_requested = matches!(
                plan.target,
                fullmag_ir::EigenTargetIR::FrequencyWindow { .. }
            );
            let window_certified = solver_diagnostics["window_complete"].as_bool() == Some(true)
                && solver_diagnostics["spectrum_completeness"].as_str() == Some("certified_window");
            if !open_airbox_k0 || (window_requested && !window_certified) {
                limitations.push("frequency_window_completeness_pending");
            }
            limitations
        } else if gpu_shared_domain_backend {
            vec![
                "k0_only",
                "uniform_alpha_zero_scope",
                "dense_device_validation_only",
                "scalable_selected_spectrum_unavailable",
            ]
        } else if gpu_k0_backend {
            vec![
                "k0_only",
                "no_demag",
                "macrospin_larmor_validation_slice",
            ]
        } else if shift_invert_backend {
            if operator_payload_is_dense == Some(true) {
                vec![
                    "dense_operator_payload",
                    "window_count_certification_pending",
                ]
            } else {
                vec!["window_count_certification_pending"]
            }
        } else {
            vec![
                "dense_operator_payload",
                "block_diagonal_2x2_contour_payload",
            ]
        };
    let mut cluster_sizes = BTreeMap::<u64, usize>::new();
    for mode in modes {
        *cluster_sizes.entry(mode.cluster_id).or_default() += 1;
    }

    // Keep the lane-independent operator and lane-specific v6 handoff
    // identities directly on every mode metadata record.  The manifest also
    // carries these values, but per-mode consumers (UI, parity and sidecar
    // validators) must not have to infer provenance through a global file.
    let mode_provenance_value = |key: &str| {
        solver_diagnostics
            .get(key)
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    };
    let mode_operator_input_signature = mode_provenance_value("operator_input_signature_sha256");
    let mode_phase_constraint = mode_provenance_value("phase_constraint_sha256");
    let mode_equilibrium_artifact = mode_provenance_value("equilibrium_artifact_sha256");
    let mode_linearization_state = mode_provenance_value("linearization_state_sha256");
    let mode_periodic_certificate = mode_provenance_value("periodic_mesh_certificate_sha256");
    let mode_nonshared_identity =
        mode_provenance_value("nonshared_floquet_operator_identity_sha256");
    let mode_nonshared_source = mode_provenance_value("nonshared_floquet_source_state_sha256");
    let mode_nonshared_matrix =
        mode_provenance_value("nonshared_floquet_matrix_pencil_sha256");
    let mode_relax_to_eigen_handoff = mode_provenance_value("relax_to_eigen_handoff_sha256");
    let mode_relax_to_eigen_source_mesh_topology =
        mode_provenance_value("relax_to_eigen_source_mesh_topology_sha256");
    let mode_source_mesh_topology = serde_json::json!(modal_source_mesh_topology.clone());
    let mode_assembly_kind = mode_provenance_value("assembly_kind");
    let mode_demag_kind = mode_provenance_value("demag_kind");
    let mode_boundary_gauge_digest = mode_provenance_value("boundary_gauge_digest");

    let has_fourier_projection = outputs.iter().any(|output| {
        matches!(
            output,
            OutputIR::EigenSpectrum {
                fourier_projection: Some(_),
                ..
            }
        )
    });
    let mut fourier_projector = if has_fourier_projection {
        // Audit H5: Always integrate Fourier projections with true lumped tet4
        // nodal magnetic volumes (V_e / 4 per node, summing to 100% of magnet volume)
        // rather than consistent P1 mass diagonals (V_e / 10, only 40% of volume).
        let volumes = fullmag_engine::fem::MeshTopology::from_ir(&plan.mesh)
            .map_err(|error| RunError {
                message: format!(
                    "O-8 Fourier projection requires valid mesh topology volumes: {error}"
                ),
            })?
            .magnetic_node_volumes;
        let mut projector = StreamingFourierProjector::from_outputs_with_context(
            outputs,
            &plan.mesh,
            &volumes,
            Some(&plan.material),
            &plan.object_segments,
            &plan.mesh_parts,
            sample_index,
        )?;
        if let Some(proj) = projector.as_mut() {
            proj.set_window_completeness_context(plan.count as usize, &plan.target);
        }
        projector
    } else {
        None
    };

    for (mode_index, mode) in modes.iter().enumerate() {
        let (real, imag, amplitude, phase, max_amplitude) =
            project_complex_2x2_mode_to_tangent_basis_with_periodic_map(
                equilibrium.len(),
                &reduction.active_nodes,
                &reduction.node_map,
                &reduction.node_phases,
                &mode.vector,
                bases,
            );
        let norm = mode
            .vector
            .iter()
            .map(|value| value.norm_sqr())
            .sum::<f64>()
            .sqrt();
        let dominant_polarization = classify_polarization(
            &amplitude,
            &reduction.active_nodes,
            equilibrium,
            max_amplitude,
        );
        let (
            tangent_leakage_mean_abs,
            tangent_leakage_max_abs,
            tangent_leakage_weighted_relative_l2,
        ) = mode_tangent_leakage(
            equilibrium,
            &real,
            &imag,
            &reduction.active_nodes,
            node_mass_weights,
        );
        diagnostic_modes.push(EigenDiagnosticModeRecord {
            sample_index,
            raw_mode_index: mode_index,
            branch_id: None,
            residual_absolute_l2: mode.residual_absolute_l2,
            residual_relative_l2: Some(mode.residual_relative_l2),
            residual_linf: mode.residual_linf,
            tangent_leakage_mean_abs: Some(tangent_leakage_mean_abs),
            tangent_leakage_max_abs: Some(tangent_leakage_max_abs),
            tangent_leakage_weighted_relative_l2,
        });
        let component_participation = modal_participation_for_mode(
            &participation_context,
            plan,
            &real,
            &imag,
            participation_solver_device,
        );
        let damping_included =
            matches!(plan.damping_policy, fullmag_ir::EigenDampingPolicyIR::Include);
        let frequency_imag_hz = if damping_included && mode.eigenvalue_real.is_finite() {
            mode.eigenvalue_real.abs() / std::f64::consts::TAU
        } else {
            0.0
        };
        let angular_frequency_imag_rad_per_s = frequency_imag_hz * std::f64::consts::TAU;
        let linewidth_fwhm_hz = 2.0 * frequency_imag_hz;
        if let Some(projector) = fourier_projector.as_mut() {
            projector.project_mode(
                mode_index,
                mode.frequency_hz,
                frequency_imag_hz,
                &real,
                &imag,
                u32::try_from(mode_index)
                    .ok()
                    .is_some_and(|index| requested_modes.contains(&index)),
            );
        }
        let has_native_q_phi_payload = !mode.q_vector.is_empty() || !mode.phi_vector.is_empty();
        let floquet_certificate = floquet_certificate_summary(mode)?;
        let mut mode_summary = serde_json::json!({
            "index": mode_index,
            "sample_index": sample_index,
            "cluster_id": mode.cluster_id,
            "cluster_size": cluster_sizes.get(&mode.cluster_id).copied().unwrap_or(1),
            "multiplicity": cluster_sizes.get(&mode.cluster_id).copied().unwrap_or(1),
            "frequency_hz": mode.frequency_hz,
            "frequency_real_hz": mode.frequency_hz,
            "frequency_imag_hz": frequency_imag_hz,
            "angular_frequency_rad_per_s": mode.omega_rad_s,
            "omega_rad_s": mode.omega_rad_s,
            "angular_frequency_imag_rad_per_s": angular_frequency_imag_rad_per_s,
            "eigenvalue_field_au_per_m": mode.omega_rad_s / plan.gyromagnetic_ratio,
            "eigenvalue_real": mode.eigenvalue_real,
            "eigenvalue_imag": mode.eigenvalue_imag,
            "phasor_convention": mode_phasor_convention,
            "eigenvalue_mapping": mode_eigenvalue_mapping,
            "norm": norm,
            "max_amplitude": max_amplitude,
            "residual_norm": mode.residual_absolute_l2,
            "residual_absolute_l2": mode.residual_absolute_l2,
            "residual_relative_l2": mode.residual_relative_l2,
            "residual_linf": mode.residual_linf,
            "block_residuals": native_modal_block_residuals(mode, solver_adapter_name),
            "mass_norm": mode.mass_norm,
            "q_dof_count": mode.q_vector.len(),
            "phi_dof_count": mode.phi_vector.len(),
            "native_q_phi_payload": has_native_q_phi_payload,
            "tangent_leakage_mean_abs": tangent_leakage_mean_abs,
            "tangent_leakage_max_abs": tangent_leakage_max_abs,
            "tangent_leakage_weighted_relative_l2": tangent_leakage_weighted_relative_l2,
            "gamma_rad_s_T": gamma_rad_s_t,
            "gamma0_rad_s_per_A_m": gamma0_rad_s_per_a_m,
            "mu0_T_m_per_A": mu0_t_m_per_a,
            "dominant_polarization": dominant_polarization,
            "k_vector": k_vector_json(plan.k_sampling.as_ref()),
            "external_field_a_per_m": plan.external_field,
            "assembly_kind": mode_assembly_kind.clone(),
            "demag_kind": mode_demag_kind.clone(),
            "boundary_gauge_digest": mode_boundary_gauge_digest.clone(),
            "operator_input_signature_sha256": mode_operator_input_signature.clone(),
            "phase_constraint_sha256": mode_phase_constraint.clone(),
            "equilibrium_artifact_sha256": mode_equilibrium_artifact.clone(),
            "linearization_state_sha256": mode_linearization_state.clone(),
            "periodic_mesh_certificate_sha256": mode_periodic_certificate.clone(),
            "nonshared_floquet_operator_identity_sha256": mode_nonshared_identity.clone(),
            "nonshared_floquet_source_state_sha256": mode_nonshared_source.clone(),
            "nonshared_floquet_matrix_pencil_sha256": mode_nonshared_matrix.clone(),
            "relax_to_eigen_handoff_sha256": mode_relax_to_eigen_handoff.clone(),
            "relax_to_eigen_source_mesh_topology_sha256":
                mode_relax_to_eigen_source_mesh_topology.clone(),
            "source_mesh_topology_sha256": mode_source_mesh_topology.clone(),
            "component_participation": component_participation.clone(),
        });
        if damping_included {
            if let Some(object) = mode_summary.as_object_mut() {
                object.insert(
                    "damping_rate_hz".to_string(),
                    serde_json::json!(frequency_imag_hz),
                );
                object.insert(
                    "linewidth_fwhm_hz".to_string(),
                    serde_json::json!(linewidth_fwhm_hz),
                );
            }
        }
        if let Some(certificate) = floquet_certificate.as_ref() {
            merge_object_fields(&mut mode_summary, certificate);
        }
        modes_summary.push(mode_summary.clone());

        if requested_modes.contains(&(mode_index as u32)) {
            if let Some(certificate) = floquet_certificate.as_ref() {
                if certificate
                    .get("potential_representation")
                    .and_then(serde_json::Value::as_str)
                    == Some("doubled_real_split_complex_coefficients")
                {
                    let potential_bytes =
                        floquet_potential_payload_bytes(&mode.floquet_potential_real_split)?;
                    auxiliary_artifacts.push(AuxiliaryArtifact {
                        relative_path: floquet_potential_payload_path(
                            sample_index,
                            mode_index as u64,
                        ),
                        bytes: potential_bytes,
                    });
                }
            }
            let legacy_payload_if_requested = if emit_legacy_compat {
                let q_real = mode
                    .q_vector
                    .iter()
                    .map(|value| value.re)
                    .collect::<Vec<_>>();
                let q_imag = mode
                    .q_vector
                    .iter()
                    .map(|value| value.im)
                    .collect::<Vec<_>>();
                let phi_real = mode
                    .phi_vector
                    .iter()
                    .map(|value| value.re)
                    .collect::<Vec<_>>();
                let phi_imag = mode
                    .phi_vector
                    .iter()
                    .map(|value| value.im)
                    .collect::<Vec<_>>();
                let mut payload = serde_json::json!({
                    "index": mode_index,
                    "sample_index": sample_index,
                    "frequency_hz": mode.frequency_hz,
                    "frequency_real_hz": mode.frequency_hz,
                    "frequency_imag_hz": frequency_imag_hz,
                    "angular_frequency_rad_per_s": mode.omega_rad_s,
                    "omega_rad_s": mode.omega_rad_s,
                    "angular_frequency_imag_rad_per_s": angular_frequency_imag_rad_per_s,
                    "eigenvalue_real": mode.eigenvalue_real,
                    "eigenvalue_imag": mode.eigenvalue_imag,
                    "phasor_convention": mode_phasor_convention,
                    "eigenvalue_mapping": mode_eigenvalue_mapping,
                    "max_amplitude": max_amplitude,
                    "residual_norm": mode.residual_absolute_l2,
                    "residual_absolute_l2": mode.residual_absolute_l2,
                    "residual_relative_l2": mode.residual_relative_l2,
                    "residual_linf": mode.residual_linf,
                    "cluster_id": mode.cluster_id,
                    "cluster_size": cluster_sizes.get(&mode.cluster_id).copied().unwrap_or(1),
                    "multiplicity": cluster_sizes.get(&mode.cluster_id).copied().unwrap_or(1),
                    "block_residuals": native_modal_block_residuals(mode, solver_adapter_name),
                    "mass_norm": mode.mass_norm,
                    "q_dof_count": mode.q_vector.len(),
                    "phi_dof_count": mode.phi_vector.len(),
                    "native_q_phi_payload": has_native_q_phi_payload,
                    "q_real": q_real,
                    "q_imag": q_imag,
                    "phi_real": phi_real,
                    "phi_imag": phi_imag,
                    "tangent_leakage_mean_abs": tangent_leakage_mean_abs,
                    "tangent_leakage_max_abs": tangent_leakage_max_abs,
                    "tangent_leakage_weighted_relative_l2": tangent_leakage_weighted_relative_l2,
                    "gamma_rad_s_T": gamma_rad_s_t,
                    "gamma0_rad_s_per_A_m": gamma0_rad_s_per_a_m,
                    "mu0_T_m_per_A": mu0_t_m_per_a,
                    "normalization": normalization_label(plan.normalization),
                    "damping_policy": damping_policy_label(plan.damping_policy),
                    "solver_backend": solver_backend,
                    "solver_kind": solver_kind,
                    "solver_notes": solver_notes,
                    "solver_capabilities": solver_capabilities,
                    "solver_limitations": solver_limitations,
                    "dominant_polarization": dominant_polarization,
                    "k_vector": k_vector_json(plan.k_sampling.as_ref()),
                    "external_field_a_per_m": plan.external_field,
                    "assembly_kind": mode_assembly_kind,
                    "demag_kind": mode_demag_kind,
                    "boundary_gauge_digest": mode_boundary_gauge_digest,
                    "operator_input_signature_sha256": mode_operator_input_signature,
                    "phase_constraint_sha256": mode_phase_constraint,
                    "equilibrium_artifact_sha256": mode_equilibrium_artifact,
                    "linearization_state_sha256": mode_linearization_state,
                    "periodic_mesh_certificate_sha256": mode_periodic_certificate,
                    "nonshared_floquet_operator_identity_sha256": mode_nonshared_identity,
                    "nonshared_floquet_source_state_sha256": mode_nonshared_source,
                    "nonshared_floquet_matrix_pencil_sha256": mode_nonshared_matrix,
                    "relax_to_eigen_handoff_sha256": mode_relax_to_eigen_handoff,
                    "relax_to_eigen_source_mesh_topology_sha256":
                        mode_relax_to_eigen_source_mesh_topology,
                    "source_mesh_topology_sha256": mode_source_mesh_topology.clone(),
                    "node_mass_weights": node_mass_weights,
                    "real": real,
                    "imag": imag,
                    "amplitude": amplitude,
                    "phase": phase,
                    "component_participation": component_participation,
                });
                if damping_included {
                    if let Some(object) = payload.as_object_mut() {
                        object.insert(
                            "damping_rate_hz".to_string(),
                            serde_json::json!(frequency_imag_hz),
                        );
                        object.insert(
                            "linewidth_fwhm_hz".to_string(),
                            serde_json::json!(linewidth_fwhm_hz),
                        );
                    }
                }
                if let Some(certificate) = floquet_certificate.as_ref() {
                    merge_object_fields(&mut payload, certificate);
                }
                Some(payload)
            } else {
                let _ = phase;
                None
            };
            prepared_typed_modes.push(PreparedTypedModalMode {
                raw_mode_index: mode_index as u64,
                mode_index,
                real,
                imag,
                amplitude,
                legacy_payload_if_requested,
            });
        }
    }

    let summary_payload = serde_json::json!({
        "study_kind": "eigenmodes",
        "solver_backend": solver_backend,
        "solver_kind": solver_kind,
        "solver_notes": solver_notes,
        "solver_capabilities": solver_capabilities,
        "solver_limitations": solver_limitations,
        "mesh_name": plan.mesh_name,
        "sample_index": sample_index,
        "mode_count": modes_summary.len(),
        "normalization": normalization_label(plan.normalization),
        "damping_policy": damping_policy_label(plan.damping_policy),
        "spin_wave_bc": spin_wave_bc_label(plan.spin_wave_bc.clone()),
        "boundary_config": spin_wave_bc_json(&plan.spin_wave_bc),
        "equilibrium_source": equilibrium_source_json(&plan.equilibrium),
        "included_terms": {
            "exchange": plan.enable_exchange,
            "demag": plan.enable_demag,
            "zeeman": plan.external_field.is_some(),
            "interfacial_dmi": plan.interfacial_dmi.is_some(),
            "bulk_dmi": plan.bulk_dmi.is_some(),
            "surface_anisotropy": plan.spin_wave_bc.surface_anisotropy_ks().is_some(),
        },
        "operator": {
            "kind": plan.operator.kind.fem_diagnostic_name(),
            "include_demag": plan.operator.include_demag,
        },
        "solver_diagnostics": solver_diagnostics,
        "k_sampling": k_vector_json(plan.k_sampling.as_ref()),
        "node_mass_weights": node_mass_weights,
        "relaxation_steps": relaxation_steps,
        "modes": modes_summary,
    });

    if wants_spectrum {
        auxiliary_artifacts.push(json_artifact("eigen/spectrum.json", &summary_payload)?);
    }
    if let Some(projector) = fourier_projector {
        auxiliary_artifacts.extend(projector.into_artifacts()?);
    }
    auxiliary_artifacts.push(json_artifact(
        "eigen/metadata/eigen_summary.json",
        &summary_payload,
    )?);
    auxiliary_artifacts.push(json_artifact(
        "eigen/metadata/normalization.json",
        &serde_json::json!({
            "normalization": normalization_label(plan.normalization),
            "mode_count": summary_payload["mode_count"],
        }),
    )?);
    auxiliary_artifacts.push(json_artifact(
        "eigen/metadata/equilibrium_source.json",
        &equilibrium_source_json(&plan.equilibrium),
    )?);
    if let Some(state) = linearization_state {
        let (equilibrium_artifact_path, linearization_state_path) =
            published_state_artifact_paths.as_ref().ok_or_else(|| RunError {
                message: "linearization_state_artifact_paths_missing".to_string(),
            })?;
        auxiliary_artifacts.push(json_artifact(
            equilibrium_artifact_path,
            &state.equilibrium_artifact,
        )?);
        auxiliary_artifacts.push(json_artifact(
            linearization_state_path,
            &state.linearization_state,
        )?);
        if source_relax_handoff.is_some_and(|handoff| handoff.verified_replay().is_some()) {
            let source_relax_handoff = source_relax_handoff.expect("verified handoff is present");
            let identity = linearization_identity_v2.as_ref().ok_or_else(|| RunError {
                message: "linearization_identity_v2_missing_for_verified_handoff".to_string(),
            })?;
            append_exact_signed_sidecar(
                &mut auxiliary_artifacts,
                &identity.accepted_fields_path,
                source_relax_handoff
                    .verified_replay()
                    .ok_or_else(|| RunError {
                        message:
                            "linearization_identity_missing_verified_replay_payload".to_string(),
                    })?
                    .accepted_fields_json
                    .clone(),
            )?;
            append_exact_signed_sidecar(
                &mut auxiliary_artifacts,
                &identity.certified_fields_path,
                source_relax_handoff
                    .verified_replay()
                    .ok_or_else(|| RunError {
                        message:
                            "linearization_identity_missing_verified_replay_payload".to_string(),
                    })?
                    .certified_fields_json
                    .clone(),
            )?;
            append_exact_signed_sidecar(
                &mut auxiliary_artifacts,
                &identity.recomputed_certificate_path,
                source_relax_handoff
                    .verified_replay()
                    .ok_or_else(|| RunError {
                        message:
                            "linearization_identity_missing_verified_replay_payload".to_string(),
                    })?
                    .recomputed_certificate_json
                    .clone(),
            )?;
            append_exact_signed_sidecar(
                &mut auxiliary_artifacts,
                &format!(
                    "eigen/metadata/sample_{sample_index:04}/linearization_identity.v2.json"
                ),
                serde_json::to_vec_pretty(&identity).map_err(|error| RunError {
                    message: format!(
                        "linearization_identity_v2_serialization_failed: {error}"
                    ),
                })?,
            )?;
            append_exact_signed_sidecar(
                &mut auxiliary_artifacts,
                &format!(
                    "eigen/metadata/sample_{sample_index:04}/linearization_identity_preimage.v1.json"
                ),
                super::eigen_equilibrium_contract::linearization_identity_v2_preimage_sidecar_bytes(
                    identity,
                )?,
            )?;
            append_exact_signed_sidecar(
                &mut auxiliary_artifacts,
                &super::eigen_equilibrium_contract::consumer_plan_snapshot_relative_path(
                    sample_index,
                ),
                consumer_plan_snapshot_bytes
                    .as_ref()
                    .ok_or_else(|| RunError {
                        message: "consumer_plan_snapshot_bytes_missing_for_verified_handoff"
                            .to_string(),
                    })?
                    .clone(),
            )?;
            append_exact_signed_sidecar(
                &mut auxiliary_artifacts,
                &super::eigen_equilibrium_contract::
                    fem_relaxation_producer_provenance_sample_relative_path(sample_index),
                source_relax_handoff.producer_provenance_sidecar_bytes()?,
            )?;
        }
    }
    if let Some(provenance) = nonshared_floquet_provenance {
        for sidecar in &provenance.sidecars {
            append_exact_signed_sidecar(
                &mut auxiliary_artifacts,
                &sidecar.relative_path,
                sidecar.bytes.clone(),
            )?;
        }
    }

    if wants_dispersion {
        let visualizable_mode_indices = requested_modes
            .iter()
            .copied()
            .map(u64::from)
            .collect::<BTreeSet<_>>();
        let k_vector = k_vector_json(plan.k_sampling.as_ref());
        auxiliary_artifacts.push(json_artifact(
            "eigen/dispersion/path.json",
            &serde_json::json!({
                "sampling": plan.k_sampling,
                "k_vector": k_vector,
            }),
        )?);
        auxiliary_artifacts.push(AuxiliaryArtifact {
            relative_path: "eigen/dispersion/branch_table.csv".to_string(),
            bytes: dispersion_csv(plan.k_sampling.as_ref(), &summary_payload["modes"]).into_bytes(),
        });
        auxiliary_artifacts.push(AuxiliaryArtifact {
            relative_path: "eigen/dispersion.csv".to_string(),
            bytes: dispersion_v2_csv(
                sample_index,
                &modal_sample_id(plan, sample_index),
                plan.k_sampling.as_ref(),
                &summary_payload["modes"],
                &visualizable_mode_indices,
            )
            .into_bytes(),
        });
    }
    if let Some(request) = diagnostics_request {
        let native_diagnostics = summary_payload.get("solver_diagnostics");
        let sample = EigenDiagnosticSampleRecord {
            sample_index,
            computed_mode_count: diagnostic_modes.len(),
            modes: diagnostic_modes,
            mass_orthogonality: canonical_mass_orthogonality_rows(
                native_diagnostics,
                sample_index,
            ),
        };
        let transport_geometry = modal_tangent_transport_diagnostics(plan);
        let sample_transport = sample_transport_metadata(
            sample_index,
            solver_kind,
            native_diagnostics,
            Some(&transport_geometry),
        );
        let transport = common_transport_metadata(
            solver_kind,
            "single_sample_solver",
            &[sample_transport],
        );
        let diagnostics = build_eigen_diagnostics_v2(
            solver_kind,
            "single_sample_solver",
            &[sample],
            &[],
            request,
            Some(plan.count as usize),
            Some(&transport),
        );
        auxiliary_artifacts.push(json_artifact(
            "eigen/diagnostics.v2.json",
            &diagnostics,
        )?);
    }
    let written_bundle = {
        let summary_modes = summary_payload["modes"]
            .as_array()
            .ok_or_else(|| RunError {
                message: "summary_payload missing modes array".to_string(),
            })?;
        let typed_modes: Vec<TypedModalEmissionMode<'_>> = prepared_typed_modes
            .iter()
            .map(|entry| TypedModalEmissionMode {
                raw_mode_index: entry.raw_mode_index,
                summary: &summary_modes[entry.mode_index],
                real: &entry.real,
                imag: &entry.imag,
                amplitude: &entry.amplitude,
                q_vector: &modes[entry.mode_index].q_vector,
                phi_vector: &modes[entry.mode_index].phi_vector,
                legacy_payload_if_requested: entry.legacy_payload_if_requested.clone(),
            })
            .collect();
        write_eigen_v2_bundle_typed(
            plan,
            &summary_payload,
            &typed_modes,
            node_mass_weights,
            &requested_modes,
            &mut auxiliary_artifacts,
            sample_index,
            outputs,
            defer_mode_output_selection_binding,
        )?
    };
    auxiliary_artifacts
        .retain(|artifact| artifact.relative_path != "eigen/diagnostics/solver.v1.json");
    auxiliary_artifacts.push(json_artifact(
        "eigen/diagnostics/solver.v1.json",
        &summary_payload["solver_diagnostics"],
    )?);
    Ok((auxiliary_artifacts, written_bundle))
}

pub(super) fn execution_provenance(plan: &FemEigenPlanIR, used_gpu: bool) -> ExecutionProvenance {
    let engine = if used_gpu {
        format!("gpu_cusolver_fem_eigen/{}", solver_kind_label(plan))
    } else {
        format!("cpu_baseline_fem_eigen/{}", solver_kind_label(plan))
    };
    let resolved_demag = resolved_demag_realization(plan);
    ExecutionProvenance {
        execution_engine: engine,
        // FEM eigen baseline currently executes in double precision.
        precision: "double".to_string(),
        demag_operator_kind: resolved_demag.map(|r| r.provenance_name().to_string()),
        requested_demag_realization: if plan.enable_demag {
            plan.demag_realization
                .map(|requested| demag_realization_label(requested).to_string())
        } else {
            None
        },
        resolved_demag_realization: resolved_demag
            .map(|resolved| demag_realization_label(resolved).to_string()),
        fft_backend: None,
        device_name: None,
        compute_capability: None,
        cuda_driver_version: None,
        cuda_runtime_version: None,
        ..Default::default()
    }
}

pub(super) fn native_modal_execution_provenance(plan: &FemEigenPlanIR) -> ExecutionProvenance {
    let resolved_demag = resolved_demag_realization(plan);
    ExecutionProvenance {
        execution_engine: format!("native_fem_modal_eigen/{NATIVE_CPU_MODAL_WINDOW_SOLVER_KIND}"),
        precision: "double".to_string(),
        demag_operator_kind: resolved_demag.map(|r| r.provenance_name().to_string()),
        requested_demag_realization: if plan.enable_demag {
            plan.demag_realization
                .map(|requested| demag_realization_label(requested).to_string())
        } else {
            None
        },
        resolved_demag_realization: resolved_demag
            .map(|resolved| demag_realization_label(resolved).to_string()),
        fft_backend: None,
        device_name: None,
        compute_capability: None,
        cuda_driver_version: None,
        cuda_runtime_version: None,
        ..Default::default()
    }
}

pub(super) fn native_gpu_modal_shared_domain_execution_provenance(
    plan: &FemEigenPlanIR,
    attestation: Option<&native_fem::NativeModalGpuAttestation>,
) -> ExecutionProvenance {
    let resolved_demag = resolved_demag_realization(plan);
    let floquet = attestation.map_or_else(
        || native_gpu_modal_window_has_floquet_dynamic_demag_path(plan),
        |value| {
            value.operator_kind == native_fem::NativeModalGpuOperatorKind::AugmentedFloquetCudssCuda
        },
    );
    let solver_kind = if floquet {
        FLOQUET_GPU_CUDSS_ADAPTER
    } else {
        NATIVE_GPU_MODAL_SHARED_DOMAIN_SOLVER_KIND
    };
    let augmented = floquet || attestation.is_some_and(|value| {
        value.operator_kind == native_fem::NativeModalGpuOperatorKind::AugmentedRobinCudssCuda
    });
    let hypre_device = attestation.filter(|_| !augmented);
    ExecutionProvenance {
        execution_engine: format!("native_fem_modal_eigen/{solver_kind}"),
        precision: "double".to_string(),
        demag_operator_kind: resolved_demag.map(|r| r.provenance_name().to_string()),
        requested_demag_realization: if plan.enable_demag {
            plan.demag_realization
                .map(|requested| demag_realization_label(requested).to_string())
        } else {
            None
        },
        resolved_demag_realization: resolved_demag
            .map(|resolved| demag_realization_label(resolved).to_string()),
        device_name: attestation.map(|value| value.device_name.clone()),
        compute_capability: attestation.map(|value| {
            format!(
                "{}.{}",
                value.compute_capability_major, value.compute_capability_minor
            )
        }),
        cuda_driver_version: attestation
            .and_then(|value| value.cuda_driver_version.try_into().ok()),
        cuda_runtime_version: attestation
            .and_then(|value| value.cuda_runtime_version.try_into().ok()),
        mfem_version: attestation.map(|value| value.mfem_version.clone()),
        hypre_version: hypre_device.map(|value| value.hypre_version.clone()),
        fem_execution_mode: attestation.map(|_| {
            if augmented {
                "full_gpu_modal_augmented_cudss"
            } else {
                "full_gpu_modal_matrix_free"
            }
            .to_string()
        }),
        fem_gpu_qualification_status: attestation.map(|_| "source_visible".to_string()),
        fem_data_residency: attestation.map(|_| "device_source_of_truth".to_string()),
        uses_cuda_kernels: attestation.map(|_| true),
        uses_gpu_poisson: attestation.map(|_| true),
        fem_demag_operator_mode: attestation.map(|_| {
            if augmented {
                "poisson_airbox_augmented_cudss_cuda"
            } else {
                "poisson_airbox_schur_cuda"
            }
            .to_string()
        }),
        hypre_execution_policy: hypre_device.map(|_| "device".to_string()),
        demag_residency: attestation.map(|_| "device".to_string()),
        hot_loop_host_sync_count: attestation.map(|value| {
            value.hot_loop_computational_host_syncs + value.hot_loop_scalar_telemetry_syncs
        }),
        hot_loop_compute_h2d_bytes: attestation.map(|value| value.hot_loop_computational_h2d_bytes),
        hot_loop_compute_d2h_bytes: attestation.map(|value| value.hot_loop_computational_d2h_bytes),
        hot_loop_compute_host_sync_count: attestation
            .map(|value| value.hot_loop_computational_host_syncs),
        hot_loop_control_scalar_d2h_bytes: attestation
            .map(|value| value.hot_loop_scalar_telemetry_d2h_bytes),
        hot_loop_control_scalar_host_sync_count: attestation
            .map(|value| value.hot_loop_scalar_telemetry_syncs),
        ..Default::default()
    }
}

pub(super) fn native_gpu_k0_kittel_execution_provenance(
    plan: &FemEigenPlanIR,
) -> ExecutionProvenance {
    let resolved_demag = resolved_demag_realization(plan);
    ExecutionProvenance {
        execution_engine: format!("native_fem_modal_eigen/{NATIVE_GPU_K0_KITTEL_SOLVER_KIND}"),
        precision: "double".to_string(),
        demag_operator_kind: resolved_demag.map(|r| r.provenance_name().to_string()),
        requested_demag_realization: if plan.enable_demag {
            plan.demag_realization
                .map(|requested| demag_realization_label(requested).to_string())
        } else {
            None
        },
        resolved_demag_realization: resolved_demag
            .map(|resolved| demag_realization_label(resolved).to_string()),
        fft_backend: None,
        device_name: Some("cuda".to_string()),
        compute_capability: None,
        cuda_driver_version: None,
        cuda_runtime_version: None,
        ..Default::default()
    }
}
