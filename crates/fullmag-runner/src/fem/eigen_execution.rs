use super::eigen_capability::{
    modal_solver_policy_has_controls, modal_solver_policy_native_path_supported,
    native_cpu_modal_window_enabled, native_cpu_modal_window_has_floquet_dynamic_demag_path,
    native_gpu_modal_window_has_floquet_dynamic_demag_path,
    native_gpu_k0_kittel_modal_supported, native_gpu_shared_domain_modal_supported,
};
use super::eigen_certificate::{modal_participation_for_mode, modal_participation_mesh_context};
use super::eigen_constants::{FLOQUET_DYNAMIC_DEMAG_UNSUPPORTED, NATIVE_GPU_K0_KITTEL_SOLVER_KIND};
use super::eigen_equilibrium::{
    bind_stage_continuation_artifacts, materialize_equilibrium_shared,
    prepare_single_k_stage_continuation,
};
use super::eigen_equilibrium_contract::{
    AcceptedFemEigenEquilibriumHandoff, AcceptedFemRelaxExactArtifacts,
    AcceptedFemRelaxStageHandoff, FemRelaxationProducerStageIdentity,
};
use super::eigen_execution_resolution::{FemEigenExecutionLane, PlannedFemEigenExecution};
use super::eigen_path::EigenPathPotentialPublication;
use super::eigen_math::{
    angular_frequency_from_eigenvalue, angular_frequency_from_raw_eigenvalue, norm,
};
use super::eigen_native_artifacts::{
    execution_provenance, native_gpu_k0_kittel_execution_provenance,
    native_modal_artifacts_with_selection_binding,
};
use super::eigen_native_result::{
    complex_block_mass_norm, gyrotropic_pencil_residual_norms, normalize_complex_block_mode,
    validate_native_modal_lambda_frequency_mapping, NativeModalEigenpair,
};
use super::eigen_native_window::{
    build_nonshared_floquet_provenance_from_complex,
    execute_native_cpu_modal_window_from_bloch_floquet_complex_with_provenance,
    execute_native_modal_window,
    gyrotropic_matrix_row_major_from_tangent_mass, node_mass_weights_from_tangent_mass,
};
use super::eigen_operator::{
    assemble_full_2x2_operator_real, assemble_projected_full_2x2_operator_complex,
    assemble_projected_scalar_operator_complex, assemble_projected_scalar_operator_real,
};
use super::eigen_output::{
    classify_polarization, damping_imaginary_factor, damping_policy_label, dispersion_csv,
    dispersion_v2_csv, equilibrium_source_json, json_artifact, k_vector_json,
    merge_modal_transport_diagnostics, modal_sample_id, modal_tangent_transport_diagnostics,
    normalization_label, reference_modal_method_evidence, requested_mode_indices_for_result,
    resolve_modal_storage_profile, solver_capabilities, solver_kind_label, solver_limitations,
    solver_notes, spin_wave_bc_json, spin_wave_bc_label, write_eigen_v2_bundle_typed,
    StreamingFourierProjector, TypedModalEmissionMode,
};
use super::eigen_policy::{
    native_modal_damping_policy, native_modal_effective_alpha,
    native_modal_equilibrium_source_kind,
    native_modal_frequency_max_hz, native_modal_frequency_min_hz, native_modal_k_vector,
    native_modal_solver_policy, native_modal_spin_wave_bc_kind, native_modal_target_frequency_hz,
    native_modal_target_kind, resolved_demag_realization, shared_domain_k0_modal_requested,
};
use super::eigen_progress::{emit_fem_eigen_progress, FemEigenProgress, FemEigenProgressCallback};
use super::eigen_projection::{
    project_2x2_mode_to_tangent_basis, project_complex_2x2_mode_to_tangent_basis,
    project_complex_mode_to_tangent_basis, project_real_mode_to_tangent_basis, tangent_bases,
};
use super::eigen_reduction::build_reduction_map;
use super::eigen_reference_gate::{
    reject_reference_anisotropic_stiffness, reject_reference_dmi, reject_unassembled_dynamic_demag,
};
use super::eigen_shared_domain::{
    native_shared_domain_magnetic_assembly_available, native_shared_domain_magnetic_assembly_error,
    shared_domain_k0_runtime_unavailable_error, validate_eigen_equilibrium_certificate,
};
use crate::eigen::diagnostic_artifact::{
    build_eigen_diagnostics_v2, canonical_mass_orthogonality_rows, common_transport_metadata,
    sample_transport_metadata, EigenDiagnosticModeRecord, EigenDiagnosticSampleRecord,
};
use crate::eigen::output_selection::eigen_diagnostics_request;
use super::eigen_solve::{
    gpu_solve_real_symmetric_eigenpairs, mode_tangent_leakage, orthogonality_rows_json,
    solve_complex_hermitian_eigenpairs, solve_real_symmetric_eigenpairs, SparseEigenSolveOutcome,
    solve_real_symmetric_eigenpairs_sparse, sparse_lobpcg_candidate_count, SPARSE_EIGEN_THRESHOLD,
};
use super::eigen_sweep::{
    bias_field_branch_tracking_requested, bias_field_sweep_requested,
    execute_bias_field_sweep_with_planned_publication, execute_bias_field_sweep_with_publication,
};
use crate::native_fem;
use crate::types::AuxiliaryArtifact;
use crate::types::ExecutedRun;
use crate::types::RunError;
use crate::types::RunResult;
use crate::types::RunStatus;
use crate::types::StepAction;
use crate::types::StepStats;
use fullmag_engine::Vector3;
use fullmag_engine::MU0;
use fullmag_ir::EigenDampingPolicyIR;
use fullmag_ir::ExecutionMode;
use fullmag_ir::FemEigenPlanIR;
use fullmag_ir::OutputIR;
use fullmag_ir::SpinWaveBoundaryConditionIR;
use fullmag_ir::SpinWaveBoundaryKindIR;
use fullmag_ir::{IntegratorChoice, RelaxStopIR, RelaxationAlgorithmIR, RelaxationControlIR};
use num_complex::Complex64;
use std::collections::BTreeSet;

use crate::dispatch::FemEngine;

const GPU_UNIFORM_MODE_RESIDUAL_TOLERANCE: f64 = 1.0e-8;

pub(super) fn validate_modal_solver_policy_admission(
    plan: &FemEigenPlanIR,
    try_gpu: bool,
    use_native_modal_production: bool,
) -> Result<(), RunError> {
    if modal_solver_policy_has_controls(plan)
        && (!use_native_modal_production
            || !modal_solver_policy_native_path_supported(plan, try_gpu))
    {
        return Err(RunError {
            message: "modal_solver_policy_requires_native_petsc_slepc_path: reference dense/LOBPCG paths do not implement solver overrides"
                .to_string(),
        });
    }
    Ok(())
}

pub(crate) fn reject_unsupported_floquet_dynamic_demag(
    spin_wave_bc: &SpinWaveBoundaryConditionIR,
    include_demag: bool,
) -> Result<(), RunError> {
    if include_demag && matches!(spin_wave_bc.kind(), SpinWaveBoundaryKindIR::Floquet) {
        return Err(RunError {
            message: FLOQUET_DYNAMIC_DEMAG_UNSUPPORTED.to_string(),
        });
    }
    Ok(())
}

/// Execute one k-path sample while keeping private tracking outputs separate
/// from the public selector that controls expensive phi/H sidecar generation.
pub(super) fn execute_fem_eigen_path_single_k(
    execution: PlannedFemEigenExecution<'_>,
    plan: &FemEigenPlanIR,
    tracking_outputs: &[OutputIR],
    potential_publication: &EigenPathPotentialPublication,
    progress: Option<&mut FemEigenProgressCallback<'_>>,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    let lane = execution.lane();
    if bias_field_sweep_requested(plan) {
        return execute_bias_field_sample_with_potential_publication(
            plan,
            tracking_outputs,
            lane,
            progress,
            artifact_sample_index,
            execution.resolution().map(|_| execution),
            producer_identity,
            Some(potential_publication),
        );
    }

    if execution.resolution().is_some() {
        if let Some(handoff) = source_relax_handoff {
            validate_modal_solver_policy_admission(
                plan,
                lane == FemEigenExecutionLane::Gpu,
                true,
            )?;
            let prepared = prepare_single_k_stage_continuation(plan, handoff)?;
            validate_planned_execution(execution, &prepared)?;
            let mut run = execute_fem_eigen_inner_with_potential_publication(
                &prepared,
                tracking_outputs,
                lane == FemEigenExecutionLane::Gpu,
                true,
                progress,
                artifact_sample_index,
                state_artifact_sample_index,
                None,
                None,
                Some(handoff),
                Some(execution),
                Some(potential_publication),
            )?;
            bind_stage_continuation_artifacts(&mut run, &prepared, handoff)?;
            return Ok(run);
        }
        validate_planned_execution(execution, plan)?;
        validate_modal_solver_policy_admission(
            plan,
            lane == FemEigenExecutionLane::Gpu,
            true,
        )?;
        return execute_fem_eigen_inner_with_potential_publication(
            plan,
            tracking_outputs,
            lane == FemEigenExecutionLane::Gpu,
            true,
            progress,
            artifact_sample_index,
            state_artifact_sample_index,
            None,
            None,
            None,
            Some(execution),
            Some(potential_publication),
        );
    }

    match lane {
        FemEigenExecutionLane::Cpu => {
            validate_modal_solver_policy_admission(
                plan,
                false,
                native_cpu_modal_window_enabled(plan),
            )?;
            if let Some(handoff) = source_relax_handoff {
                let prepared = prepare_single_k_stage_continuation(plan, handoff)?;
                let mut run = execute_fem_eigen_inner_with_potential_publication(
                    &prepared,
                    tracking_outputs,
                    false,
                    native_cpu_modal_window_enabled(&prepared),
                    progress,
                    artifact_sample_index,
                    state_artifact_sample_index,
                    None,
                    None,
                    Some(handoff),
                    None,
                    Some(potential_publication),
                )?;
                bind_stage_continuation_artifacts(&mut run, &prepared, handoff)?;
                Ok(run)
            } else {
                execute_fem_eigen_inner_with_potential_publication(
                    plan,
                    tracking_outputs,
                    false,
                    native_cpu_modal_window_enabled(plan),
                    progress,
                    artifact_sample_index,
                    state_artifact_sample_index,
                    None,
                    None,
                    None,
                    None,
                    Some(potential_publication),
                )
            }
        }
        FemEigenExecutionLane::Gpu => {
            if source_relax_handoff.is_none()
                && shared_domain_k0_modal_requested(plan)
                && !native_shared_domain_magnetic_assembly_available(plan)
            {
                let mut error = shared_domain_k0_runtime_unavailable_error();
                if let Some(detail) = native_shared_domain_magnetic_assembly_error(plan) {
                    error.message.push_str("; producer validation: ");
                    error.message.push_str(&detail);
                }
                return Err(error);
            }
            if source_relax_handoff.is_none() && native_gpu_k0_kittel_modal_supported(plan) {
                return execute_native_gpu_k0_kittel_modal(
                    plan,
                    tracking_outputs,
                    progress,
                    None,
                    artifact_sample_index,
                    state_artifact_sample_index,
                    true,
                );
            }
            validate_modal_solver_policy_admission(plan, true, true)?;
            if let Some(handoff) = source_relax_handoff {
                let prepared = prepare_single_k_stage_continuation(plan, handoff)?;
                if !native_gpu_shared_domain_modal_supported(&prepared)
                    && !native_gpu_modal_window_has_floquet_dynamic_demag_path(&prepared)
                {
                    return Err(RunError {
                        message: "relax_to_eigen_handoff_requires_shared_domain_modal_execution"
                            .to_string(),
                    });
                }
                let mut run = execute_fem_eigen_inner_with_potential_publication(
                    &prepared,
                    tracking_outputs,
                    true,
                    true,
                    progress,
                    artifact_sample_index,
                    state_artifact_sample_index,
                    None,
                    None,
                    Some(handoff),
                    None,
                    Some(potential_publication),
                )?;
                bind_stage_continuation_artifacts(&mut run, &prepared, handoff)?;
                Ok(run)
            } else if native_gpu_shared_domain_modal_supported(plan) {
                execute_fem_eigen_inner_with_potential_publication(
                    plan,
                    tracking_outputs,
                    true,
                    true,
                    progress,
                    artifact_sample_index,
                    state_artifact_sample_index,
                    None,
                    None,
                    None,
                    None,
                    Some(potential_publication),
                )
            } else {
                execute_gpu_fem_eigen_with_handoff_and_progress_and_producer_identity(
                    plan,
                    tracking_outputs,
                    progress,
                    None,
                    artifact_sample_index,
                    state_artifact_sample_index,
                    producer_identity,
                )
            }
        }
    }
}

#[allow(dead_code)]
pub(crate) fn execute_baseline_fem_eigen(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
) -> Result<ExecutedRun, RunError> {
    execute_fem_eigen_inner(plan, outputs, false, false, None, 0, None, None, None, None, None)
}

#[allow(dead_code)]
pub(crate) fn execute_baseline_fem_eigen_with_progress(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: &mut FemEigenProgressCallback<'_>,
) -> Result<ExecutedRun, RunError> {
    execute_fem_eigen_inner(
        plan,
        outputs,
        false,
        false,
        Some(progress),
        0,
        None,
        None,
        None,
        None,
        None,
    )
}

/// Execute every declared physics-owned bias-field sample as an independent
/// solve.  A sweep owns its per-sample equilibrium state, so a single global
/// relax-stage handoff must not be applied to the sweep as a whole.
fn execute_bias_field_sweep(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    try_gpu: bool,
    progress: Option<&mut FemEigenProgressCallback<'_>>,
) -> Result<ExecutedRun, RunError> {
    execute_bias_field_sweep_with_producer_identity(
        plan,
        outputs,
        try_gpu,
        progress,
        None,
    )
}

fn execute_bias_field_sweep_with_producer_identity(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    try_gpu: bool,
    mut progress: Option<&mut FemEigenProgressCallback<'_>>,
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    let track_publication = bias_field_branch_tracking_requested(outputs);
    let sample_outputs = if track_publication {
        super::eigen_path::eigen_path_tracking_outputs(outputs, plan.count)
    } else {
        outputs.to_vec()
    };
    let engine = if try_gpu {
        FemEngine::NativeGpu
    } else {
        FemEngine::CpuNative
    };
    execute_bias_field_sweep_with_publication(
        plan,
        outputs,
        engine,
        track_publication,
        |sample_plan, sample_position| {
        let potential_publication = super::eigen_path::EigenPathPotentialPublication {
            outputs: outputs.to_vec(),
            sample_index: sample_position,
            sample_label: None,
        };
        execute_bias_field_sample_with_potential_publication(
            sample_plan,
            &sample_outputs,
            if try_gpu { FemEigenExecutionLane::Gpu } else { FemEigenExecutionLane::Cpu },
            progress.as_deref_mut(),
            sample_position,
            None,
            producer_identity,
            Some(&potential_publication),
        )
    })
}

fn execute_planned_bias_field_sweep(
    execution: PlannedFemEigenExecution<'_>,
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: Option<&mut FemEigenProgressCallback<'_>>,
) -> Result<ExecutedRun, RunError> {
    execute_planned_bias_field_sweep_with_producer_identity(
        execution,
        plan,
        outputs,
        progress,
        None,
    )
}

fn execute_planned_bias_field_sweep_with_producer_identity(
    execution: PlannedFemEigenExecution<'_>,
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    mut progress: Option<&mut FemEigenProgressCallback<'_>>,
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    let resolution = execution.resolution().ok_or_else(|| RunError {
        message: "planned_fem_eigen_resolution_missing_at_execution".to_string(),
    })?;
    let track_publication = bias_field_branch_tracking_requested(outputs);
    let sample_outputs = if track_publication {
        super::eigen_path::eigen_path_tracking_outputs(outputs, plan.count)
    } else {
        outputs.to_vec()
    };
    let engine = match execution.lane() {
        FemEigenExecutionLane::Cpu => FemEngine::CpuNative,
        FemEigenExecutionLane::Gpu => FemEngine::NativeGpu,
    };
    execute_bias_field_sweep_with_planned_publication(
        plan,
        resolution,
        outputs,
        engine,
        |sample_plan, sample_position| {
            let potential_publication = super::eigen_path::EigenPathPotentialPublication {
                outputs: outputs.to_vec(),
                sample_index: sample_position,
                sample_label: None,
            };
            execute_bias_field_sample_with_potential_publication(
                sample_plan,
                &sample_outputs,
                execution.lane(),
                progress.as_deref_mut(),
                sample_position,
                Some(execution),
                producer_identity,
                Some(&potential_publication),
            )
        },
    )
}

/// Execute one physical bias-field sample with its own accepted relaxation
/// certificate before entering the modal solver.  A top-level scripted Relax
/// stage is still useful as a bootstrap/preview, but it cannot be reused for a
/// field value whose equilibrium identity contains a different external field.
pub(crate) fn execute_bias_field_sample_with_relaxation(
    sample_plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    lane: FemEigenExecutionLane,
    progress: Option<&mut FemEigenProgressCallback<'_>>,
    sample_position: usize,
    planned_execution: Option<PlannedFemEigenExecution<'_>>,
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    execute_bias_field_sample_with_potential_publication(
        sample_plan,
        outputs,
        lane,
        progress,
        sample_position,
        planned_execution,
        producer_identity,
        None,
    )
}

pub(super) fn execute_bias_field_sample_with_potential_publication(
    sample_plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    lane: FemEigenExecutionLane,
    progress: Option<&mut FemEigenProgressCallback<'_>>,
    sample_position: usize,
    planned_execution: Option<PlannedFemEigenExecution<'_>>,
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
    potential_publication: Option<&EigenPathPotentialPublication>,
) -> Result<ExecutedRun, RunError> {
    validate_modal_solver_policy_admission(sample_plan, lane == FemEigenExecutionLane::Gpu, true)?;
    if let Some(execution) = planned_execution {
        validate_planned_execution(execution, sample_plan)?;
    }
    let producer_identity = producer_identity.ok_or_else(|| RunError {
        message: "fem_bias_field_relaxation_missing_producer_stage_identity".to_string(),
    })?;
    let sample_producer_identity = producer_identity.for_bias_field_sample(sample_position);
    let relax_plan = bias_field_relax_plan(sample_plan);
    let relax_engine = match lane {
        FemEigenExecutionLane::Cpu => FemEngine::CpuNative,
        FemEigenExecutionLane::Gpu => FemEngine::NativeGpu,
    };
    let relax_run = crate::dispatch::execute_fem_in_mode(
        relax_engine,
        &relax_plan,
        f64::INFINITY,
        &[],
        None,
        None,
        ExecutionMode::Strict,
    )?;
    let completion = relax_run
        .result
        .completion
        .clone()
        .ok_or_else(|| RunError {
            message: format!(
                "FEM bias-field sample {} relaxation did not publish a completion certificate",
                sample_position
            ),
        })?;
    let final_magnetization = relax_run.result.final_magnetization.clone();
    let accepted_fields_path =
        crate::types::CertifiedFemEquilibriumFields::accepted_artifact_path_for_plan(
            &sample_plan.material,
            sample_plan.mtj_interfaces.as_ref(),
        );
    let (fields_path, refresh_path) =
        crate::types::CertifiedFemEquilibriumFields::artifact_paths_for_plan(
            &sample_plan.material,
            sample_plan.mtj_interfaces.as_ref(),
        );
    let (accepted_fields, accepted_fields_json) =
        decode_bias_field_relaxation_artifact_with_bytes::<
            crate::types::CertifiedFemEquilibriumFields,
        >(&relax_run, accepted_fields_path, sample_position)?;
    let (certified_fields, certified_fields_json) =
        decode_bias_field_relaxation_artifact_with_bytes::<
            crate::types::CertifiedFemEquilibriumFields,
        >(&relax_run, fields_path, sample_position)?;
    let (recomputed_certificate, recomputed_certificate_json) =
        decode_bias_field_relaxation_artifact_with_bytes::<
            crate::types::RecomputedFemLinearizationCertificateV1,
        >(&relax_run, refresh_path, sample_position)?;
    let source_mesh = crate::types::FemMeshPayload::from(&relax_plan);
    let producer_provenance = crate::fem::eigen_equilibrium_contract::
        fem_relaxation_producer_provenance_from_exact_artifacts(
        &sample_producer_identity.run_id,
        &sample_producer_identity.stage_id,
        &sample_producer_identity.stage_kind,
        &relax_plan,
        &final_magnetization,
        crate::artifacts::build_identity_json(),
        accepted_fields_path,
        &accepted_fields_json,
        fields_path,
        &certified_fields_json,
        refresh_path,
        &recomputed_certificate_json,
    )?;
    let producer_provenance_json = serde_json::to_vec_pretty(&producer_provenance).map_err(|error| {
        RunError {
            message: format!(
                "fem_relaxation_producer_provenance_serialization_failed: {error}"
            ),
        }
    })?;
    let handoff = AcceptedFemRelaxStageHandoff::from_completed_relax_verified_with_exact_artifacts_and_provenance(
        &sample_producer_identity.run_id,
        &sample_producer_identity.stage_id,
        &sample_producer_identity.stage_kind,
        true,
        &relax_plan,
        &source_mesh,
        &completion,
        final_magnetization,
        accepted_fields,
        certified_fields,
        recomputed_certificate,
        AcceptedFemRelaxExactArtifacts {
            accepted_fields_json,
            certified_fields_json,
            recomputed_certificate_json,
        },
        producer_provenance,
        producer_provenance_json,
    )?;
    let equilibrium = handoff.equilibrium_magnetization.clone();
    execute_fem_eigen_inner_with_potential_publication(
        sample_plan,
        outputs,
        lane == FemEigenExecutionLane::Gpu,
        true,
        progress,
        sample_position,
        Some(sample_position),
        Some(&equilibrium),
        None,
        Some(&handoff),
        planned_execution,
        potential_publication,
    )
}

pub(crate) fn decode_bias_field_relaxation_artifact_with_bytes<T: serde::de::DeserializeOwned>(
    run: &ExecutedRun,
    relative_path: &str,
    sample_position: usize,
) -> Result<(T, Vec<u8>), RunError> {
    let mut matches = run
        .auxiliary_artifacts
        .iter()
        .filter(|artifact| artifact.relative_path == relative_path);
    let artifact = matches.next().ok_or_else(|| RunError {
            message: format!(
                "FEM bias-field sample {} relaxation did not publish {}",
                sample_position, relative_path
            ),
        })?;
    if matches.next().is_some() {
        return Err(RunError {
            message: format!(
                "FEM bias-field sample {} relaxation published duplicate artifacts at {}",
                sample_position, relative_path
            ),
        });
    }
    let value = serde_json::from_slice(&artifact.bytes).map_err(|error| RunError {
        message: format!(
            "FEM bias-field sample {} relaxation artifact {} is invalid: {}",
            sample_position, relative_path, error
        ),
    })?;
    Ok((value, artifact.bytes.clone()))
}

/// Build the minimal static FEM plan needed to run the canonical overdamped
/// relaxation for one bias-field sample.  The eigen plan intentionally does
/// not carry a second relaxation stage, so the sweep owns this deterministic
/// per-sample control contract.
fn bias_field_relax_plan(plan: &FemEigenPlanIR) -> fullmag_ir::FemPlanIR {
    fullmag_ir::FemPlanIR {
        gpu_bb_preconditioner: None,
        mesh_name: plan.mesh_name.clone(),
        mesh_source: plan.mesh_source.clone(),
        mesh: plan.mesh.clone(),
        object_segments: plan.object_segments.clone(),
        mesh_parts: plan.mesh_parts.clone(),
        mesh_build_report: plan.mesh_build_report.clone(),
        domain_mesh_mode: plan.domain_mesh_mode,
        domain_frame: plan.domain_frame.clone(),
        fe_order: plan.fe_order,
        hmax: plan.hmax,
        initial_magnetization: plan.equilibrium_magnetization.clone(),
        frozen_spins: None,
        material: plan.material.clone(),
        anisotropy_axis_field: None,
        ms_element_field: None,
        a_element_field: None,
        region_materials: Vec::new(),
        enable_exchange: plan.enable_exchange,
        enable_demag: plan.enable_demag,
        external_field: plan.external_field,
        antenna_zeeman_masks: Vec::new(),
        solved_antenna_drive_bases: Vec::new(),
        field_drives: Vec::new(),
        field_drive_geometry_masks: Vec::new(),
        mask_field_term_bases: Vec::new(),
        time_stage: Default::default(),
        current_modules: Vec::new(),
        charge_transport_plans: Vec::new(),
        spin_transport_plans: Vec::new(),
        gyromagnetic_ratio: plan.gyromagnetic_ratio,
        precision: plan.precision,
        exchange_bc: plan.exchange_bc,
        integrator: Some(IntegratorChoice::Heun),
        fixed_timestep: Some(1.0e-15),
        adaptive_timestep: None,
        field_refresh: None,
        relaxation: Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::LlgOverdamped,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(1.0e-3),
                energy_tolerance_j: None,
                max_steps: Some(8),
                max_relaxation_time_s: None,
            },
        }),
        demag_realization: plan.demag_realization,
        air_box_config: plan.air_box_config.clone(),
        interfacial_dmi: plan.interfacial_dmi,
        rotated_interfacial_dmi: None,
        dmi_interface_normal: plan.dmi_interface_normal,
        dmi_normal_field: None,
        bulk_dmi: plan.bulk_dmi,
        dind_field: None,
        dbulk_field: None,
        temperature: None,
        current_density: None,
        stt_degree: None,
        stt_beta: None,
        stt_spin_polarization: None,
        stt_lambda: None,
        stt_epsilon_prime: None,
        stt_thickness: None,
        stt_fixed_layer_position: None,
        spin_torque_contract: None,
        has_oersted_cylinder: false,
        oersted_current: None,
        oersted_radius: None,
        oersted_center: None,
        oersted_axis: None,
        oersted_field_xyz: None,
        oersted_time_dep_kind: 0,
        oersted_time_dep_freq: 0.0,
        oersted_time_dep_phase: 0.0,
        oersted_time_dep_offset: 0.0,
        oersted_time_dep_t_on: 0.0,
        oersted_time_dep_t_off: 0.0,
        magnetoelastic: None,
        mechanics: None,
        demag_solver_policy: None,
        thermal_seed_config: None,
        oersted_realization: None,
        gpu_device_index: None,
        mfem_device_string: None,
        use_consistent_mass: None,
        mtj_interfaces: plan.mtj_interfaces.clone(),
        voronoi_realizations: Vec::new(),
        exchange_normal_field: None,
        allow_zero_ms: false,
        llb: None,
    }
}

fn validate_planned_execution(
    execution: PlannedFemEigenExecution<'_>,
    plan: &FemEigenPlanIR,
) -> Result<(), RunError> {
    if execution.resolution().is_none() || execution.native_target().is_none() {
        return Err(RunError {
            message: "planned_fem_eigen_resolution_missing_at_execution".to_string(),
        });
    }
    let bounded_k0 = shared_domain_k0_modal_requested(plan);
    let bounded_floquet = native_cpu_modal_window_has_floquet_dynamic_demag_path(plan);
    let bounded_floquet_gpu = native_gpu_modal_window_has_floquet_dynamic_demag_path(plan);
    let dynamic_resolution_scope = execution.resolution().is_some_and(|resolution| {
        resolution
            .selection_reason
            .starts_with("fem_eigen.floquet_airbox_dynamic_demag.")
    });
    let resolution_engine = execution
        .resolution()
        .map(|resolution| resolution.resolved_engine);
    let gpu_floquet_resolution = execution.resolution().is_some_and(|resolution| {
        ((resolution.selection_reason == "fem_eigen.floquet_airbox_dynamic_demag.explicit_gpu"
            && resolution.requested_device == fullmag_ir::ExecutionDevice::Gpu)
            || (resolution.selection_reason
                == "fem_eigen.floquet_airbox_dynamic_demag.auto_runtime_gpu"
                && resolution.requested_device == fullmag_ir::ExecutionDevice::Auto))
            && resolution.resolved_device == fullmag_ir::ExecutionDevice::Gpu
            && bounded_floquet_gpu
    });
    let magnetic_only = super::eigen_capability::bdmm_magnetic_only(plan);
    let scope_matches = match resolution_engine {
        Some(fullmag_ir::FemEigenEngineIR::FloquetCpuSlepc) => magnetic_only,
        Some(fullmag_ir::FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc) => bounded_k0,
        Some(fullmag_ir::FemEigenEngineIR::FloquetAirboxCpuSchurSlepc) => {
            bounded_floquet || (bounded_k0 && dynamic_resolution_scope)
        }
        Some(fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov) => {
            bounded_k0 || gpu_floquet_resolution
        }
        Some(fullmag_ir::FemEigenEngineIR::Auto) | None => false,
    };
    if !scope_matches {
        return Err(RunError {
            message: format!(
                "planned_fem_eigen_engine_scope_mismatch: engine={} does not match the bounded modal plan scope",
                execution.engine_id()
            ),
        });
    }
    if !magnetic_only && !native_shared_domain_magnetic_assembly_available(plan) {
        let mut error = shared_domain_k0_runtime_unavailable_error();
        if let Some(detail) = native_shared_domain_magnetic_assembly_error(plan) {
            error.message.push_str("; producer validation: ");
            error.message.push_str(&detail);
        }
        return Err(error);
    }
    Ok(())
}

pub(crate) fn execute_planned_fem_eigen(
    execution: PlannedFemEigenExecution<'_>,
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
) -> Result<ExecutedRun, RunError> {
    execute_planned_fem_eigen_with_producer_identity(execution, plan, outputs, None)
}

pub(crate) fn execute_planned_fem_eigen_with_producer_identity(
    execution: PlannedFemEigenExecution<'_>,
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    validate_planned_execution(execution, plan)?;
    validate_modal_solver_policy_admission(
        plan,
        execution.lane() == FemEigenExecutionLane::Gpu,
        true,
    )?;
    if bias_field_sweep_requested(plan) {
        return execute_planned_bias_field_sweep_with_producer_identity(
            execution,
            plan,
            outputs,
            None,
            producer_identity,
        );
    }
    execute_fem_eigen_inner(
        plan,
        outputs,
        execution.lane() == FemEigenExecutionLane::Gpu,
        true,
        None,
        0,
        None,
        None,
        None,
        None,
        Some(execution),
    )
}

pub(crate) fn execute_planned_fem_eigen_with_handoff(
    execution: PlannedFemEigenExecution<'_>,
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
) -> Result<ExecutedRun, RunError> {
    execute_planned_fem_eigen_with_handoff_and_progress(
        execution,
        plan,
        outputs,
        handoff,
        None,
        artifact_sample_index,
        state_artifact_sample_index,
    )
}

pub(crate) fn execute_planned_fem_eigen_with_handoff_and_progress(
    execution: PlannedFemEigenExecution<'_>,
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    progress: Option<&mut FemEigenProgressCallback<'_>>,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
) -> Result<ExecutedRun, RunError> {
    validate_planned_execution(execution, plan)?;
    validate_modal_solver_policy_admission(
        plan,
        execution.lane() == FemEigenExecutionLane::Gpu,
        true,
    )?;
    if bias_field_sweep_requested(plan) {
        if handoff.is_some() {
            return Err(RunError {
                message: "planned_fem_eigen_sweep_does_not_accept_path_handoff".to_string(),
            });
        }
        return execute_planned_bias_field_sweep(execution, plan, outputs, progress);
    }
    execute_fem_eigen_inner(
        plan,
        outputs,
        execution.lane() == FemEigenExecutionLane::Gpu,
        true,
        progress,
        artifact_sample_index,
        state_artifact_sample_index,
        None,
        handoff,
        None,
        Some(execution),
    )
}

pub(crate) fn execute_planned_fem_eigen_with_progress(
    execution: PlannedFemEigenExecution<'_>,
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: &mut FemEigenProgressCallback<'_>,
) -> Result<ExecutedRun, RunError> {
    execute_planned_fem_eigen_with_progress_and_producer_identity(
        execution,
        plan,
        outputs,
        progress,
        None,
    )
}

pub(crate) fn execute_planned_fem_eigen_with_progress_and_producer_identity(
    execution: PlannedFemEigenExecution<'_>,
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: &mut FemEigenProgressCallback<'_>,
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    validate_planned_execution(execution, plan)?;
    validate_modal_solver_policy_admission(
        plan,
        execution.lane() == FemEigenExecutionLane::Gpu,
        true,
    )?;
    if bias_field_sweep_requested(plan) {
        return execute_planned_bias_field_sweep_with_producer_identity(
            execution,
            plan,
            outputs,
            Some(progress),
            producer_identity,
        );
    }
    execute_fem_eigen_inner(
        plan,
        outputs,
        execution.lane() == FemEigenExecutionLane::Gpu,
        true,
        Some(progress),
        0,
        None,
        None,
        None,
        None,
        Some(execution),
    )
}

pub(crate) fn execute_planned_fem_eigen_with_progress_and_stage_handoff(
    execution: PlannedFemEigenExecution<'_>,
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: &mut FemEigenProgressCallback<'_>,
    handoff: &AcceptedFemRelaxStageHandoff,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
) -> Result<ExecutedRun, RunError> {
    execute_planned_fem_eigen_with_progress_and_stage_handoff_and_producer_identity(
        execution,
        plan,
        outputs,
        progress,
        handoff,
        artifact_sample_index,
        state_artifact_sample_index,
        None,
    )
}

pub(crate) fn execute_planned_fem_eigen_with_progress_and_stage_handoff_and_producer_identity(
    execution: PlannedFemEigenExecution<'_>,
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: &mut FemEigenProgressCallback<'_>,
    handoff: &AcceptedFemRelaxStageHandoff,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    validate_modal_solver_policy_admission(
        plan,
        execution.lane() == FemEigenExecutionLane::Gpu,
        true,
    )?;
    if bias_field_sweep_requested(plan) {
        // Each physical sweep sample carries its own relaxed equilibrium.  The
        // outer planned execution may still have produced a stage handoff, but
        // that handoff represents one target only and is invalid for a
        // multi-sample sweep.  Route directly through the planned sweep owner.
        validate_planned_execution(execution, plan)?;
        return execute_planned_bias_field_sweep_with_producer_identity(
            execution,
            plan,
            outputs,
            Some(progress),
            producer_identity,
        );
    }
    let prepared = prepare_single_k_stage_continuation(plan, handoff)?;
    validate_planned_execution(execution, &prepared)?;
    let mut run = execute_fem_eigen_inner(
        &prepared,
        outputs,
        execution.lane() == FemEigenExecutionLane::Gpu,
        true,
        Some(progress),
        artifact_sample_index,
        state_artifact_sample_index,
        None,
        None,
        Some(handoff),
        Some(execution),
    )?;
    bind_stage_continuation_artifacts(&mut run, &prepared, handoff)?;
    Ok(run)
}

pub(crate) fn execute_planned_fem_eigen_with_stage_handoff(
    execution: PlannedFemEigenExecution<'_>,
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    handoff: &AcceptedFemRelaxStageHandoff,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
) -> Result<ExecutedRun, RunError> {
    validate_modal_solver_policy_admission(
        plan,
        execution.lane() == FemEigenExecutionLane::Gpu,
        true,
    )?;
    if bias_field_sweep_requested(plan) {
        validate_planned_execution(execution, plan)?;
        return execute_planned_bias_field_sweep(execution, plan, outputs, None);
    }
    let prepared = prepare_single_k_stage_continuation(plan, handoff)?;
    validate_planned_execution(execution, &prepared)?;
    let mut run = execute_fem_eigen_inner(
        &prepared,
        outputs,
        execution.lane() == FemEigenExecutionLane::Gpu,
        true,
        None,
        artifact_sample_index,
        state_artifact_sample_index,
        None,
        None,
        Some(handoff),
        Some(execution),
    )?;
    bind_stage_continuation_artifacts(&mut run, &prepared, handoff)?;
    Ok(run)
}

pub(crate) fn execute_cpu_fem_eigen(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
) -> Result<ExecutedRun, RunError> {
    execute_cpu_fem_eigen_with_producer_identity(plan, outputs, None)
}

pub(crate) fn execute_cpu_fem_eigen_with_producer_identity(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    execute_cpu_fem_eigen_with_handoff_and_progress_and_producer_identity(
        plan,
        outputs,
        None,
        None,
        0,
        None,
        producer_identity,
    )
}

pub(crate) fn execute_cpu_fem_eigen_with_handoff(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
) -> Result<ExecutedRun, RunError> {
    execute_cpu_fem_eigen_with_handoff_and_progress(
        plan,
        outputs,
        handoff,
        None,
        artifact_sample_index,
        state_artifact_sample_index,
    )
}

pub(crate) fn execute_cpu_fem_eigen_with_handoff_and_progress(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    progress: Option<&mut FemEigenProgressCallback<'_>>,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
) -> Result<ExecutedRun, RunError> {
    execute_cpu_fem_eigen_with_handoff_and_progress_and_producer_identity(
        plan,
        outputs,
        handoff,
        progress,
        artifact_sample_index,
        state_artifact_sample_index,
        None,
    )
}

pub(crate) fn execute_cpu_fem_eigen_with_handoff_and_progress_and_producer_identity(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    progress: Option<&mut FemEigenProgressCallback<'_>>,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    if shared_domain_k0_modal_requested(plan)
        && !native_shared_domain_magnetic_assembly_available(plan)
    {
        let mut error = shared_domain_k0_runtime_unavailable_error();
        if let Some(detail) = native_shared_domain_magnetic_assembly_error(plan) {
            error.message.push_str("; producer validation: ");
            error.message.push_str(&detail);
        }
        return Err(error);
    }
    validate_modal_solver_policy_admission(plan, false, native_cpu_modal_window_enabled(plan))?;
    if bias_field_sweep_requested(plan) {
        return execute_bias_field_sweep_with_producer_identity(
            plan,
            outputs,
            false,
            progress,
            producer_identity,
        );
    }
    execute_fem_eigen_inner(
        plan,
        outputs,
        false,
        native_cpu_modal_window_enabled(plan),
        progress,
        artifact_sample_index,
        state_artifact_sample_index,
        None,
        handoff,
        None,
        None,
    )
}

pub(crate) fn execute_cpu_fem_eigen_with_progress(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: &mut FemEigenProgressCallback<'_>,
) -> Result<ExecutedRun, RunError> {
    execute_cpu_fem_eigen_with_progress_and_producer_identity(plan, outputs, progress, None)
}

pub(crate) fn execute_cpu_fem_eigen_with_progress_and_producer_identity(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: &mut FemEigenProgressCallback<'_>,
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    if shared_domain_k0_modal_requested(plan)
        && !native_shared_domain_magnetic_assembly_available(plan)
    {
        let mut error = shared_domain_k0_runtime_unavailable_error();
        if let Some(detail) = native_shared_domain_magnetic_assembly_error(plan) {
            error.message.push_str("; producer validation: ");
            error.message.push_str(&detail);
        }
        return Err(error);
    }
    validate_modal_solver_policy_admission(plan, false, native_cpu_modal_window_enabled(plan))?;
    if bias_field_sweep_requested(plan) {
        return execute_bias_field_sweep_with_producer_identity(
            plan,
            outputs,
            false,
            Some(progress),
            producer_identity,
        );
    }
    execute_fem_eigen_inner(
        plan,
        outputs,
        false,
        native_cpu_modal_window_enabled(plan),
        Some(progress),
        0,
        None,
        None,
        None,
        None,
        None,
    )
}

pub(crate) fn execute_cpu_fem_eigen_with_progress_and_stage_handoff(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: &mut FemEigenProgressCallback<'_>,
    handoff: &AcceptedFemRelaxStageHandoff,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
) -> Result<ExecutedRun, RunError> {
    execute_cpu_fem_eigen_with_progress_and_stage_handoff_and_producer_identity(
        plan,
        outputs,
        progress,
        handoff,
        artifact_sample_index,
        state_artifact_sample_index,
        None,
    )
}

pub(crate) fn execute_cpu_fem_eigen_with_progress_and_stage_handoff_and_producer_identity(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: &mut FemEigenProgressCallback<'_>,
    handoff: &AcceptedFemRelaxStageHandoff,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    validate_modal_solver_policy_admission(plan, false, native_cpu_modal_window_enabled(plan))?;
    if bias_field_sweep_requested(plan) {
        return execute_bias_field_sweep_with_producer_identity(
            plan,
            outputs,
            false,
            Some(progress),
            producer_identity,
        );
    }
    let prepared = prepare_single_k_stage_continuation(plan, handoff)?;
    let mut run = execute_fem_eigen_inner(
        &prepared,
        outputs,
        false,
        native_cpu_modal_window_enabled(&prepared),
        Some(progress),
        artifact_sample_index,
        state_artifact_sample_index,
        None,
        None,
        Some(handoff),
        None,
    )?;
    bind_stage_continuation_artifacts(&mut run, &prepared, handoff)?;
    Ok(run)
}

pub(crate) fn execute_cpu_fem_eigen_with_stage_handoff(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    handoff: &AcceptedFemRelaxStageHandoff,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
) -> Result<ExecutedRun, RunError> {
    validate_modal_solver_policy_admission(plan, false, native_cpu_modal_window_enabled(plan))?;
    if bias_field_sweep_requested(plan) {
        return execute_bias_field_sweep(plan, outputs, false, None);
    }
    let prepared = prepare_single_k_stage_continuation(plan, handoff)?;
    let mut run = execute_fem_eigen_inner(
        &prepared,
        outputs,
        false,
        native_cpu_modal_window_enabled(&prepared),
        None,
        artifact_sample_index,
        state_artifact_sample_index,
        None,
        None,
        Some(handoff),
        None,
    )?;
    bind_stage_continuation_artifacts(&mut run, &prepared, handoff)?;
    Ok(run)
}

/// GPU-accelerated FEM eigensolver.
///
/// Shared-domain K0 with dynamic demag is dispatched to the native
/// device-resident Krylov lane.  The legacy non-demag scalar path below still
/// uses the bounded dense cuSolverDN contract.
///
/// When `try_gpu` is true and the GPU is unavailable or fails, returns an
/// error — no silent fallback to CPU.
pub(crate) fn execute_gpu_fem_eigen(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: Option<&mut FemEigenProgressCallback<'_>>,
) -> Result<ExecutedRun, RunError> {
    execute_gpu_fem_eigen_with_producer_identity(plan, outputs, progress, None)
}

pub(crate) fn execute_gpu_fem_eigen_with_producer_identity(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: Option<&mut FemEigenProgressCallback<'_>>,
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    execute_gpu_fem_eigen_with_handoff_and_progress_and_producer_identity(
        plan,
        outputs,
        progress,
        None,
        0,
        None,
        producer_identity,
    )
}

pub(crate) fn execute_gpu_fem_eigen_with_handoff(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: Option<&mut FemEigenProgressCallback<'_>>,
    handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
) -> Result<ExecutedRun, RunError> {
    execute_gpu_fem_eigen_with_handoff_and_progress_and_producer_identity(
        plan,
        outputs,
        progress,
        handoff,
        artifact_sample_index,
        state_artifact_sample_index,
        None,
    )
}

pub(crate) fn execute_gpu_fem_eigen_with_handoff_and_progress_and_producer_identity(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: Option<&mut FemEigenProgressCallback<'_>>,
    handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    crate::validate_fem_eigen_mechanics_execution_support(plan)?;
    if plan.include_mechanics || plan.mechanical_plan.is_some() {
        return crate::fem::magnon_polaron::execute_fem_coupled_magnon_polaron_eigen(plan, true, outputs);
    }
    if shared_domain_k0_modal_requested(plan)
        && !native_shared_domain_magnetic_assembly_available(plan)
    {
        let mut error = shared_domain_k0_runtime_unavailable_error();
        if let Some(detail) = native_shared_domain_magnetic_assembly_error(plan) {
            error.message.push_str("; producer validation: ");
            error.message.push_str(&detail);
        }
        return Err(error);
    }
    validate_modal_solver_policy_admission(plan, true, true)?;
    if bias_field_sweep_requested(plan) {
        return execute_bias_field_sweep_with_producer_identity(
            plan,
            outputs,
            true,
            progress,
            producer_identity,
        );
    }
    if native_gpu_k0_kittel_modal_supported(plan) {
        return execute_native_gpu_k0_kittel_modal(
            plan,
            outputs,
            progress,
            handoff,
            artifact_sample_index,
            state_artifact_sample_index,
            false,
        );
    }

    if native_gpu_shared_domain_modal_supported(plan)
        || native_gpu_modal_window_has_floquet_dynamic_demag_path(plan)
    {
        return execute_fem_eigen_inner(
            plan,
            outputs,
            true,
            true,
            progress,
            artifact_sample_index,
            state_artifact_sample_index,
            None,
            handoff,
            None,
            None,
        );
    }

    if handoff.is_some() {
        return Err(RunError {
            message: "relax_to_eigen_handoff_requires_shared_domain_modal_execution".to_string(),
        });
    }

    let solver_policy = native_modal_solver_policy(plan);
    let native_result = native_fem::solve_native_modal_eigen(native_fem::NativeModalEigenRequest {
        mesh_asset_id: &plan.mesh_name,
        equilibrium_source_kind: native_modal_equilibrium_source_kind(&plan.equilibrium),
        gamma_rad_s_t: plan.gyromagnetic_ratio / MU0,
        mu0_t_m_a: MU0,
        alpha: native_modal_effective_alpha(plan),
        include_exchange: plan.enable_exchange,
        include_demag: plan.enable_demag,
        demag_realization: resolved_demag_realization(plan).map(|value| value.provenance_name()),
        damping_policy: native_modal_damping_policy(plan.damping_policy),
        spin_wave_bc_kind: native_modal_spin_wave_bc_kind(&plan.spin_wave_bc),
        k_vector_rad_m: native_modal_k_vector(plan.k_sampling.as_ref()),
        operator_diagnostics_json: None,
        requested_mode_count: plan.count as i32,
        target_kind: native_modal_target_kind(&plan.target),
        target_frequency_hz: native_modal_target_frequency_hz(&plan.target),
        frequency_min_hz: native_modal_frequency_min_hz(&plan.target),
        frequency_max_hz: native_modal_frequency_max_hz(&plan.target),
        residual_tolerance: solver_policy.residual_tolerance,
        max_outer_iterations: solver_policy.max_outer_iterations,
        max_linear_iterations: solver_policy.max_linear_iterations,
        output_directory: None,
        write_partial_artifacts: false,
        completeness_policy: 0,
        eigensolver_family: 0,
        spectral_transform_kind: 0,
        execution_target: native_fem::NativeModalExecutionTarget::Auto,
        cancel_requested: None,
        progress_callback: None,
        tiny_validation_problem: None,
        mfem_operator_problem: None,
        mfem_sparse_operator_problem: None,
        poisson_airbox_block_problem: None,
        shared_domain_problem: None,
        shared_domain_floquet_periodic_pairs: &[],
    })
    .map_err(|message| RunError { message })?;

    Err(RunError {
        message: format!(
            "native FEM modal_eigen production path is unavailable: {} (diagnostics_json={})",
            native_result.error_message, native_result.diagnostics_json
        ),
    })
}

pub(crate) fn execute_gpu_fem_eigen_with_progress_and_stage_handoff(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: Option<&mut FemEigenProgressCallback<'_>>,
    handoff: &AcceptedFemRelaxStageHandoff,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
) -> Result<ExecutedRun, RunError> {
    execute_gpu_fem_eigen_with_progress_and_stage_handoff_and_producer_identity(
        plan,
        outputs,
        progress,
        handoff,
        artifact_sample_index,
        state_artifact_sample_index,
        None,
    )
}

pub(crate) fn execute_gpu_fem_eigen_with_progress_and_stage_handoff_and_producer_identity(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    progress: Option<&mut FemEigenProgressCallback<'_>>,
    handoff: &AcceptedFemRelaxStageHandoff,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    producer_identity: Option<&FemRelaxationProducerStageIdentity>,
) -> Result<ExecutedRun, RunError> {
    validate_modal_solver_policy_admission(plan, true, true)?;
    if bias_field_sweep_requested(plan) {
        return execute_bias_field_sweep_with_producer_identity(
            plan,
            outputs,
            true,
            progress,
            producer_identity,
        );
    }
    let prepared = prepare_single_k_stage_continuation(plan, handoff)?;
    if !native_gpu_shared_domain_modal_supported(&prepared)
        && !native_gpu_modal_window_has_floquet_dynamic_demag_path(&prepared)
    {
        return Err(RunError {
            message: "relax_to_eigen_handoff_requires_shared_domain_modal_execution".to_string(),
        });
    }
    let mut run = execute_fem_eigen_inner(
        &prepared,
        outputs,
        true,
        true,
        progress,
        artifact_sample_index,
        state_artifact_sample_index,
        None,
        None,
        Some(handoff),
        None,
    )?;
    bind_stage_continuation_artifacts(&mut run, &prepared, handoff)?;
    Ok(run)
}

pub(crate) fn execute_gpu_fem_eigen_with_stage_handoff(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    handoff: &AcceptedFemRelaxStageHandoff,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
) -> Result<ExecutedRun, RunError> {
    execute_gpu_fem_eigen_with_progress_and_stage_handoff(
        plan,
        outputs,
        None,
        handoff,
        artifact_sample_index,
        state_artifact_sample_index,
    )
}

fn execute_native_gpu_k0_kittel_modal(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    mut progress: Option<&mut FemEigenProgressCallback<'_>>,
    expected_handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    defer_mode_output_selection_binding: bool,
) -> Result<ExecutedRun, RunError> {
    crate::validate_fem_eigen_mechanics_execution_support(plan)?;
    validate_eigen_equilibrium_certificate(plan, expected_handoff, None)?;
    reject_incomplete_gpu_uniform_mode_request(plan)?;
    let initial_magnetization = plan.equilibrium_magnetization.clone();
    let requested_modes = plan.count as usize;
    let action = emit_native_gpu_k0_kittel_progress(
        &mut progress,
        "materializing_equilibrium",
        1,
        5.0,
        0,
        0,
        requested_modes,
        requested_modes,
        0,
    );
    if action != StepAction::Continue {
        return interrupted_fem_eigen_run(
            action,
            "materializing_equilibrium",
            initial_magnetization.clone(),
            initial_magnetization.clone(),
            Vec::new(),
            native_gpu_k0_kittel_execution_provenance(plan),
        );
    }
    let materialized = materialize_equilibrium_shared(plan, &initial_magnetization, None)?;
    let problem = &materialized.problem;
    let equilibrium = materialized.equilibrium.clone();
    let relaxation_steps = materialized.relaxation_steps;
    let observables = materialized.observables.clone();
    let reduction = build_reduction_map(
        &problem.topology,
        &plan.spin_wave_bc,
        plan.k_sampling.as_ref(),
    )?;
    if reduction.active_nodes.is_empty() {
        return Err(RunError {
            message: "FEM GPU K0 Kittel modal solver found no magnetically active nodes"
                .to_string(),
        });
    }
    if reduction.complex_reduction {
        return Err(RunError {
            message: "FEM GPU K0 Kittel modal solver requires k=0 real periodic reduction"
                .to_string(),
        });
    }

    let bases = tangent_bases(&equilibrium);
    let active_nodes = reduction.active_nodes.len();
    let effective_dof = active_nodes.saturating_mul(2);
    let action = emit_native_gpu_k0_kittel_progress(
        &mut progress,
        "assembling_operator",
        2,
        20.0,
        active_nodes,
        effective_dof,
        requested_modes,
        requested_modes,
        0,
    );
    if action != StepAction::Continue {
        return interrupted_fem_eigen_run(
            action,
            "assembling_operator",
            initial_magnetization.clone(),
            equilibrium.clone(),
            Vec::new(),
            native_gpu_k0_kittel_execution_provenance(plan),
        );
    }
    let (stiffness_field, mass) = assemble_full_2x2_operator_real(
        plan,
        &problem.topology,
        &reduction,
        &observables,
        &equilibrium,
        &bases,
    );
    let action = emit_native_gpu_k0_kittel_progress(
        &mut progress,
        "solving_dense",
        3,
        35.0,
        active_nodes,
        stiffness_field.nrows(),
        requested_modes,
        requested_modes,
        0,
    );
    if action != StepAction::Continue {
        return interrupted_fem_eigen_run(
            action,
            "solving_dense",
            initial_magnetization.clone(),
            equilibrium.clone(),
            Vec::new(),
            native_gpu_k0_kittel_execution_provenance(plan),
        );
    }
    let gpu_result = native_fem::gpu_eigen_dense_solve(
        stiffness_field.as_slice(),
        mass.as_slice(),
        stiffness_field.nrows(),
        stiffness_field.nrows(),
    )
    .map_err(|message| RunError {
        message: format!("FEM GPU K0 Kittel modal dense solve failed: {message}"),
    })?;
    let action = emit_native_gpu_k0_kittel_progress(
        &mut progress,
        "writing_artifacts",
        4,
        90.0,
        active_nodes,
        stiffness_field.nrows(),
        requested_modes,
        gpu_result.eigenvalues.len(),
        0,
    );
    if action != StepAction::Continue {
        return interrupted_fem_eigen_run(
            action,
            "writing_artifacts",
            initial_magnetization.clone(),
            equilibrium.clone(),
            Vec::new(),
            native_gpu_k0_kittel_execution_provenance(plan),
        );
    }
    let field_eigenvalue = select_k0_kittel_gpu_field_eigenvalue(plan, &gpu_result.eigenvalues)?;
    let omega_rad_s = plan.gyromagnetic_ratio * field_eigenvalue;
    let frequency_hz = omega_rad_s / std::f64::consts::TAU;
    validate_native_modal_lambda_frequency_mapping(omega_rad_s, omega_rad_s, frequency_hz)?;

    let mut mode_vector = k0_macrospin_modal_vector(active_nodes);
    normalize_complex_block_mode(&mut mode_vector, &mass, plan.normalization)?;
    let tangent_dof = stiffness_field.nrows();
    let stiffness_omega = stiffness_field * plan.gyromagnetic_ratio;
    let gyrotropic_row_major = gyrotropic_matrix_row_major_from_tangent_mass(&mass, active_nodes)?;
    let lambda = Complex64::new(0.0, omega_rad_s);
    let (residual_absolute_l2, residual_relative_l2, residual_linf) =
        gyrotropic_pencil_residual_norms(
            &stiffness_omega,
            &gyrotropic_row_major,
            lambda,
            &mode_vector,
        );
    validate_gpu_uniform_mode(
        plan,
        &gpu_result.eigenvalues,
        field_eigenvalue,
        residual_relative_l2,
    )?;
    let modes = vec![NativeModalEigenpair {
        cluster_id: 0,
        frequency_hz,
        omega_rad_s,
        eigenvalue_real: 0.0,
        eigenvalue_imag: omega_rad_s,
        residual_absolute_l2: Some(residual_absolute_l2),
        residual_relative_l2,
        residual_linf: Some(residual_linf),
        mass_norm: complex_block_mass_norm(&mass, &mode_vector).re,
        block_residual_q: residual_relative_l2,
        block_residual_phi: 0.0,
        block_residual_gauge: None,
        backend_reported_residual: None,
        vector: mode_vector,
        q_vector: Vec::new(),
        phi_vector: Vec::new(),
        floquet_descriptor_certified: false,
        floquet_full_descriptor_certified: false,
        floquet_seam_frame_certified: false,
        floquet_gauge_policy_satisfied: false,
        floquet_geometric_bc_certified: false,
        floquet_poisson_boundary_kind: None,
        floquet_poisson_gauge_policy: None,
        floquet_potential_representation: None,
        floquet_magnetic_relative_residual: None,
        floquet_potential_relative_residual: None,
        floquet_full_magnetic_relative_residual: None,
        floquet_full_potential_relative_residual: None,
        floquet_scalar_phase_seam_relative_residual: None,
        floquet_tangent_frame_seam_relative_residual: None,
        floquet_cartesian_magnetic_seam_relative_residual: None,
        floquet_equilibrium_pair_relative_residual: None,
        floquet_potential_real_split: Vec::new(),
    }];
    let solver_diagnostics = native_gpu_k0_kittel_solver_diagnostics(
        plan,
        active_nodes,
        tangent_dof,
        &gpu_result.eigenvalues,
        field_eigenvalue,
        residual_relative_l2,
    );
    let auxiliary_artifacts = native_modal_artifacts_with_selection_binding(
        plan,
        outputs,
        &equilibrium,
        &reduction,
        &bases,
        &modes,
        node_mass_weights_from_tangent_mass(&mass, active_nodes).as_deref(),
        solver_diagnostics,
        relaxation_steps,
        None,
        None,
        None,
        None,
        artifact_sample_index,
        state_artifact_sample_index,
        defer_mode_output_selection_binding,
    )?;

    let stats = StepStats {
        step: relaxation_steps,
        time: 0.0,
        dt: 0.0,
        e_ex: observables.exchange_energy_joules,
        e_demag: observables.demag_energy_joules,
        e_ext: observables.external_energy_joules,
        e_total: observables.total_energy_joules,
        max_dm_dt: observables.max_rhs_amplitude,
        max_h_eff: observables.max_effective_field_amplitude,
        max_h_demag: observables.max_demag_field_amplitude,
        ..StepStats::default()
    };

    let _ = emit_native_gpu_k0_kittel_progress(
        &mut progress,
        "completed",
        5,
        100.0,
        active_nodes,
        tangent_dof,
        requested_modes,
        modes.len(),
        modes.len(),
    );

    Ok(ExecutedRun {
        result: RunResult {
            status: RunStatus::Completed,
            steps: vec![stats],
            final_magnetization: equilibrium,
            completion: Some(crate::relaxation::resolve_stage_completion(
                RunStatus::Completed,
                None,
                crate::relaxation::RelaxationCompletionMetrics::default(),
            )),
        },
        initial_magnetization,
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts,
        provenance: native_gpu_k0_kittel_execution_provenance(plan),
    })
}

fn emit_native_gpu_k0_kittel_progress(
    progress: &mut Option<&mut FemEigenProgressCallback<'_>>,
    phase: &'static str,
    phase_index: u32,
    percent: f64,
    active_nodes: usize,
    effective_dof: usize,
    requested_modes: usize,
    candidate_modes: usize,
    computed_modes: usize,
) -> StepAction {
    emit_fem_eigen_progress(
        progress,
        FemEigenProgress {
            phase,
            phase_index,
            phase_count: 5,
            percent,
            solver_kind: NATIVE_GPU_K0_KITTEL_SOLVER_KIND,
            active_nodes,
            effective_dof,
            requested_modes,
            candidate_modes,
            computed_modes,
            ..Default::default()
        },
    )
}

fn select_k0_kittel_gpu_field_eigenvalue(
    plan: &FemEigenPlanIR,
    eigenvalues: &[f64],
) -> Result<f64, RunError> {
    let target_field = plan
        .external_field
        .map(norm)
        .filter(|value| value.is_finite() && *value > 0.0);
    let selected = eigenvalues
        .iter()
        .copied()
        .filter(|value| value.is_finite() && *value > 0.0)
        .min_by(|left, right| {
            let lhs = target_field
                .map(|target| (*left - target).abs())
                .unwrap_or(*left);
            let rhs = target_field
                .map(|target| (*right - target).abs())
                .unwrap_or(*right);
            lhs.total_cmp(&rhs)
        })
        .ok_or_else(|| RunError {
            message:
                "FEM GPU K0 Kittel modal dense solve returned no positive finite field eigenvalue"
                    .to_string(),
        })?;
    Ok(selected)
}

/// The dense GPU K0 route publishes exactly one mode: the spatially uniform one.
pub(super) fn reject_incomplete_gpu_uniform_mode_request(
    plan: &FemEigenPlanIR,
) -> Result<(), RunError> {
    if plan.count == 1 {
        return Ok(());
    }
    Err(RunError {
        message: format!(
            "fem_eigen_gpu_k0_uniform_mode_only: the GPU k=0 route without demagnetization computes only the uniform mode, but count={} was requested. Use count=1 or request the CPU device.",
            plan.count
        ),
    })
}

/// Publish the uniform vector only when it solves the assembled gyrotropic
/// pencil and is the mode the target asks for.
/// Comparisons are written to reject NaN.
pub(super) fn validate_gpu_uniform_mode(
    plan: &FemEigenPlanIR,
    field_eigenvalues: &[f64],
    selected: f64,
    residual_relative_l2: f64,
) -> Result<(), RunError> {
    if !(residual_relative_l2 <= GPU_UNIFORM_MODE_RESIDUAL_TOLERANCE) {
        return Err(RunError {
            message: format!(
                "fem_eigen_gpu_k0_uniform_mode_residual_too_large: the uniform mode does not solve the assembled operator (relative residual {residual_relative_l2:.3e}, limit {GPU_UNIFORM_MODE_RESIDUAL_TOLERANCE:.1e}); request the CPU device for a non-uniform spectrum"
            ),
        });
    }
    let to_hz = plan.gyromagnetic_ratio / std::f64::consts::TAU;
    let distance = |field: f64| match plan.target {
        fullmag_ir::EigenTargetIR::Lowest => field,
        fullmag_ir::EigenTargetIR::Nearest { frequency_hz } => (field * to_hz - frequency_hz).abs(),
        fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz,
            frequency_max_hz,
        } => {
            let frequency_hz = field * to_hz;
            if (frequency_min_hz..=frequency_max_hz).contains(&frequency_hz) {
                field
            } else {
                f64::INFINITY
            }
        }
    };
    let selected_distance = distance(selected);
    let best_distance = field_eigenvalues
        .iter()
        .copied()
        .filter(|field| field.is_finite() && *field > 0.0)
        .map(distance)
        .fold(f64::INFINITY, f64::min);
    let scale = match plan.target {
        fullmag_ir::EigenTargetIR::Nearest { .. } => selected * to_hz,
        _ => selected,
    };
    if selected_distance.is_finite() && selected_distance <= best_distance + 1.0e-9 * scale {
        return Ok(());
    }
    Err(RunError {
        message: format!(
            "fem_eigen_gpu_k0_uniform_mode_not_requested_target: the uniform mode at {:.6e} Hz is not the mode selected by the requested target; request the CPU device",
            selected * to_hz
        ),
    })
}

fn k0_macrospin_modal_vector(active_nodes: usize) -> Vec<Complex64> {
    let mut vector = Vec::with_capacity(2 * active_nodes);
    vector.extend((0..active_nodes).map(|_| Complex64::new(1.0, 0.0)));
    vector.extend((0..active_nodes).map(|_| Complex64::new(0.0, -1.0)));
    vector
}

fn native_gpu_k0_kittel_solver_diagnostics(
    plan: &FemEigenPlanIR,
    active_nodes: usize,
    tangent_dof: usize,
    eigenvalues: &[f64],
    selected_field_eigenvalue: f64,
    residual_relative_l2: f64,
) -> serde_json::Value {
    serde_json::json!({
        "schema_version": "frequency_domain_modal_solver_diagnostics.v1",
        "study_product": "modal_eigen",
        "status": "ready",
        "complete": true,
        "solver_backend": "native_fem_modal_eigen",
        "solver_model": NATIVE_GPU_K0_KITTEL_SOLVER_KIND,
        "solver_kind": NATIVE_GPU_K0_KITTEL_SOLVER_KIND,
        "solver_library": "cusolverdn",
        "resolved_solver_family": "gpu_dense_k0_macrospin",
        "spectral_transform": "dense_generalized",
        "solver_adapter": "cusolverdn_dense_k0_macrospin_modal",
        "execution_lane": "production_gpu",
        "production_solver_available": true,
        "device_residency": "gpu_device_resident",
        "algebraic_form": "k0_macrospin_field_generalized_to_gyrotropic_modal",
        "matrix_equation": "K u = lambda_field M u; lambda_modal = i gamma0 lambda_field",
        "phasor_convention": "exp_i_omega_t",
        "eigenvalue_mapping": "lambda_eq_i_omega",
        "frequency_mapping": "frequency_hz = imag(lambda)/(2*pi)",
        "production_gyrotropic_mapping": true,
        "active_node_count": active_nodes,
        "tangent_dof_count": tangent_dof,
        "requested_mode_count": plan.count,
        "candidate_modes": eigenvalues.len(),
        "selected_field_eigenvalue_A_per_m": selected_field_eigenvalue,
        "selected_frequency_hz": plan.gyromagnetic_ratio * selected_field_eigenvalue / std::f64::consts::TAU,
        "residual_relative_l2": residual_relative_l2,
        "limitations": [
            "k0_only",
            "no_demag",
            "macrospin_larmor_validation_slice",
            "not_nonzero_k_floquet_modal_gpu",
        ],
    })
}

pub(super) fn execute_fem_eigen_inner(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    try_gpu: bool,
    use_native_modal_production: bool,
    progress: Option<&mut FemEigenProgressCallback<'_>>,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    initial_magnetization_override: Option<&[Vector3]>,
    expected_handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
    planned_execution: Option<PlannedFemEigenExecution<'_>>,
) -> Result<ExecutedRun, RunError> {
    execute_fem_eigen_inner_with_potential_publication(
        plan,
        outputs,
        try_gpu,
        use_native_modal_production,
        progress,
        artifact_sample_index,
        state_artifact_sample_index,
        initial_magnetization_override,
        expected_handoff,
        source_relax_handoff,
        planned_execution,
        None,
    )
}

pub(super) fn execute_fem_eigen_inner_with_potential_publication(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    try_gpu: bool,
    use_native_modal_production: bool,
    mut progress: Option<&mut FemEigenProgressCallback<'_>>,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    initial_magnetization_override: Option<&[Vector3]>,
    expected_handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
    planned_execution: Option<PlannedFemEigenExecution<'_>>,
    potential_publication: Option<&EigenPathPotentialPublication>,
) -> Result<ExecutedRun, RunError> {
    crate::validate_fem_eigen_mechanics_execution_support(plan)?;
    if plan.include_mechanics || plan.mechanical_plan.is_some() {
        return crate::fem::magnon_polaron::execute_fem_coupled_magnon_polaron_eigen(plan, try_gpu, outputs);
    }
    let damping_factor = damping_imaginary_factor(plan.material.damping, plan.damping_policy)?;
    validate_modal_solver_policy_admission(plan, try_gpu, use_native_modal_production)?;
    crate::eigen::output_selection::validate_eigen_spectrum_quantities(outputs).map_err(
        |error| RunError {
            message: format!("invalid eigen output selection: {error}"),
        },
    )?;
    validate_eigen_equilibrium_certificate(plan, expected_handoff, source_relax_handoff)?;
    let gamma0_rad_s_per_a_m = crate::eigen::artifacts::validated_modal_gamma0(plan.gyromagnetic_ratio)
        .map_err(|error| RunError { message: error.to_string() })?;
    if plan.precision != fullmag_ir::ExecutionPrecision::Double {
        return Err(RunError {
            message: if try_gpu {
                "execution_precision='single' is not executable in the FEM eigen GPU path; single-precision GPU eigensolve is not yet implemented"
            } else {
                "execution_precision='single' is not executable in the FEM eigen CPU path; use 'double'"
            }
            .to_string(),
        });
    }
    if use_native_modal_production
        && shared_domain_k0_modal_requested(plan)
        && !native_shared_domain_magnetic_assembly_available(plan)
    {
        let mut error = shared_domain_k0_runtime_unavailable_error();
        if let Some(detail) = native_shared_domain_magnetic_assembly_error(plan) {
            error.message.push_str("; producer validation: ");
            error.message.push_str(&detail);
        }
        return Err(error);
    }
    if use_native_modal_production
        && try_gpu
        && native_gpu_modal_window_has_floquet_dynamic_demag_path(plan)
        && !native_shared_domain_magnetic_assembly_available(plan)
    {
        let mut error = RunError {
            message: "native_gpu_floquet_shared_domain_assembly_unavailable".to_string(),
        };
        if let Some(detail) = native_shared_domain_magnetic_assembly_error(plan) {
            error.message.push_str("; producer validation: ");
            error.message.push_str(&detail);
        }
        return Err(error);
    }
    // Keep the executor tied to the same complete capability predicate as the
    // planner.  This admits nearest-frequency diagnostics beside the existing
    // window route without allowing a caller to bypass the Floquet airbox,
    // Poisson, pair-map or nonzero-k guards.  Nearest remains selected-only;
    // the native result must not be promoted to a complete spectrum/window.
    let native_nonzero_k_shared_domain_provider_requested =
        use_native_modal_production
            && !try_gpu
            && native_cpu_modal_window_has_floquet_dynamic_demag_path(plan);
    let native_gpu_nonzero_k_shared_domain_provider_requested =
        use_native_modal_production
            && try_gpu
            && native_gpu_modal_window_has_floquet_dynamic_demag_path(plan);
    if !native_nonzero_k_shared_domain_provider_requested
        && !native_gpu_nonzero_k_shared_domain_provider_requested
    {
        reject_unsupported_floquet_dynamic_demag(&plan.spin_wave_bc, plan.operator.include_demag)?;
    }
    reject_unassembled_dynamic_demag(
        plan,
        native_nonzero_k_shared_domain_provider_requested
            || native_gpu_nonzero_k_shared_domain_provider_requested
            || (use_native_modal_production
                && plan.operator.kind.is_fem_full_tangent()
                && shared_domain_k0_modal_requested(plan)),
    )?;
    if !use_native_modal_production {
        reject_reference_dmi(plan)?;
    }
    let num_modes = plan.count as usize;
    let initial_magnetization = initial_magnetization_override
        .map(<[Vector3]>::to_vec)
        .unwrap_or_else(|| plan.equilibrium_magnetization.clone());

    let action = emit_fem_eigen_progress(
        &mut progress,
        FemEigenProgress {
            phase: "materializing_equilibrium",
            phase_index: 1,
            phase_count: 5,
            percent: 5.0,
            solver_kind: solver_kind_label(plan),
            active_nodes: 0,
            effective_dof: 0,
            requested_modes: num_modes,
            candidate_modes: num_modes,
            computed_modes: 0,
            iteration: None,
            max_iterations: None,
            residual: None,
            warning: None,
            ..Default::default()
        },
    );
    if action != StepAction::Continue {
        return interrupted_fem_eigen_run(
            action,
            "materializing_equilibrium",
            initial_magnetization.clone(),
            initial_magnetization.clone(),
            Vec::new(),
            execution_provenance(plan, try_gpu),
        );
    }

    let materialized =
        materialize_equilibrium_shared(plan, &initial_magnetization, source_relax_handoff)?;
    let problem = &materialized.problem;
    let equilibrium = materialized.equilibrium.clone();
    let relaxation_steps = materialized.relaxation_steps;
    let observables = materialized.observables.clone();
    let source_artifact = materialized.source_artifact.clone();
    let topology = &problem.topology;
    let mut solver_kind = solver_kind_label(plan);
    let reduction = build_reduction_map(topology, &plan.spin_wave_bc, plan.k_sampling.as_ref())?;
    if reduction.active_nodes.is_empty() {
        return Err(RunError {
            message: "FEM eigen solver found no magnetically active nodes".to_string(),
        });
    }
    let complex_reduction = reduction.complex_reduction;

    // Warn about dense O(n³) scaling for large problems (transitional path).
    let active_n = reduction.active_nodes.len();
    let is_full_2x2 = plan.operator.kind.is_fem_full_tangent();
    let effective_dof = if is_full_2x2 { 2 * active_n } else { active_n };
    let use_sparse = effective_dof > SPARSE_EIGEN_THRESHOLD
        && !try_gpu
        && !complex_reduction
        && !use_native_modal_production;
    if effective_dof > 3000 && !use_sparse && !use_native_modal_production {
        eprintln!(
            "warning: FEM eigen dense solver has {} effective DOF ({} active nodes, {}) — O(n³) scaling; \
             consider reducing mesh size or awaiting future sparse/Krylov eigensolver",
            effective_dof,
            active_n,
            if is_full_2x2 { "full 2×2" } else { "scalar" }
        );
    }
    if use_sparse {
        eprintln!(
            "info: FEM eigen using sparse LOBPCG solver for {} effective DOF ({} active nodes, {})",
            effective_dof,
            active_n,
            if is_full_2x2 { "full 2×2" } else { "scalar" }
        );
    }

    let progress_solver_kind = if use_sparse {
        "cpu_sparse_lobpcg"
    } else {
        solver_kind_label(plan)
    };
    let dense_warning = (effective_dof > 3000 && !use_sparse && !use_native_modal_production)
        .then_some("dense_o_n3_eigensolve_without_iteration_progress");
    let action = emit_fem_eigen_progress(
        &mut progress,
        FemEigenProgress {
            phase: "assembling_operator",
            phase_index: 2,
            phase_count: 5,
            percent: 20.0,
            solver_kind: progress_solver_kind,
            active_nodes: active_n,
            effective_dof,
            requested_modes: num_modes,
            candidate_modes: num_modes,
            computed_modes: 0,
            iteration: None,
            max_iterations: None,
            residual: None,
            warning: dense_warning,
            ..Default::default()
        },
    );
    if action != StepAction::Continue {
        return interrupted_fem_eigen_run(
            action,
            "assembling_operator",
            initial_magnetization.clone(),
            equilibrium.clone(),
            vec![StepStats {
                step: relaxation_steps,
                time: 0.0,
                dt: 0.0,
                e_ex: observables.exchange_energy_joules,
                e_demag: observables.demag_energy_joules,
                e_ext: observables.external_energy_joules,
                e_total: observables.total_energy_joules,
                max_dm_dt: observables.max_rhs_amplitude,
                max_h_eff: observables.max_effective_field_amplitude,
                max_h_demag: observables.max_demag_field_amplitude,
                ..StepStats::default()
            }],
            execution_provenance(plan, try_gpu),
        );
    }
    macro_rules! interrupt_after_materialization {
        ($action:expr, $phase:expr) => {
            return interrupted_fem_eigen_run(
                $action,
                $phase,
                initial_magnetization.clone(),
                equilibrium.clone(),
                vec![StepStats {
                    step: relaxation_steps,
                    time: 0.0,
                    dt: 0.0,
                    e_ex: observables.exchange_energy_joules,
                    e_demag: observables.demag_energy_joules,
                    e_ext: observables.external_energy_joules,
                    e_total: observables.total_energy_joules,
                    max_dm_dt: observables.max_rhs_amplitude,
                    max_h_eff: observables.max_effective_field_amplitude,
                    max_h_demag: observables.max_demag_field_amplitude,
                    ..StepStats::default()
                }],
                execution_provenance(plan, try_gpu),
            )
        };
    }

    let bases = tangent_bases(&equilibrium);
    if !use_native_modal_production {
        reject_reference_anisotropic_stiffness(
            plan,
            &reduction.active_nodes,
            &observables,
            &equilibrium,
            &bases,
        )?;
    }
    let mut dense_orthogonality = None;

    if native_nonzero_k_shared_domain_provider_requested
        || native_gpu_nonzero_k_shared_domain_provider_requested
    {
        // Native MFEM owns both the magnetic and magnetostatic sparse blocks.
        // Do not materialize a dense runner K/M pair before crossing this boundary.
        return execute_native_modal_window(
            plan,
            outputs,
            initial_magnetization,
            equilibrium,
            observables,
            relaxation_steps,
            problem,
            source_artifact.as_ref(),
            source_relax_handoff,
            topology,
            &reduction,
            &bases,
            None,
            progress,
            active_n,
            effective_dof,
            artifact_sample_index,
            state_artifact_sample_index,
            if native_gpu_nonzero_k_shared_domain_provider_requested {
                native_fem::NativeModalExecutionTarget::ProductionGpu
            } else {
                native_fem::NativeModalExecutionTarget::ProductionCpu
            },
            planned_execution,
            expected_handoff,
            potential_publication,
        );
    }

    let real_eigenpairs = if complex_reduction {
        Vec::new()
    } else if is_full_2x2 {
        if use_native_modal_production && shared_domain_k0_modal_requested(plan) {
            return execute_native_modal_window(
                plan,
                outputs,
                initial_magnetization,
                equilibrium,
                observables,
                relaxation_steps,
                problem,
                source_artifact.as_ref(),
                source_relax_handoff,
                topology,
                &reduction,
                &bases,
                None,
                progress,
                active_n,
                effective_dof,
                artifact_sample_index,
                state_artifact_sample_index,
                planned_execution
                    .and_then(PlannedFemEigenExecution::native_target)
                    .unwrap_or(if try_gpu {
                        native_fem::NativeModalExecutionTarget::ProductionGpu
                    } else {
                        native_fem::NativeModalExecutionTarget::ProductionCpu
                    }),
                planned_execution,
                expected_handoff,
                potential_publication,
            );
        }
        let (stiffness, mass) = assemble_full_2x2_operator_real(
            plan,
            topology,
            &reduction,
            &observables,
            &equilibrium,
            &bases,
        );
        if use_native_modal_production {
            return execute_native_modal_window(
                plan,
                outputs,
                initial_magnetization,
                equilibrium,
                observables,
                relaxation_steps,
                problem,
                source_artifact.as_ref(),
                source_relax_handoff,
                topology,
                &reduction,
                &bases,
                Some((&stiffness, &mass)),
                progress,
                active_n,
                effective_dof,
                artifact_sample_index,
                state_artifact_sample_index,
                planned_execution
                    .and_then(PlannedFemEigenExecution::native_target)
                    .unwrap_or(if try_gpu {
                        native_fem::NativeModalExecutionTarget::ProductionGpu
                    } else {
                        native_fem::NativeModalExecutionTarget::ProductionCpu
                    }),
                planned_execution,
                expected_handoff,
                potential_publication,
            );
        }
        if use_sparse {
            let action = emit_fem_eigen_progress(
                &mut progress,
                FemEigenProgress {
                    phase: "solving_sparse_lobpcg",
                    phase_index: 3,
                    phase_count: 5,
                    percent: 35.0,
                    solver_kind: progress_solver_kind,
                    active_nodes: active_n,
                    effective_dof,
                    requested_modes: num_modes,
                    candidate_modes: sparse_lobpcg_candidate_count(
                        &plan.target,
                        num_modes,
                        effective_dof,
                    ),
                    computed_modes: 0,
                    iteration: Some(0),
                    max_iterations: None,
                    residual: None,
                    warning: None,
                    ..Default::default()
                },
            );
            if action != StepAction::Continue {
                interrupt_after_materialization!(action, "solving_sparse_lobpcg");
            }
            match solve_real_symmetric_eigenpairs_sparse(
                plan,
                &stiffness,
                &mass,
                num_modes,
                progress.as_deref_mut(),
                active_n,
                effective_dof,
            )? {
                SparseEigenSolveOutcome::Completed(eigenpairs) => eigenpairs,
                SparseEigenSolveOutcome::Interrupted(action) => {
                    interrupt_after_materialization!(action, "solving_sparse_lobpcg");
                }
            }
        } else {
            let action = emit_fem_eigen_progress(
                &mut progress,
                FemEigenProgress {
                    phase: "solving_dense",
                    phase_index: 3,
                    phase_count: 5,
                    percent: 35.0,
                    solver_kind: progress_solver_kind,
                    active_nodes: active_n,
                    effective_dof,
                    requested_modes: num_modes,
                    candidate_modes: num_modes,
                    computed_modes: 0,
                    iteration: None,
                    max_iterations: None,
                    residual: None,
                    warning: dense_warning,
                    ..Default::default()
                },
            );
            if action != StepAction::Continue {
                interrupt_after_materialization!(action, "solving_dense");
            }
            let eigenpairs = solve_real_symmetric_eigenpairs(plan, &stiffness, &mass)?;
            dense_orthogonality = Some(orthogonality_rows_json(&mass, &eigenpairs));
            eigenpairs
        }
    } else {
        let operator = assemble_projected_scalar_operator_real(
            plan,
            topology,
            &reduction,
            &observables,
            &equilibrium,
        );
        operator
            .validate_petsc_slepc_binding()
            .map_err(|message| RunError {
                message: format!("FEM eigen scalar operator is not bindable: {message}"),
            })?;
        if try_gpu {
            // Attempt GPU dense generalized solve; return error if GPU was
            // explicitly requested but is unavailable or fails.
            match gpu_solve_real_symmetric_eigenpairs(plan, &operator.stiffness, &operator.mass) {
                Ok(pairs) => {
                    eprintln!(
                        "info: FEM eigen GPU solve succeeded ({} modes)",
                        pairs.len()
                    );
                    dense_orthogonality = Some(orthogonality_rows_json(&operator.mass, &pairs));
                    pairs
                }
                Err(reason) => {
                    if reason.contains("UNAVAILABLE") {
                        return Err(RunError {
                            message: format!(
                                "FEM eigen GPU was explicitly requested but is unavailable: {reason}"
                            ),
                        });
                    } else {
                        return Err(RunError {
                            message: format!("FEM eigen GPU solve failed: {reason}"),
                        });
                    }
                }
            }
        } else if use_sparse {
            let action = emit_fem_eigen_progress(
                &mut progress,
                FemEigenProgress {
                    phase: "solving_sparse_lobpcg",
                    phase_index: 3,
                    phase_count: 5,
                    percent: 35.0,
                    solver_kind: progress_solver_kind,
                    active_nodes: active_n,
                    effective_dof,
                    requested_modes: num_modes,
                    candidate_modes: sparse_lobpcg_candidate_count(
                        &plan.target,
                        num_modes,
                        effective_dof,
                    ),
                    computed_modes: 0,
                    iteration: Some(0),
                    max_iterations: None,
                    residual: None,
                    warning: None,
                    ..Default::default()
                },
            );
            if action != StepAction::Continue {
                interrupt_after_materialization!(action, "solving_sparse_lobpcg");
            }
            match solve_real_symmetric_eigenpairs_sparse(
                plan,
                &operator.stiffness,
                &operator.mass,
                num_modes,
                progress.as_deref_mut(),
                active_n,
                effective_dof,
            )? {
                SparseEigenSolveOutcome::Completed(eigenpairs) => eigenpairs,
                SparseEigenSolveOutcome::Interrupted(action) => {
                    interrupt_after_materialization!(action, "solving_sparse_lobpcg");
                }
            }
        } else {
            let action = emit_fem_eigen_progress(
                &mut progress,
                FemEigenProgress {
                    phase: "solving_dense",
                    phase_index: 3,
                    phase_count: 5,
                    percent: 35.0,
                    solver_kind: progress_solver_kind,
                    active_nodes: active_n,
                    effective_dof,
                    requested_modes: num_modes,
                    candidate_modes: num_modes,
                    computed_modes: 0,
                    iteration: None,
                    max_iterations: None,
                    residual: None,
                    warning: dense_warning,
                    ..Default::default()
                },
            );
            if action != StepAction::Continue {
                interrupt_after_materialization!(action, "solving_dense");
            }
            let eigenpairs =
                solve_real_symmetric_eigenpairs(plan, &operator.stiffness, &operator.mass)?;
            dense_orthogonality = Some(orthogonality_rows_json(&operator.mass, &eigenpairs));
            eigenpairs
        }
    };
    if use_sparse {
        solver_kind = "cpu_sparse_lobpcg";
    }
    let complex_eigenpairs = if complex_reduction {
        let (stiffness, mass) = if is_full_2x2 {
            assemble_projected_full_2x2_operator_complex(
                plan,
                topology,
                &reduction,
                &observables,
                &equilibrium,
                &bases,
            )
        } else {
            assemble_projected_scalar_operator_complex(
                plan,
                topology,
                &reduction,
                &observables,
                &equilibrium,
            )
        };
        if is_full_2x2 && use_native_modal_production {
            let nonshared_floquet_provenance = build_nonshared_floquet_provenance_from_complex(
                plan,
                topology,
                source_artifact.as_ref(),
                source_relax_handoff,
                &equilibrium,
                &observables,
                &stiffness,
                &mass,
                active_n,
                artifact_sample_index,
            )?;
            return execute_native_cpu_modal_window_from_bloch_floquet_complex_with_provenance(
                plan,
                outputs,
                initial_magnetization,
                equilibrium,
                observables,
                relaxation_steps,
                &reduction,
                &bases,
                &stiffness,
                &mass,
                progress,
                active_n,
                effective_dof,
                artifact_sample_index,
                state_artifact_sample_index,
                planned_execution,
                None,
                Some(nonshared_floquet_provenance),
                potential_publication.is_some(),
            );
        }
        solve_complex_hermitian_eigenpairs(plan, stiffness, mass)?
    } else {
        Vec::new()
    };

    let wants_spectrum = outputs
        .iter()
        .any(|output| matches!(output, OutputIR::EigenSpectrum { .. }));
    let wants_dispersion = outputs
        .iter()
        .any(|output| matches!(output, OutputIR::DispersionCurve { .. }));
    let diagnostics_request = eigen_diagnostics_request(outputs);

    let mut auxiliary_artifacts = Vec::new();
    let total_modes = if complex_reduction {
        complex_eigenpairs.len()
    } else {
        real_eigenpairs.len()
    };
    let requested_modes = requested_mode_indices_for_result(outputs, total_modes)?;
    let mut modes_summary = Vec::with_capacity(total_modes);
    let mut diagnostic_modes = Vec::with_capacity(total_modes);
    let participation_context = modal_participation_mesh_context(plan);
    let tangent_leakage_mass_weights = reduction
        .active_nodes
        .iter()
        .map(|&node| topology.magnetic_node_volumes[node])
        .collect::<Vec<_>>();
    let participation_solver_device = if try_gpu { "gpu" } else { "cpu" };
    let gamma_rad_s_t = gamma0_rad_s_per_a_m / MU0;
    let mu0_t_m_per_a = MU0;
    let action = emit_fem_eigen_progress(
        &mut progress,
        FemEigenProgress {
            phase: "writing_artifacts",
            phase_index: 4,
            phase_count: 5,
            percent: 85.0,
            solver_kind: progress_solver_kind,
            active_nodes: active_n,
            effective_dof,
            requested_modes: num_modes,
            candidate_modes: num_modes,
            computed_modes: total_modes,
            iteration: None,
            max_iterations: None,
            residual: None,
            warning: None,
            ..Default::default()
        },
    );
    if action != StepAction::Continue {
        interrupt_after_materialization!(action, "writing_artifacts");
    }

    let mut fourier_projector = StreamingFourierProjector::from_outputs_with_context(
        outputs,
        &plan.mesh,
        &topology.magnetic_node_volumes,
        Some(&plan.material),
        &plan.object_segments,
        &plan.mesh_parts,
        artifact_sample_index,
    )?;
    if let Some(proj) = fourier_projector.as_mut() {
        proj.set_window_completeness_context(plan.count as usize, &plan.target);
    }

    let (storage_profile, legacy_export) = resolve_modal_storage_profile(outputs);
    let emit_legacy_compat =
        legacy_export || storage_profile == fullmag_ir::ModalStorageProfileIR::Qualification;
    struct PreparedReferenceModalMode {
        raw_mode_index: u64,
        summary_index: usize,
        real: Vec<[f64; 3]>,
        imag: Vec<[f64; 3]>,
        amplitude: Vec<f64>,
        legacy_payload_if_requested: Option<serde_json::Value>,
    }
    let mut prepared_typed_modes = Vec::with_capacity(requested_modes.len());

    for mode_index in 0..total_modes {
        let (
            eigenvalue_real,
            eigenvalue_imag,
            residual_absolute_l2,
            residual_relative_l2,
            residual_linf,
            mass_norm,
            real,
            imag,
            amplitude,
            phase,
            max_amplitude,
            norm,
        ) = if complex_reduction {
            let pair = &complex_eigenpairs[mode_index];
            let (real, imag, amplitude, phase, max_amplitude) = if is_full_2x2 {
                project_complex_2x2_mode_to_tangent_basis(
                    topology.n_nodes,
                    &reduction.active_nodes,
                    &pair.vector,
                    &bases,
                )
            } else {
                project_complex_mode_to_tangent_basis(
                    topology.n_nodes,
                    &reduction.active_nodes,
                    &pair.vector,
                    &bases,
                )
            };
            let norm = pair
                .vector
                .iter()
                .map(|value| value.norm_sqr())
                .sum::<f64>()
                .sqrt();
            (
                pair.eigenvalue_real,
                pair.eigenvalue_imag,
                pair.residual_absolute_l2,
                pair.residual_relative_l2,
                pair.residual_linf,
                pair.mass_norm,
                real,
                imag,
                amplitude,
                phase,
                max_amplitude,
                norm,
            )
        } else if is_full_2x2 {
            let pair = &real_eigenpairs[mode_index];
            let (real, imag, amplitude, phase, max_amplitude) = project_2x2_mode_to_tangent_basis(
                topology.n_nodes,
                &reduction.active_nodes,
                &pair.vector,
                &bases,
            );
            let norm = pair.vector.norm();
            (
                pair.eigenvalue_real,
                pair.eigenvalue_imag,
                pair.residual_absolute_l2,
                pair.residual_relative_l2,
                pair.residual_linf,
                pair.mass_norm,
                real,
                imag,
                amplitude,
                phase,
                max_amplitude,
                norm,
            )
        } else {
            let pair = &real_eigenpairs[mode_index];
            let (real, imag, amplitude, phase, max_amplitude) = project_real_mode_to_tangent_basis(
                topology.n_nodes,
                &reduction.active_nodes,
                &pair.vector,
                &bases,
            );
            let norm = pair.vector.norm();
            (
                pair.eigenvalue_real,
                pair.eigenvalue_imag,
                pair.residual_absolute_l2,
                pair.residual_relative_l2,
                pair.residual_linf,
                pair.mass_norm,
                real,
                imag,
                amplitude,
                phase,
                max_amplitude,
                norm,
            )
        };
        if !eigenvalue_real.is_finite() || eigenvalue_real < 0.0 {
            // A negative or non-finite eigenvalue indicates a non-minimum
            // equilibrium (an unstable/soft mode, or an unconverged
            // relaxation), never a legitimate zero-frequency acoustic mode.
            // `sort_and_truncate_{real,complex}_modes` in eigen_solve.rs
            // already reject these before this loop runs; this guard is
            // defense-in-depth so a fabricated 0 Hz mode can never be
            // published even if that upstream invariant is ever violated
            // (audit finding H7).
            continue;
        }
        let angular_frequency_real =
            angular_frequency_from_eigenvalue(plan.gyromagnetic_ratio, eigenvalue_real)
                .expect("eigenvalue_real validated non-negative and finite above");
        let angular_frequency_imag = if eigenvalue_imag.abs() > 0.0 {
            angular_frequency_from_raw_eigenvalue(plan.gyromagnetic_ratio, eigenvalue_imag)
        } else {
            angular_frequency_real * damping_factor
        };
        let frequency_hz = angular_frequency_real / (2.0 * std::f64::consts::PI);
        let frequency_imag_hz = angular_frequency_imag / (2.0 * std::f64::consts::PI);
        if let Some(projector) = fourier_projector.as_mut() {
            projector.project_mode(
                mode_index,
                frequency_hz,
                frequency_imag_hz,
                &real,
                &imag,
                u32::try_from(mode_index)
                    .ok()
                    .is_some_and(|index| requested_modes.contains(&index)),
            );
        }
        let damping_included = matches!(plan.damping_policy, EigenDampingPolicyIR::Include);
        let phasor_convention = if damping_included {
            "exp_i_omega_t"
        } else {
            "not_applicable_real_reference"
        };
        let linewidth_fwhm_hz = 2.0 * frequency_imag_hz;
        if [
            angular_frequency_real,
            angular_frequency_imag,
            frequency_hz,
            frequency_imag_hz,
            linewidth_fwhm_hz,
        ]
        .iter()
        .any(|value| !value.is_finite())
        {
            return Err(RunError {
                message: "FEM eigen reference frequency or linewidth is non-finite".to_string(),
            });
        }
        let dominant_polarization = classify_polarization(
            &amplitude,
            &reduction.active_nodes,
            &equilibrium,
            max_amplitude,
        );
        let (
            tangent_leakage_mean_abs,
            tangent_leakage_max_abs,
            tangent_leakage_weighted_relative_l2,
        ) = mode_tangent_leakage(
            &equilibrium,
            &real,
            &imag,
            &reduction.active_nodes,
            Some(&tangent_leakage_mass_weights),
        );
        diagnostic_modes.push(EigenDiagnosticModeRecord {
            sample_index: artifact_sample_index,
            raw_mode_index: mode_index,
            branch_id: None,
            residual_absolute_l2: Some(residual_absolute_l2),
            residual_relative_l2: Some(residual_relative_l2),
            residual_linf: Some(residual_linf),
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
        let mut mode_summary = serde_json::json!({
            "index": mode_index,
            "frequency_hz": frequency_hz,
            "frequency_real_hz": frequency_hz,
            "frequency_imag_hz": frequency_imag_hz,
            "angular_frequency_rad_per_s": angular_frequency_real,
            "omega_rad_s": angular_frequency_real,
            "angular_frequency_imag_rad_per_s": angular_frequency_imag,
            "eigenvalue_field_au_per_m": eigenvalue_real.max(0.0),
            "eigenvalue_real": eigenvalue_real,
            "eigenvalue_imag": eigenvalue_imag,
            "phasor_convention": phasor_convention,
            "eigenvalue_mapping": "omega_rad_s_eq_gamma0_rad_s_per_A_m_times_effective_field_lambda_A_per_m",
            "norm": norm,
            "max_amplitude": max_amplitude,
            "residual_norm": residual_absolute_l2,
            "residual_absolute_l2": residual_absolute_l2,
            "residual_relative_l2": residual_relative_l2,
            "residual_linf": residual_linf,
            "mass_norm": mass_norm,
            "tangent_leakage_mean_abs": tangent_leakage_mean_abs,
            "tangent_leakage_max_abs": tangent_leakage_max_abs,
            "tangent_leakage_weighted_relative_l2": tangent_leakage_weighted_relative_l2,
            "gamma_rad_s_T": gamma_rad_s_t,
            "gamma0_rad_s_per_A_m": gamma0_rad_s_per_a_m,
            "mu0_T_m_per_A": mu0_t_m_per_a,
            "dominant_polarization": dominant_polarization,
            "k_vector": k_vector_json(plan.k_sampling.as_ref()),
            "component_participation": component_participation.clone(),
        });
        if damping_included {
            if let Some(object) = mode_summary.as_object_mut() {
                object.insert(
                    "complex_frequency_convention".to_string(),
                    serde_json::json!("omega_complex = omega_r + i Gamma for exp(i omega t)"),
                );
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
        let summary_index = modes_summary.len();
        modes_summary.push(mode_summary.clone());

        if requested_modes.contains(&(mode_index as u32)) {
            let legacy_payload_if_requested = if emit_legacy_compat {
                let mut payload = serde_json::json!({
                    "index": mode_index,
                    "frequency_hz": frequency_hz,
                    "frequency_real_hz": frequency_hz,
                    "frequency_imag_hz": frequency_imag_hz,
                    "angular_frequency_rad_per_s": angular_frequency_real,
                    "omega_rad_s": angular_frequency_real,
                    "angular_frequency_imag_rad_per_s": angular_frequency_imag,
                    "eigenvalue_real": eigenvalue_real,
                    "eigenvalue_imag": eigenvalue_imag,
                    "phasor_convention": phasor_convention,
                    "eigenvalue_mapping": "omega_rad_s_eq_gamma0_rad_s_per_A_m_times_effective_field_lambda_A_per_m",
                    "max_amplitude": max_amplitude,
                    "residual_norm": residual_absolute_l2,
                    "residual_absolute_l2": residual_absolute_l2,
                    "residual_relative_l2": residual_relative_l2,
                    "residual_linf": residual_linf,
                    "mass_norm": mass_norm,
                    "tangent_leakage_mean_abs": tangent_leakage_mean_abs,
                    "tangent_leakage_max_abs": tangent_leakage_max_abs,
                    "tangent_leakage_weighted_relative_l2": tangent_leakage_weighted_relative_l2,
                    "gamma_rad_s_T": gamma_rad_s_t,
                    "gamma0_rad_s_per_A_m": gamma0_rad_s_per_a_m,
                    "mu0_T_m_per_A": mu0_t_m_per_a,
                    "normalization": normalization_label(plan.normalization),
                    "damping_policy": damping_policy_label(plan.damping_policy),
                    "solver_backend": "cpu_baseline_fem_eigen",
                    "solver_kind": solver_kind,
                    "solver_notes": solver_notes(plan, complex_reduction, use_sparse),
                    "solver_capabilities": solver_capabilities(plan, complex_reduction, use_sparse),
                    "solver_limitations": solver_limitations(plan, complex_reduction, use_sparse),
                    "dominant_polarization": dominant_polarization,
                    "k_vector": k_vector_json(plan.k_sampling.as_ref()),
                    "real": real,
                    "imag": imag,
                    "amplitude": amplitude,
                    "phase": phase,
                    "component_participation": component_participation,
                });
                if damping_included {
                    if let Some(object) = payload.as_object_mut() {
                        object.insert(
                            "complex_frequency_convention".to_string(),
                            serde_json::json!("omega_complex = omega_r + i Gamma for exp(i omega t)"),
                        );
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
                Some(payload)
            } else {
                let _ = phase;
                None
            };
            prepared_typed_modes.push(PreparedReferenceModalMode {
                raw_mode_index: mode_index as u64,
                summary_index,
                real,
                imag,
                amplitude,
                legacy_payload_if_requested,
            });
        }
    }

    let mut summary_payload = serde_json::json!({
        "study_kind": "eigenmodes",
        "solver_backend": "cpu_baseline_fem_eigen",
        "solver_kind": solver_kind,
        "solver_notes": solver_notes(plan, complex_reduction, use_sparse),
        "solver_capabilities": solver_capabilities(plan, complex_reduction, use_sparse),
        "solver_limitations": solver_limitations(plan, complex_reduction, use_sparse),
        "mesh_name": plan.mesh_name,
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
        "solver_diagnostics": {
            "dense_reference_oracle": !use_sparse && !complex_reduction,
            "algebraic_form": "reference_effective_field_generalized",
            "matrix_equation": "K u = lambda M u",
            "phasor_convention": "not_applicable_real_reference",
            "eigenvalue_mapping": "omega_rad_s = gamma0_rad_s_per_A_m * max(lambda_A_per_m, 0)",
            "frequency_mapping": "frequency_hz = omega_rad_s / (2*pi)",
            "production_gyrotropic_mapping": false,
            "residual_definition": "relative_residual = ||K u - lambda M u||_2 / (||K u||_2 + |lambda| * ||M u||_2)",
            "tangent_leakage_definition": "abs(m0 dot delta_m) over reconstructed real and imaginary mode vectors",
            "constants": {
                "gamma_rad_s_T": gamma_rad_s_t,
                "gamma0_rad_s_per_A_m": gamma0_rad_s_per_a_m,
                "mu0_T_m_per_A": mu0_t_m_per_a,
            },
            "orthogonality": dense_orthogonality,
            "method_evidence": reference_modal_method_evidence(plan, modes_summary.len()),
        },
        "k_sampling": k_vector_json(plan.k_sampling.as_ref()),
        "relaxation_steps": relaxation_steps,
        "modes": modes_summary,
    });
    merge_modal_transport_diagnostics(
        &mut summary_payload["solver_diagnostics"],
        modal_tangent_transport_diagnostics(plan),
    );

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
                artifact_sample_index,
                &modal_sample_id(plan, artifact_sample_index),
                plan.k_sampling.as_ref(),
                &summary_payload["modes"],
                &visualizable_mode_indices,
            )
            .into_bytes(),
        });
    }

    if source_relax_handoff.is_some_and(|handoff| handoff.verified_replay().is_some()) {
        let source_relax_handoff = source_relax_handoff.expect("verified handoff is present");
        let producer_provenance_path = crate::fem::eigen_equilibrium_contract::
            fem_relaxation_producer_provenance_sample_relative_path(artifact_sample_index);
        let producer_provenance_bytes = source_relax_handoff.producer_provenance_sidecar_bytes()?;
        if let Some(existing) = auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == producer_provenance_path)
        {
            if existing.bytes != producer_provenance_bytes {
                return Err(RunError {
                    message: format!(
                        "fem_modal_producer_provenance_path_conflict: {producer_provenance_path}"
                    ),
                });
            }
        } else {
            auxiliary_artifacts.push(AuxiliaryArtifact {
                relative_path: producer_provenance_path,
                bytes: producer_provenance_bytes,
            });
        }
    }

    if let Some(request) = diagnostics_request {
        let native_diagnostics = summary_payload.get("solver_diagnostics");
        let sample = EigenDiagnosticSampleRecord {
            sample_index: artifact_sample_index,
            computed_mode_count: diagnostic_modes.len(),
            modes: diagnostic_modes,
            mass_orthogonality: canonical_mass_orthogonality_rows(
                native_diagnostics,
                artifact_sample_index,
            ),
        };
        let transport_geometry = modal_tangent_transport_diagnostics(plan);
        let sample_transport = sample_transport_metadata(
            artifact_sample_index,
            &solver_kind,
            native_diagnostics,
            Some(&transport_geometry),
        );
        let transport = common_transport_metadata(
            &solver_kind,
            "single_sample_solver",
            &[sample_transport],
        );
        let diagnostics = build_eigen_diagnostics_v2(
            &solver_kind,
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

    {
        let summary_modes = summary_payload["modes"]
            .as_array()
            .ok_or_else(|| RunError {
                message: "summary_payload missing modes array".to_string(),
            })?;
        let typed_modes: Vec<TypedModalEmissionMode<'_>> = prepared_typed_modes
            .iter()
            .map(|entry| TypedModalEmissionMode {
                raw_mode_index: entry.raw_mode_index,
                summary: &summary_modes[entry.summary_index],
                real: &entry.real,
                imag: &entry.imag,
                amplitude: &entry.amplitude,
                q_vector: &[],
                phi_vector: &[],
                legacy_payload_if_requested: entry.legacy_payload_if_requested.clone(),
            })
            .collect();
        write_eigen_v2_bundle_typed(
            plan,
            &summary_payload,
            &typed_modes,
            Some(&tangent_leakage_mass_weights),
            &requested_modes,
            &mut auxiliary_artifacts,
            artifact_sample_index,
            outputs,
            potential_publication.is_some(),
        )?;
    }

    let stats = StepStats {
        step: relaxation_steps,
        time: 0.0,
        dt: 0.0,
        e_ex: observables.exchange_energy_joules,
        e_demag: observables.demag_energy_joules,
        e_ext: observables.external_energy_joules,
        e_total: observables.total_energy_joules,
        max_dm_dt: observables.max_rhs_amplitude,
        max_h_eff: observables.max_effective_field_amplitude,
        max_h_demag: observables.max_demag_field_amplitude,
        ..StepStats::default()
    };

    let _ = emit_fem_eigen_progress(
        &mut progress,
        FemEigenProgress {
            phase: "completed",
            phase_index: 5,
            phase_count: 5,
            percent: 100.0,
            solver_kind: progress_solver_kind,
            active_nodes: active_n,
            effective_dof,
            requested_modes: num_modes,
            candidate_modes: num_modes,
            computed_modes: total_modes,
            iteration: None,
            max_iterations: None,
            residual: None,
            warning: None,
            ..Default::default()
        },
    );

    Ok(ExecutedRun {
        result: RunResult {
            status: RunStatus::Completed,
            steps: vec![stats],
            final_magnetization: equilibrium.clone(),
            completion: Some(crate::relaxation::resolve_stage_completion(
                RunStatus::Completed,
                None,
                crate::relaxation::RelaxationCompletionMetrics::default(),
            )),
        },
        initial_magnetization,
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts,
        provenance: execution_provenance(plan, try_gpu),
    })
}

pub(super) fn interrupted_fem_eigen_run(
    action: StepAction,
    phase: &'static str,
    initial_magnetization: Vec<Vector3>,
    best_known_magnetization: Vec<Vector3>,
    steps: Vec<StepStats>,
    provenance: crate::types::ExecutionProvenance,
) -> Result<ExecutedRun, RunError> {
    let (status, stop_reason) = match action {
        StepAction::Stop => (RunStatus::Cancelled, "cancel_requested"),
        StepAction::Pause => (RunStatus::Paused, "pause_requested"),
        StepAction::Continue => {
            return Err(RunError {
                message: "cannot construct an interrupted FEM eigen result for Continue".into(),
            });
        }
    };
    let diagnostics = serde_json::json!({
        "schema_version": "frequency_domain_modal_solver_diagnostics.v1",
        "status": "interrupted",
        "complete": false,
        "stop_reason": stop_reason,
        "interruption_phase": phase,
        "partial_artifacts_available": true,
    });
    let partial = serde_json::json!({
        "schema_version": "fem_modal_partial.v1",
        "complete": false,
        "stop_reason": if status == RunStatus::Paused { "pause_requested" } else { "cancelled" },
        "interruption_phase": phase,
        "preserved_mode_count": 0,
    });
    let auxiliary_artifacts = vec![
        json_artifact("eigen/diagnostics/solver.v1.json", &diagnostics)?,
        json_artifact("eigen/partial.v1.json", &partial)?,
    ];
    Ok(ExecutedRun {
        result: RunResult {
            status,
            steps,
            final_magnetization: best_known_magnetization,
            completion: Some(crate::relaxation::resolve_stage_completion(
                status,
                None,
                crate::relaxation::RelaxationCompletionMetrics::default(),
            )),
        },
        initial_magnetization,
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts,
        provenance,
    })
}

#[cfg(test)]
mod tests {
    use super::{emit_native_gpu_k0_kittel_progress, FemEigenProgress, FemEigenProgressCallback};
    use crate::types::StepAction;

    #[test]
    fn native_gpu_k0_kittel_progress_reports_boundaries_and_propagates_interrupt() {
        let mut boundaries = Vec::new();
        let mut callback = |event: FemEigenProgress| {
            boundaries.push((event.phase, event.phase_index, event.percent));
            if event.phase == "solving_dense" {
                StepAction::Stop
            } else {
                StepAction::Continue
            }
        };
        let mut progress = Some(&mut callback as &mut FemEigenProgressCallback<'_>);

        assert_eq!(emit_native_gpu_k0_kittel_progress(
            &mut progress,
            "materializing_equilibrium",
            1,
            5.0,
            0,
            0,
            1,
            1,
            0,
        ), StepAction::Continue);
        assert_eq!(emit_native_gpu_k0_kittel_progress(
            &mut progress,
            "assembling_operator",
            2,
            20.0,
            4,
            8,
            1,
            1,
            0,
        ), StepAction::Continue);
        let action = emit_native_gpu_k0_kittel_progress(
            &mut progress,
            "solving_dense",
            3,
            35.0,
            4,
            8,
            1,
            1,
            0,
        );

        assert_eq!(
            boundaries,
            vec![
                ("materializing_equilibrium", 1, 5.0),
                ("assembling_operator", 2, 20.0),
                ("solving_dense", 3, 35.0),
            ]
        );
        assert_eq!(action, StepAction::Stop);
    }
}
